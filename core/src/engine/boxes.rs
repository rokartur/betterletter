//! Whole mailboxes into files and out of them. Each runs in a thread of its own, since a large one takes minutes.

use std::io::{BufReader, BufWriter, Write as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use super::{Event, Inner, search};
use crate::error::{Error, Reason, Result, Said};
use crate::mbox::{self, Reader, Source};
use crate::mime;
use crate::model::{AccountId, Flags, Folder, FolderId};

pub type TaskId = u64;

/// Work that takes a while, for the list of what is going on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Task {
    pub id: TaskId,
    pub kind: TaskKind,
    /// The mailbox or the file it is about.
    pub name: String,
    pub done: u64,
    /// Nought while nobody knows.
    pub total: u64,
    pub state: TaskState,
    /// Where the result is, once there is one.
    pub made: Option<Made>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Made {
    File(PathBuf),
    /// The first of the new mailboxes.
    Folder(FolderId),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskKind {
    Import,
    Export,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TaskState {
    Running,
    Done,
    Failed(Error),
    Cancelled,
}

/// Tells how a task goes on and hears when it should stop.
struct Progress {
    inner: Arc<Inner>,
    task: Task,
    cancelled: Arc<AtomicBool>,
    told: std::time::Instant,
}

impl Progress {
    fn step(&mut self) -> Result<()> {
        self.task.done += 1;
        if self.told.elapsed() > std::time::Duration::from_millis(200) {
            self.told = std::time::Instant::now();
            self.inner.emit(Event::Task(self.task.clone()));
        }
        if self.cancelled.load(Ordering::Relaxed) { Err(Error::Refused(Reason::Cancelled.into())) } else { Ok(()) }
    }
}

/// Starts `work` as a task; its end is told whatever happens in it.
fn start(inner: &Arc<Inner>, kind: TaskKind, name: String, work: impl FnOnce(&mut Progress) -> Result<()> + Send + 'static) -> TaskId {
    let id = inner.made.fetch_add(1, Ordering::Relaxed) + 1;
    let cancelled = Arc::new(AtomicBool::new(false));
    inner.tasks.lock().unwrap().insert(id, cancelled.clone());
    let task = Task { id, kind, name, done: 0, total: 0, state: TaskState::Running, made: None };
    inner.emit(Event::Task(task.clone()));
    let own = inner.clone();
    inner.spawn(format!("task {id}"), move || {
        let mut progress = Progress { inner: own.clone(), task, cancelled, told: std::time::Instant::now() };
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(&mut progress)));
        progress.task.state = match result {
            Ok(Ok(())) => TaskState::Done,
            Ok(Err(Error::Refused(Said::Own(Reason::Cancelled)))) => TaskState::Cancelled,
            Ok(Err(error)) => TaskState::Failed(error),
            Err(_) => TaskState::Failed(Error::Protocol(Reason::Bug.into())),
        };
        own.tasks.lock().unwrap().remove(&id);
        own.emit(Event::Task(progress.task));
    });
    id
}

/// Writes everything in a folder, on the server too, to `Name.mbox` in `to`, the way Mail exports a mailbox.
pub(super) fn export(inner: &Arc<Inner>, folder: Folder, to: PathBuf) -> TaskId {
    // Servers shout this one name, which nobody else does.
    let name = if folder.name == "INBOX" { "Inbox".to_string() } else { folder.name.clone() };
    start(inner, TaskKind::Export, name.clone(), move |progress| {
        let file = free(&to, &mime::safe_name(&name))?;
        let refused = |error: std::io::Error| Error::file(&file, error);
        std::fs::create_dir_all(&file).map_err(refused)?;
        progress.task.made = Some(Made::File(file.clone()));
        let mut out = BufWriter::new(std::fs::File::create(file.join("mbox")).map_err(refused)?);
        let inner = progress.inner.clone();
        let account = inner.store.account(folder.account)?.ok_or_else(|| Error::Refused(Reason::AccountGone.into()))?;
        let mut put = |raw: &[u8], progress: &mut Progress| -> Result<()> {
            let headers = mime::headers(raw);
            mbox::write(&mut out, &headers.from.email, headers.date.unwrap_or(0), raw).map_err(refused)?;
            progress.step()
        };
        if account.keeps_mail_here() {
            let inside = inner.store.inside(folder.id, false)?;
            progress.task.total = inside.len() as u64;
            for id in inside {
                if let Some(raw) = inner.store.upload(id)? {
                    put(&raw, progress)?;
                }
            }
        } else {
            let mut client = search::connect(&inner, &account)?;
            let uids = if client.select(&folder.path)?.messages == 0 { Vec::new() } else { client.search("ALL")? };
            progress.task.total = uids.len() as u64;
            for uid in uids {
                inner.online()?;
                if let Some(raw) = client.section(uid, "")? {
                    put(&raw, progress)?;
                }
            }
            client.sign_out();
        }
        out.flush().map_err(refused)
    })
}

/// `name.mbox` in `folder`, or `name 2.mbox` when that is there: an export never writes over another one.
fn free(folder: &Path, name: &str) -> Result<PathBuf> {
    let name = if name.is_empty() { "Mailbox" } else { name };
    (1..1000)
        .map(|at| folder.join(if at == 1 { format!("{name}.mbox") } else { format!("{name} {at}.mbox") }))
        .find(|path| !path.exists())
        .ok_or_else(|| Error::Refused(Reason::Taken(name.to_string()).into()))
}

/// Takes mailboxes from files into folders under `parent` of a local account.
pub(super) fn import(inner: &Arc<Inner>, account: AccountId, parent: String, paths: Vec<PathBuf>) -> TaskId {
    let name = paths.first().and_then(|path| path.file_stem()).map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    start(inner, TaskKind::Import, name, move |progress| {
        let sources: Vec<Source> = paths.iter().flat_map(|path| mbox::sources(path)).collect();
        if sources.is_empty() {
            return Err(Error::Refused(Reason::NoMail.into()));
        }
        let inner = progress.inner.clone();
        for source in sources {
            let folder = folder(&inner, account, &parent, &source.name)?;
            progress.task.name = source.name.clone();
            progress.task.made.get_or_insert(Made::Folder(folder));
            for path in source.files {
                let refused = |error: std::io::Error| Error::file(&path, error);
                if mbox::is_message(&path) {
                    keep(&inner, account, folder, message(&path)?);
                    progress.step()?;
                    continue;
                }
                for message in Reader::new(BufReader::new(std::fs::File::open(&path).map_err(refused)?)) {
                    keep(&inner, account, folder, message.map_err(refused)?);
                    progress.step()?;
                }
            }
            inner.emit(Event::Mail(account));
        }
        inner.emit(Event::Accounts);
        Ok(())
    })
}

/// The message in a file of its own.
pub(super) fn message(path: &Path) -> Result<Vec<u8>> {
    let bytes = std::fs::read(path).map_err(|error| Error::file(path, error))?;
    let apple = path.extension().is_some_and(|kind| kind.eq_ignore_ascii_case("emlx"));
    Ok(as_sent(if apple { mbox::emlx(&bytes).unwrap_or_default().to_vec() } else { bytes }))
}

/// With the line ends messages have on their way.
fn as_sent(raw: Vec<u8>) -> Vec<u8> {
    if raw.windows(2).any(|pair| pair == b"\r\n") { raw } else { with_line_ends(&raw) }
}

/// One message that cannot be read is no reason to lose the rest.
fn keep(inner: &Inner, account: AccountId, folder: FolderId, raw: Vec<u8>) {
    let raw = as_sent(raw);
    if raw.is_empty() {
        return;
    }
    // Mail's files know whether a message was read; mbox knows it from a header other programs write.
    let status = mime::header(&String::from_utf8_lossy(&raw[..raw.len().min(20_000)]), "Status").unwrap_or_else(|| "R".into());
    let flags = if status.contains('R') { Flags::SEEN } else { Flags::default() };
    if let Err(error) = inner.store.add_local(account, folder, raw, flags, i64::MAX, false) {
        eprintln!("betterletter: a message was not imported: {error}");
    }
}

fn with_line_ends(raw: &[u8]) -> Vec<u8> {
    let mut text = Vec::with_capacity(raw.len() + raw.len() / 40);
    for line in raw.split_inclusive(|byte| *byte == b'\n') {
        text.extend(line.strip_suffix(b"\n").unwrap_or(line));
        text.extend(b"\r\n");
    }
    text
}

/// The folder for an imported mailbox: a new one each time, so that two imports do not mix.
fn folder(inner: &Inner, account: AccountId, parent: &str, name: &str) -> Result<FolderId> {
    let name = crate::imap::utf7::encode(&name.replace('/', "-"));
    let parent = crate::imap::utf7::encode(parent);
    let paths: Vec<String> = inner.store.folders()?.into_iter().filter(|folder| folder.account == account).map(|folder| folder.path).collect();
    if !paths.contains(&parent) {
        inner.store.make_folder(account, &parent, Some('/'), None)?;
    }
    let path = (1..).map(|at| if at == 1 { format!("{parent}/{name}") } else { format!("{parent}/{name} {at}") }).find(|path| !paths.contains(path)).expect("some number is free");
    let id = inner.store.make_folder(account, &path, Some('/'), None)?;
    inner.emit(Event::Accounts);
    Ok(id)
}
