//! Keeps the local copy and the servers in step, in threads of its own. The app reads the store, asks for changes here,
//! and hears of news through a channel.

mod arrivals;
mod boxes;
mod carry;
mod clock;
mod keys;
mod link;
mod local;
mod options;
mod outbox;
mod roles;
mod seals;
mod search;
mod watch;
mod worker;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

pub use arrivals::Asked;
pub use boxes::{Made, Task, TaskId, TaskKind, TaskState};
pub use keys::{Apps, Kept};
pub use options::{Check, JunkFilter, Muted, Options, Unwanted};
pub use seals::Means;

use sha2::{Digest as _, Sha256};

use crate::address::Address;
use crate::compose;
use crate::condition::{Rule, RuleId, Smart, SmartId};
use crate::error::{Error, Reason, Result, Said};
use crate::ics;
use crate::imap::{self, Secret};
use crate::keyring::Keyring;
use crate::mime;
use crate::model::{Account, AccountId, Attached, AttachmentId, BodyState, Draft, DraftId, DraftState, Flags, Folder, FolderId, Kind, MessageId, Place, Role, Scope};
use crate::oauth;
use crate::pop;
use crate::provider::{Protocol, Provider, SignIn};
use crate::secrets::Secrets;
use crate::smtp;
use crate::store::{self, Change, Mark, Store, Undo};
use crate::zip;
use keys::Keys;
use link::Link;
use worker::{Command, Edit, Job, Rename};

/// News for the app.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// The accounts or their folders are not what they were.
    Accounts,
    /// Messages of the account came, changed or went.
    Mail(AccountId),
    Status(AccountId),
    /// The text of a message is here, or will not come.
    Body(MessageId),
    File(AttachmentId, Result<PathBuf>),
    /// The whole message as a file.
    Source(MessageId, Result<PathBuf>),
    /// Unread messages came into an inbox, and neither the junk filter nor a rule took them away.
    Arrived(AccountId, Vec<MessageId>),
    /// Unread messages went past the inbox: a rule here or on the server put them into another mailbox.
    Elsewhere(AccountId, Vec<MessageId>),
    /// Rules want something of the app itself.
    Asked(AccountId, Asked),
    /// The time to be reminded of these has come.
    Reminded(Vec<MessageId>),
    /// The whole header of a message is here, or will not come.
    Headers(MessageId),
    /// How many bytes the mailbox takes and may take, when the server counts them.
    Usage(AccountId, Option<(u64, u64)>),
    /// VIPs, blocked senders, smart mailboxes or rules are not what they were.
    Marks,
    Task(Task),
    /// Something in the outbox went on.
    Outbox,
    Sent(DraftId),
    Unsent(DraftId, Error),
    /// The server did not do what the user asked, and the change was taken back.
    Refused(AccountId, Error),
    /// What a server found for `query`; `done` ends the search in this account.
    Found {
        account: AccountId,
        query: String,
        messages: Vec<MessageId>,
        done: bool,
        failure: Option<Error>,
    },
}

/// How an account is doing.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Status {
    #[default]
    Connecting,
    /// Something is on its way in or out.
    Busy,
    Online,
    /// The app tries again by itself.
    Offline(Said),
    /// The user wants no traffic for now.
    Paused,
    /// Only the user can help: a new password, a new sign-in, a certificate to look at.
    Blocked(Error),
}

/// Which of an account's servers an error is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Incoming,
    Outgoing,
}

#[derive(Clone)]
pub struct Engine {
    inner: Arc<Inner>,
}

struct Inner {
    store: Store,
    home: PathBuf,
    keys: Keys,
    /// The certificates and private keys for sealed mail.
    keyring: Arc<dyn Keyring>,
    options: RwLock<Options>,
    offline: AtomicBool,
    events: async_channel::Sender<Event>,
    links: Mutex<HashMap<AccountId, Arc<Link>>>,
    outbox: Mutex<Option<mpsc::Sender<()>>>,
    threads: Mutex<Vec<JoinHandle<()>>>,
    searches: AtomicU64,
    idle: search::Idle,
    /// The tasks that run, each with what ends it early, and how many there have been.
    tasks: Mutex<HashMap<TaskId, Arc<AtomicBool>>>,
    made: AtomicU64,
    carried: Mutex<carry::Carried>,
    /// The messages opened from files, by a digest of what was in them.
    opened: Mutex<HashMap<[u8; 32], MessageId>>,
    /// The messages whose seal is looked at or waits for its turn, and whose turn it is.
    at_seals: Mutex<HashSet<MessageId>>,
    at_seal: Mutex<()>,
}

impl Inner {
    fn options(&self) -> Options {
        self.options.read().unwrap().clone()
    }

    /// An error while the user wants no traffic.
    fn online(&self) -> Result<()> {
        if self.offline.load(Ordering::SeqCst) { Err(Error::Paused) } else { Ok(()) }
    }

    fn emit(&self, event: Event) {
        let _ = self.events.try_send(event);
    }

    fn spawn(&self, name: String, work: impl FnOnce() + Send + 'static) {
        if let Ok(thread) = std::thread::Builder::new().name(name).spawn(work) {
            let mut threads = self.threads.lock().unwrap();
            threads.retain(|thread| !thread.is_finished());
            threads.push(thread);
        }
    }

    fn start(self: &Arc<Inner>, account: Account) {
        if account.off {
            return self.stop(account.id);
        }
        let (sender, commands) = mpsc::channel();
        let link = Arc::new(Link::new(account.id, sender));
        if let Some(old) = self.links.lock().unwrap().insert(account.id, link.clone()) {
            old.stop();
        }
        self.idle.forget(account.id);
        self.emit(Event::Status(account.id));
        let inner = self.clone();
        self.spawn(format!("mail of {}", account.id), move || worker::run(inner, account, link, commands));
    }

    fn stop(&self, account: AccountId) {
        if let Some(link) = self.links.lock().unwrap().remove(&account) {
            link.stop();
        }
        self.idle.forget(account);
        self.emit(Event::Status(account));
    }

    fn tell(&self, account: AccountId, command: Command) {
        if let Some(link) = self.links.lock().unwrap().get(&account) {
            link.tell(command);
        }
    }

    /// The folder of `role`, or a new one the server gets with the next push.
    fn folder_for(&self, account: &Account, role: Role) -> Result<FolderId> {
        let folders: Vec<_> = self.store.folders()?.into_iter().filter(|folder| folder.account == account.id).collect();
        // Gmail archives by taking the inbox label off, which leaves the message in All Mail.
        let wanted = |role: Role| folders.iter().find(|folder| folder.role == Some(role)).map(|folder| folder.id);
        if let Some(folder) = wanted(role).or_else(|| wanted(Role::All).filter(|_| role == Role::Archive)) {
            return Ok(folder);
        }
        let name = match role {
            Role::Drafts => "Drafts",
            Role::Sent => "Sent",
            Role::Archive => "Archive",
            Role::Junk => "Junk",
            Role::Trash => "Trash",
            Role::Inbox if account.keeps_mail_here() => "INBOX",
            Role::Inbox | Role::All | Role::View | Role::Opened => return Err(Error::Refused(Reason::NoFolder.into())),
        };
        let delimiter = folders.iter().find_map(|folder| folder.delimiter).or(account.keeps_mail_here().then_some('/'));
        let path = store::prefix(folders.iter().map(|folder| folder.path.as_str()), delimiter) + name;
        let folder = self.store.make_folder(account.id, &path, delimiter, Some(role))?;
        self.emit(Event::Accounts);
        Ok(folder)
    }

    /// Messages by the account each is in.
    fn by_account(&self, messages: &[MessageId]) -> Result<BTreeMap<AccountId, Vec<MessageId>>> {
        let mut accounts: BTreeMap<AccountId, Vec<MessageId>> = BTreeMap::new();
        for id in messages {
            if let Some(message) = self.store.message(*id)? {
                accounts.entry(message.account).or_default().push(message.id);
            }
        }
        Ok(accounts)
    }

    /// A file for a draft that is only bytes so far.
    fn attach_bytes(&self, name: &str, bytes: &[u8]) -> Result<Attached> {
        let name = Some(mime::safe_name(name)).filter(|name| !name.is_empty()).unwrap_or_else(|| "attachment".into());
        let path = self.outgoing(&name);
        write(&path, bytes)?;
        Ok(Attached { mime: compose::mime_of(&name).into(), name, size: bytes.len() as u64, path, cid: None })
    }

    fn outgoing(&self, name: &str) -> PathBuf {
        let mut bytes = [0; 8];
        getrandom::fill(&mut bytes).expect("the system has random numbers");
        let folder: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
        self.home.join("outgoing").join(folder).join(name)
    }

    /// Puts a draft in the outbox; it leaves at `at`, in seconds since 1970.
    fn queue(&self, draft: &mut Draft, at: i64) -> Result<()> {
        self.store.save_draft(draft)?;
        self.store.show_draft(draft.id, None)?;
        self.store.set_draft_state(draft.id, DraftState::Queued(at), None)?;
        self.say(draft, true)?;
        self.wake_outbox();
        self.emit(Event::Outbox);
        Ok(())
    }

    /// Remembers what a message says to an invitation, or forgets it when the message does not leave after all.
    fn say(&self, draft: &Draft, leaves: bool) -> Result<()> {
        let Some(calendar) = draft.calendar.as_ref().and_then(|file| ics::Calendar::read(file.as_bytes())) else { return Ok(()) };
        let event = calendar.event();
        self.store.say(&event.key(), event.guests.first().and_then(|me| me.answer).filter(|_| leaves))
    }

    fn wake_outbox(&self) {
        if let Some(wake) = &*self.outbox.lock().unwrap() {
            let _ = wake.send(());
        }
    }

    /// Where all of a message lies the way it travelled, once somebody asked for it.
    fn travelled(&self, message: MessageId) -> PathBuf {
        self.home.join("files").join(message.to_string()).join("message.eml")
    }

    /// Writes a file of a message where the user can open it.
    fn write_file(&self, name: &Path, bytes: &[u8]) -> Result<PathBuf> {
        let path = self.home.join("files").join(name);
        write(&path, bytes)?;
        quarantine(&path);
        Ok(path)
    }

    /// Deletes the copies of a draft's attachments.
    fn drop_files(&self, draft: &Draft) {
        let own = self.home.join("outgoing");
        for path in draft.files.iter().map(|file| &file.path).chain(&draft.original) {
            if let Some(folder) = path.parent().filter(|folder| folder.parent() == Some(&own)) {
                let _ = std::fs::remove_dir_all(folder);
            }
        }
    }
}

fn write(path: &Path, bytes: &[u8]) -> Result<()> {
    let written = || {
        let folder = path.parent().unwrap_or(Path::new("."));
        std::fs::create_dir_all(folder)?;
        // Under another name first: whoever finds the file finds all of it.
        let part = folder.join(".part");
        std::fs::write(&part, bytes)?;
        std::fs::rename(&part, path)
    };
    written().map_err(|error| Error::file(path, error))
}

/// Marks a file as downloaded, so that the system asks before it runs a program that came by mail.
fn quarantine(path: &Path) {
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::ffi::OsStrExt as _;
        let value = format!("0081;{:x};BetterLetter;", oauth::now());
        if let Ok(path) = std::ffi::CString::new(path.as_os_str().as_bytes()) {
            // SAFETY: both names are NUL-terminated and the value's pointer and length belong together.
            unsafe { libc::setxattr(path.as_ptr(), c"com.apple.quarantine".as_ptr(), value.as_ptr().cast(), value.len(), 0, 0) };
        }
    }
    #[cfg(not(target_os = "macos"))]
    let _ = path;
}

impl Engine {
    /// Opens the mail in `home` and starts every account.
    pub fn open(home: &Path, secrets: Arc<dyn Secrets>, keyring: Arc<dyn Keyring>, apps: Apps, options: Options) -> Result<(Engine, async_channel::Receiver<Event>)> {
        let store = Store::open(home)?;
        let (events, news) = async_channel::unbounded();
        let (wake, woken) = mpsc::channel();
        let inner = Arc::new(Inner {
            store,
            home: home.to_path_buf(),
            keys: Keys::new(secrets, apps),
            keyring,
            options: RwLock::new(options),
            offline: AtomicBool::new(false),
            events,
            links: Mutex::default(),
            outbox: Mutex::new(Some(wake)),
            threads: Mutex::default(),
            searches: AtomicU64::new(0),
            idle: search::Idle::default(),
            tasks: Mutex::default(),
            made: AtomicU64::new(0),
            carried: Mutex::default(),
            opened: Mutex::default(),
            at_seals: Mutex::default(),
            at_seal: Mutex::default(),
        });
        let engine = Engine { inner: inner.clone() };
        inner.clear_table();
        // What was only looked at last time.
        for folder in inner.store.folders()?.into_iter().filter(|folder| folder.role == Some(Role::Opened)) {
            inner.store.delete_rows(&inner.store.inside(folder.id, false)?)?;
        }
        for mut draft in inner.store.recover_drafts()? {
            let _ = engine.keep_draft(&mut draft);
        }
        for account in inner.store.accounts()? {
            inner.start(account);
        }
        let own = inner.clone();
        inner.spawn("outbox".into(), move || outbox::run(own, woken));
        let own = inner.clone();
        inner.spawn("tidying".into(), move || tidy(&own));
        Ok((engine, news))
    }

    pub fn store(&self) -> &Store {
        &self.inner.store
    }

    pub fn status(&self, account: AccountId) -> Status {
        self.inner.links.lock().unwrap().get(&account).map(|link| link.status()).unwrap_or_default()
    }

    pub fn set_apps(&self, apps: Apps) {
        *self.inner.keys.apps.write().unwrap() = apps;
    }

    pub fn options(&self) -> Options {
        self.inner.options()
    }

    pub fn set_options(&self, options: Options) {
        let before = std::mem::replace(&mut *self.inner.options.write().unwrap(), options.clone());
        if before.search_sealed != options.search_sealed {
            let (own, on) = (self.inner.clone(), options.search_sealed);
            self.inner.spawn("sealed words".into(), move || {
                if let Err(error) = if on { own.store.index_opened() } else { own.store.forget_sealed_words() } {
                    eprintln!("betterletter: the words of encrypted mail: {error}");
                }
            });
        }
        if before.check != options.check {
            for link in self.inner.links.lock().unwrap().values() {
                link.hang_up(link::Line::Watch);
                link.wake();
                if options.check != Check::ByHand {
                    link.tell(Command::Refresh);
                }
            }
        }
        self.inner.wake_outbox();
    }

    /// Whether the user took the app offline.
    pub fn is_offline(&self) -> bool {
        self.inner.online().is_err()
    }

    /// Cuts every account off the network, or lets all of them back. What is changed, written and sent meanwhile waits
    /// on this computer. A program that starts is online.
    pub fn set_offline(&self, on: bool) {
        if self.inner.offline.swap(on, Ordering::SeqCst) == on {
            return;
        }
        for link in self.inner.links.lock().unwrap().values() {
            if on {
                link.hang_up(link::Line::Work);
                link.hang_up(link::Line::Watch);
                link.tell(Command::Rest);
            } else {
                link.tell(Command::Refresh);
            }
        }
        if on {
            self.stop_search();
            self.inner.idle.forget_all();
        } else {
            // Whoever waits for these asks again.
            self.inner.store.forget_failures().into_iter().for_each(|message| self.inner.emit(Event::Body(message)));
        }
        self.inner.wake_outbox();
    }

    pub fn add_account(&self, account: &Account, kept: &Kept) -> Result<AccountId> {
        let id = self.inner.store.add_account(account)?;
        if !account.is_local()
            && let Err(error) = self.inner.keys.keep(&account.email, kept)
        {
            self.inner.store.remove_account(id)?;
            return Err(error);
        }
        self.inner.start(Account { id, ..account.clone() });
        self.inner.emit(Event::Accounts);
        Ok(id)
    }

    /// Saves changed settings; with new servers or a new password the account starts over with them.
    pub fn update_account(&self, account: &Account, kept: Option<&Kept>) -> Result<()> {
        let before = self.inner.store.account(account.id)?;
        if let Some(kept) = kept {
            self.inner.keys.forget_token(account);
            self.inner.keys.keep(&account.email, kept)?;
        }
        self.inner.store.update_account(account)?;
        let same = before.is_some_and(|before| {
            (&before.imap, &before.accepted, before.sign_in, before.provider) == (&account.imap, &account.accepted, account.sign_in, account.provider)
                && (before.off, before.files, before.pop_days, &before.roles, &before.aliases) == (account.off, account.files, account.pop_days, &account.roles, &account.aliases)
        });
        if !same || kept.is_some() {
            self.inner.start(account.clone());
        }
        self.inner.emit(Event::Accounts);
        self.inner.emit(Event::Mail(account.id));
        self.inner.wake_outbox();
        Ok(())
    }

    /// The account of the mailboxes that are only on this computer, made when there is none yet.
    pub fn local(&self) -> Result<AccountId> {
        if let Some(account) = self.inner.store.accounts()?.into_iter().find(Account::is_local) {
            return Ok(account.id);
        }
        // Not an address on purpose, so that nobody's mail looks like the user's own.
        self.add_account(&Account { email: "on-this-computer".into(), provider: Provider::Local, ..Account::default() }, &Kept::Password(String::new()))
    }

    /// Takes the account and its mail off this computer; the server keeps everything.
    pub fn remove_account(&self, id: AccountId) -> Result<()> {
        let Some(account) = self.inner.store.account(id)? else { return Ok(()) };
        self.inner.stop(id);
        self.inner.store.remove_account(id)?;
        self.inner.emit(Event::Accounts);
        self.inner.emit(Event::Mail(id));
        let own = self.inner.clone();
        self.inner.spawn("tidying".into(), move || tidy(&own));
        self.inner.keys.remove(&account.email)
    }

    /// Puts the accounts in this order wherever they are listed.
    pub fn order_accounts(&self, order: &[AccountId]) -> Result<()> {
        self.inner.store.order_accounts(order)?;
        self.inner.emit(Event::Accounts);
        Ok(())
    }

    /// Asks every account for new mail now, and an offline one to try again.
    pub fn refresh(&self) {
        for link in self.inner.links.lock().unwrap().values() {
            link.tell(Command::Refresh);
        }
        self.inner.wake_outbox();
    }

    /// Asks one account for new mail now.
    pub fn refresh_account(&self, account: AccountId) {
        self.inner.tell(account, Command::Refresh);
    }

    fn folders_of(&self, place: &Place) -> Result<Vec<(AccountId, FolderId)>> {
        let folders = self.inner.store.folders()?;
        let shown = |folder: &&Folder| match place {
            Place::Role(role) => folder.role == Some(*role),
            Place::Folder(id) => folder.id == *id,
            Place::Several(ids) => ids.contains(&folder.id),
            Place::Vip(_) => folder.role == Some(Role::Inbox),
            Place::Flagged(_) | Place::Reminders | Place::Smart(_) | Place::Search { .. } => false,
        };
        Ok(folders.iter().filter(shown).map(|folder| (folder.account, folder.id)).collect())
    }

    /// Tells the accounts what is on screen, so that it comes first.
    pub fn look(&self, place: &Place) -> Result<()> {
        let folders = self.folders_of(place)?;
        for (account, link) in &*self.inner.links.lock().unwrap() {
            link.tell(Command::Look(folders.iter().filter(|(own, _)| own == account).map(|(_, folder)| *folder).collect()));
        }
        // A flag can be on something older than what is kept here.
        if matches!(place, Place::Flagged(_)) {
            self.search("is:flagged", &Scope::default())?;
        }
        Ok(())
    }

    /// Asks for more of a place than is here. False when the servers have nothing older.
    pub fn load_older(&self, place: &Place) -> Result<bool> {
        self.inner.online()?;
        let folders = self.folders_of(place)?;
        let mut more = false;
        for (account, folder) in folders {
            if !self.inner.store.folder_state(folder)?.complete {
                self.inner.tell(account, Command::Do(Job::Older(folder)));
                more = true;
            }
        }
        Ok(more)
    }

    fn ask(&self, message: MessageId, job: Job) -> Result<()> {
        if let Some(message) = self.inner.store.message(message)? {
            self.inner.tell(message.account, Command::Do(job));
        }
        Ok(())
    }

    /// Asks for the text of a message; `Event::Body` says when it is here. An encrypted one is opened when it has come.
    pub fn fetch_body(&self, message: MessageId) -> Result<()> {
        if self.inner.store.message(message)?.is_some_and(|message| message.body == BodyState::Sealed) {
            self.unseal(message);
            return Ok(());
        }
        self.ask(message, Job::Body(message))
    }

    pub fn fetch_file(&self, file: AttachmentId) -> Result<()> {
        match self.inner.store.file(file)? {
            // It came out of an encrypted message, all of which is in memory.
            Some(own) if file < 0 => {
                self.inner.lay_out(own);
                Ok(())
            }
            Some(own) => self.ask(own.message, Job::File(file)),
            None => Ok(()),
        }
    }

    pub fn fetch_source(&self, message: MessageId) -> Result<()> {
        self.ask(message, Job::Source(message))
    }

    /// The file `fetch_source` makes, when there is one already.
    pub fn source(&self, message: MessageId) -> Option<PathBuf> {
        Some(self.inner.travelled(message)).filter(|path| path.exists())
    }

    /// Asks for the whole header of a message; `Event::Headers` says when the store has it.
    pub fn fetch_headers(&self, message: MessageId) -> Result<()> {
        self.ask(message, Job::Headers(message))
    }

    /// Asks how full a mailbox is; the answer comes as `Event::Usage`.
    pub fn fetch_usage(&self, account: AccountId) {
        self.inner.tell(account, Command::Do(Job::Usage));
    }

    /// Searches on the servers too; back comes in how many accounts. A new search ends the one before.
    pub fn search(&self, query: &str, scope: &Scope) -> Result<usize> {
        let folders = match &scope.inside {
            Some(inside) => Some(self.folders_of(inside)?.into_iter().map(|(_, folder)| folder).collect::<Vec<_>>()).filter(|folders| !folders.is_empty()),
            None => None,
        };
        search::start(&self.inner, query, scope, folders)
    }

    /// Ends a search nobody waits for any more.
    pub fn stop_search(&self) {
        self.inner.searches.fetch_add(1, Ordering::SeqCst);
    }

    fn push(&self) {
        for (account, link) in &*self.inner.links.lock().unwrap() {
            link.tell(Command::Do(Job::Push));
            self.inner.emit(Event::Mail(*account));
        }
    }

    pub fn change(&self, messages: &[MessageId], change: Change) -> Result<Undo> {
        let undo = self.inner.store.change(&self.inner.present(messages), change)?;
        self.push();
        Ok(undo)
    }

    /// Takes a change back. What went to another account comes from there the way it went.
    pub fn undo(&self, undo: &Undo) -> Result<()> {
        let rows = undo.renumbered(|id| self.present(id));
        self.inner.store.undo(&rows)?;
        self.inner.call_back(undo.to_carry_back())?;
        self.push();
        undo.to_unread().iter().try_for_each(|folder| self.edit(*folder, Edit::Unread(*folder)))
    }

    /// The number a message has now: one that went to another account has another one there.
    pub fn present(&self, message: MessageId) -> MessageId {
        self.inner.present(&[message])[0]
    }

    /// Moves messages to the archive, the trash, the junk or the inbox of the account each belongs to. The junk filter
    /// learns from what the user calls junk and what they take out of it.
    pub fn shelve(&self, messages: &[MessageId], role: Role) -> Result<Undo> {
        let messages = &self.inner.present(messages);
        let store = &self.inner.store;
        let junk = store.folders()?.into_iter().filter(|folder| folder.role == Some(Role::Junk)).map(|folder| folder.id).collect::<Vec<_>>();
        let mut undo = Undo::default();
        let mut lessons = Vec::new();
        // The provider's filter learns from these marks where the move alone does not teach it.
        if role == Role::Junk {
            undo = undo.and(store.change(messages, Change::Remove(Flags::NOT_JUNK))?).and(store.change(messages, Change::Add(Flags::JUNK))?);
            lessons = messages.to_vec();
        } else if role == Role::Inbox {
            for id in messages {
                if store.message(*id)?.is_some_and(|message| message.flags.has(Flags::JUNK) || junk.contains(&message.folder)) {
                    lessons.push(*id);
                }
            }
            undo = undo.and(store.change(&lessons, Change::Remove(Flags::JUNK))?).and(store.change(&lessons, Change::Add(Flags::NOT_JUNK))?);
        }
        undo = undo.and(self.inner.file(messages, role)?);
        if !lessons.is_empty() {
            let inner = self.inner.clone();
            self.inner.spawn("lesson".into(), move || {
                if let Err(error) = inner.learn(&lessons, role == Role::Junk) {
                    eprintln!("betterletter: junk filter: {error}");
                }
            });
        }
        self.push();
        Ok(undo)
    }

    /// Takes messages, or with `keep` copies of them, to a folder of any account. Copies cannot be undone.
    pub fn transfer(&self, messages: &[MessageId], folder: FolderId, keep: bool) -> Result<Undo> {
        let Some(target) = self.inner.store.folder(folder)? else { return Err(Error::Refused(Reason::FolderGone.into())) };
        let mut undo = Undo::default();
        for (account, messages) in self.inner.by_account(&self.inner.present(messages))? {
            if account == target.account && !keep {
                undo = undo.and(self.inner.store.change(&messages, Change::Move(folder))?);
                continue;
            }
            if !keep {
                undo = undo.and(self.inner.send_off(&messages)?);
            }
            self.inner.tell(account, Command::Do(Job::Carry(messages, folder, keep)));
        }
        self.push();
        Ok(undo)
    }

    /// Mutes the whole conversations these messages are in, or lets them be heard again.
    pub fn mute(&self, messages: &[MessageId], on: bool) -> Result<Undo> {
        let mut all: Vec<MessageId> = Vec::new();
        for id in messages {
            if let Some(message) = self.inner.store.message(*id)? {
                all.extend(self.inner.store.thread(message.thread)?);
            }
        }
        all.sort_unstable();
        all.dedup();
        self.change(&all, if on { Change::Add(Flags::MUTED) } else { Change::Remove(Flags::MUTED) })
    }

    /// Brings messages back to the top of the inbox at `at`, in seconds since 1970, or no longer.
    pub fn remind(&self, messages: &[MessageId], at: Option<i64>) -> Result<Undo> {
        let undo = self.change(messages, Change::Remind(at))?;
        self.inner.wake_outbox();
        Ok(undo)
    }

    fn marked(&self) {
        self.inner.emit(Event::Marks);
        for account in self.inner.links.lock().unwrap().keys() {
            self.inner.emit(Event::Mail(*account));
        }
    }

    /// Makes a sender a VIP, blocks them, or says where their mail belongs.
    pub fn mark_sender(&self, address: &Address, mark: Mark) -> Result<()> {
        self.inner.store.mark_sender(address, mark)?;
        self.marked();
        Ok(())
    }

    /// Who is in the address book of this computer, and in which groups.
    pub fn set_known(&self, people: &[Address], groups: &[(String, Vec<Address>)]) -> Result<()> {
        self.inner.store.set_known(people, groups)?;
        self.marked();
        Ok(())
    }

    pub fn save_smart(&self, smart: &mut Smart) -> Result<()> {
        self.inner.store.save_smart(smart)?;
        self.marked();
        Ok(())
    }

    pub fn order_smarts(&self, order: &[SmartId]) -> Result<()> {
        self.inner.store.order_smarts(order)?;
        self.inner.emit(Event::Marks);
        Ok(())
    }

    pub fn remove_smart(&self, id: SmartId) -> Result<()> {
        self.inner.store.remove_smart(id)?;
        self.marked();
        Ok(())
    }

    pub fn save_rule(&self, rule: &mut Rule) -> Result<()> {
        self.inner.store.save_rule(rule)?;
        self.inner.emit(Event::Marks);
        Ok(())
    }

    pub fn remove_rule(&self, id: RuleId) -> Result<()> {
        self.inner.store.remove_rule(id)?;
        self.inner.emit(Event::Marks);
        Ok(())
    }

    pub fn order_rules(&self, order: &[RuleId]) -> Result<()> {
        self.inner.store.order_rules(order)?;
        self.inner.emit(Event::Marks);
        Ok(())
    }

    /// Asks the rules about messages that are here already.
    pub fn apply_rules(&self, messages: &[MessageId]) -> Result<()> {
        for (account, messages) in self.inner.by_account(messages)? {
            self.inner.tell(account, Command::Do(Job::Rules(messages)));
        }
        Ok(())
    }

    /// Lets the junk filter forget everything it learnt.
    pub fn reset_junk(&self) -> Result<()> {
        self.inner.store.forget_words()
    }

    /// Takes the files out of a message for good. `note` stands in the place of each, with its name for `{name}`.
    pub fn remove_files(&self, message: MessageId, note: &str) -> Result<()> {
        self.ask(message, Job::Strip(message, note.to_string()))
    }

    /// Asks the server for a folder and everything in it anew.
    pub fn rebuild(&self, folder: FolderId) -> Result<()> {
        if let Some(own) = self.inner.store.folder(folder)? {
            self.inner.tell(own.account, Command::Do(Job::Rebuild(folder)));
        }
        Ok(())
    }

    /// Writes everything in a folder to `Name.mbox` in `to`. `Event::Task` tells how far it is.
    pub fn export(&self, folder: FolderId, to: &Path) -> Result<TaskId> {
        let folder = self.inner.store.folder(folder)?.ok_or_else(|| Error::Refused(Reason::FolderGone.into()))?;
        Ok(boxes::export(&self.inner, folder, to.to_path_buf()))
    }

    /// Takes mailboxes from files into new folders under `parent` on this computer.
    pub fn import(&self, paths: Vec<PathBuf>, parent: &str) -> Result<TaskId> {
        Ok(boxes::import(&self.inner, self.local()?, parent.to_string(), paths))
    }

    /// Takes the message out of an `.eml` file, to be read and answered like any other. It stands in no list, and unless
    /// the user moves it to a mailbox it is gone at the next start. The same file twice is one message.
    pub fn open_file(&self, path: &Path) -> Result<MessageId> {
        let raw = boxes::message(path)?;
        let account = self.local()?;
        let folder = self.inner.store.make_folder(account, "Opened", None, Some(Role::Opened))?;
        let digest = Sha256::digest(&raw).into();
        let mut opened = self.inner.opened.lock().unwrap();
        if let Some(id) = opened.get(&digest)
            && self.inner.store.message(*id)?.is_some_and(|message| message.folder == folder)
        {
            return Ok(*id);
        }
        let id = self.inner.store.add_local(account, folder, raw, Flags::SEEN, i64::MAX, false)?;
        opened.insert(digest, id);
        self.inner.emit(Event::Accounts);
        self.inner.emit(Event::Mail(account));
        Ok(id)
    }

    pub fn cancel_task(&self, task: TaskId) {
        if let Some(cancelled) = self.inner.tasks.lock().unwrap().get(&task) {
            cancelled.store(true, Ordering::Relaxed);
        }
    }

    /// A new folder, inside `parent` if given. The server gets it in a moment.
    pub fn make_folder(&self, account: AccountId, parent: Option<FolderId>, name: &str) -> Result<FolderId> {
        let folders: Vec<_> = self.inner.store.folders()?.into_iter().filter(|folder| folder.account == account).collect();
        let here = self.inner.store.account(account)?.is_some_and(|account| account.keeps_mail_here());
        let delimiter = folders.iter().find_map(|folder| folder.delimiter).or(here.then_some('/'));
        let spelled = folder_name(name, delimiter)?;
        let start = match folders.iter().find(|folder| Some(folder.id) == parent).zip(delimiter) {
            Some((parent, delimiter)) => format!("{}{delimiter}", parent.path),
            None => store::prefix(folders.iter().map(|folder| folder.path.as_str()), delimiter),
        };
        let path = start + &spelled;
        if folders.iter().any(|folder| folder.path.eq_ignore_ascii_case(&path)) {
            return Err(Error::Refused(Reason::Taken(name.trim().to_string()).into()));
        }
        let folder = self.inner.store.make_folder(account, &path, delimiter, None)?;
        self.inner.emit(Event::Accounts);
        self.push();
        Ok(folder)
    }

    /// Gives a folder another last name; what is inside stays inside.
    pub fn rename_folder(&self, folder: FolderId, name: &str) -> Result<()> {
        let Some(own) = self.inner.store.folder(folder)? else { return Ok(()) };
        self.rename(folder, Rename::To(folder_name(name, own.delimiter)?))
    }

    /// Puts a folder with everything in it into another one of the same account, or out of the one it is in. `order` is
    /// how the folders there follow each other from then on; without it the folder stands where its name puts it.
    pub fn move_folder(&self, folder: FolderId, parent: Option<FolderId>, order: &[FolderId]) -> Result<()> {
        self.rename(folder, Rename::Into(parent))?;
        if order.is_empty() { self.inner.store.forget_position(folder) } else { self.inner.store.order_folders(order) }
    }

    /// Puts folders that stand beside each other in the order the user wants.
    pub fn order_folders(&self, order: &[FolderId]) -> Result<()> {
        self.inner.store.order_folders(order)?;
        self.inner.emit(Event::Accounts);
        Ok(())
    }

    fn rename(&self, folder: FolderId, to: Rename) -> Result<()> {
        // What cannot be is said at once.
        renamed(&self.inner.store, folder, &to)?;
        self.edit(folder, Edit::Rename(folder, to))
    }

    fn edit(&self, folder: FolderId, edit: Edit) -> Result<()> {
        if let Some(own) = self.inner.store.folder(folder)? {
            self.inner.tell(own.account, Command::Do(Job::Edit(edit)));
        }
        Ok(())
    }

    /// Deletes a folder; its messages go to the trash.
    pub fn remove_folder(&self, folder: FolderId) -> Result<()> {
        self.edit(folder, Edit::Remove(folder))
    }

    /// Deletes everything in the trash or the junk for good.
    pub fn empty_folder(&self, folder: FolderId) -> Result<()> {
        self.edit(folder, Edit::Empty(folder))
    }

    /// Empties the trash or the junk of one account or of all of them.
    pub fn erase(&self, role: Role, account: Option<AccountId>) -> Result<()> {
        for folder in self.inner.store.folders()?.iter().filter(|folder| folder.role == Some(role) && account.is_none_or(|account| account == folder.account)) {
            self.empty_folder(folder.id)?;
        }
        Ok(())
    }

    /// Marks everything in a folder as read, on the server beyond what is here too.
    pub fn read_all(&self, folder: FolderId) -> Result<Undo> {
        let unread = self.inner.store.inside(folder, true)?;
        let undo = self.change(&unread, Change::Add(Flags::SEEN))?;
        self.edit(folder, Edit::ReadAll(folder))?;
        Ok(undo.read(folder))
    }

    /// Copies a file for a draft, so that moving or changing the original does no harm.
    pub fn attach(&self, path: &Path) -> Result<Attached> {
        let refused = |error: std::io::Error| Error::file(path, error);
        // A folder goes as an archive, for mail carries nothing but files.
        if path.is_dir() {
            let own = self.inner.outgoing(&mime::safe_name(&format!("{}.zip", path.file_name().unwrap_or_default().to_string_lossy())));
            std::fs::create_dir_all(own.parent().expect("a folder of its own")).map_err(refused)?;
            zip::pack(path, &own).map_err(refused)?;
            return Attached::of(&own).map_err(refused);
        }
        let file = Attached::of(path).map_err(refused)?;
        let own = self.inner.outgoing(&file.name);
        std::fs::create_dir_all(own.parent().expect("a folder of its own")).map_err(refused)?;
        std::fs::copy(path, &own).map_err(refused)?;
        Ok(Attached { path: own, ..file })
    }

    /// The same for something that is no file yet, such as a pasted picture.
    pub fn attach_bytes(&self, name: &str, bytes: &[u8]) -> Result<Attached> {
        self.inner.attach_bytes(name, bytes)
    }

    /// Saves a draft here and in the account's Drafts folder. An empty one is dropped.
    pub fn keep_draft(&self, draft: &mut Draft) -> Result<()> {
        if draft.is_empty() {
            return if draft.id > 0 { self.discard_draft(draft) } else { Ok(()) };
        }
        // Someone else's message is no draft of the user's to keep.
        if draft.kind == Kind::Redirect {
            return Ok(());
        }
        self.inner.store.save_draft(draft)?;
        let Some(account) = self.inner.store.account(draft.account)? else { return Ok(()) };
        let folder = self.inner.folder_for(&account, Role::Drafts)?;
        let mut raw = compose::build(draft, &compose::message_id(&draft.from), oauth::now(), true)?;
        // What is to be encrypted does not lie open on the server meanwhile. It is signed when it leaves.
        if draft.encrypt == Some(true) {
            raw = match self.inner.sealed_for_me(std::slice::from_ref(&draft.from), &raw) {
                Ok(sealed) => sealed,
                // Without the user's certificate the server gets a note in place of the words, which stay here.
                Err(_) => {
                    let note = Draft { text: self.inner.options().draft_note, below: String::new(), quote: None, files: Vec::new(), cards: Vec::new(), ..draft.clone() };
                    compose::build(&note, &compose::message_id(&draft.from), oauth::now(), true)?
                }
            };
        }
        self.inner.store.show_draft(draft.id, Some((folder, raw)))?;
        self.inner.tell(account.id, Command::Do(Job::Upload));
        self.inner.emit(Event::Mail(account.id));
        Ok(())
    }

    pub fn discard_draft(&self, draft: &Draft) -> Result<()> {
        if draft.id > 0 {
            self.inner.store.remove_draft(draft.id)?;
        }
        self.inner.drop_files(draft);
        self.inner.emit(Event::Outbox);
        self.push();
        Ok(())
    }

    /// Puts a draft in the outbox; it leaves at `at`, in seconds since 1970.
    pub fn send(&self, draft: &mut Draft, at: i64) -> Result<()> {
        // A message sent on as it is may be deleted from its mailbox before its copy leaves.
        if let Some(original) = draft.original.clone().filter(|original| !original.starts_with(self.inner.home.join("outgoing"))) {
            draft.original = Some(self.attach(&original)?.path);
        }
        self.inner.queue(draft, at)?;
        self.push();
        Ok(())
    }

    /// Takes a message back out of the outbox and puts it among the drafts again, or it would be lost with whatever
    /// shows it now. None when it is on its way or gone.
    pub fn cancel_send(&self, id: DraftId) -> Result<Option<Draft>> {
        let cancelled = self.inner.store.cancel_send(id)?;
        self.inner.emit(Event::Outbox);
        let Some(mut draft) = self.inner.store.draft(id)?.filter(|_| cancelled).map(|outgoing| outgoing.draft) else { return Ok(None) };
        self.inner.say(&draft, false)?;
        // Someone else's message is no draft of the user's to keep, and an answer to an invitation is a word and no text.
        if draft.kind == Kind::Redirect || draft.calendar.is_some() {
            self.inner.store.remove_draft(id)?;
            draft.id = 0;
        } else {
            self.keep_draft(&mut draft)?;
        }
        Ok(Some(draft))
    }

    /// Leaves a mailing list whose sender takes a single request for it (RFC 8058).
    pub fn unsubscribe(&self, url: &str) -> Result<()> {
        self.inner.online()?;
        let (status, _) = crate::http::post_form(url, &[("List-Unsubscribe", "One-Click")])?;
        if (200..400).contains(&status) { Ok(()) } else { Err(Error::Refused(Reason::Status(status).into())) }
    }

    /// Ends all work, first sending what waits only to be undone and pushing the last changes, within `patience`.
    pub fn close(&self, patience: Duration) {
        let deadline = Instant::now() + patience;
        let now = oauth::now();
        let online = !self.is_offline();
        let soon: Vec<DraftId> = self
            .inner
            .store
            .outbox()
            .unwrap_or_default()
            .into_iter()
            .filter(|outgoing| online && matches!(outgoing.state, DraftState::Queued(at) if at <= now + 60 && outgoing.error.is_none()))
            .map(|outgoing| outgoing.draft.id)
            .collect();
        for id in &soon {
            let _ = self.inner.store.set_draft_state(*id, DraftState::Queued(now), None);
        }
        self.inner.wake_outbox();
        let waits =
            |id: &DraftId| self.inner.store.draft(*id).ok().flatten().is_some_and(|outgoing| outgoing.state == DraftState::Sending || matches!(outgoing.state, DraftState::Queued(at) if at <= now));
        while soon.iter().any(waits) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        self.inner.outbox.lock().unwrap().take();
        if let Err(error) = self.erase_on_quitting() {
            eprintln!("betterletter: emptying on quitting: {error}");
        }
        let links: Vec<Arc<Link>> = self.inner.links.lock().unwrap().drain().map(|(_, link)| link).collect();
        for link in &links {
            link.hang_up(link::Line::Watch);
            link.tell(Command::Finish);
        }
        let threads: Vec<JoinHandle<()>> = self.inner.threads.lock().unwrap().drain(..).collect();
        // A server that does not answer must not keep the app open.
        let deadline = deadline.max(Instant::now() + Duration::from_millis(300));
        while Instant::now() < deadline && threads.iter().any(|thread| !thread.is_finished() && thread.thread().name().is_some_and(|name| name.starts_with("mail of"))) {
            std::thread::sleep(Duration::from_millis(10));
        }
        links.iter().for_each(|link| link.stop());
        self.inner.clear_table();
        let _ = self.inner.store.tidy();
    }

    /// Signs in to one server of an account as the app does, beside its own connections, and says how long that took.
    /// Blocks until the server answers.
    pub fn try_server(&self, account: &Account, side: Side) -> Result<Duration> {
        let secret = self.inner.keys.secret(account)?;
        let start = Instant::now();
        match side {
            Side::Incoming => try_incoming(account, &account.imap.user, &secret).map(|_| ())?,
            Side::Outgoing => try_outgoing(account, &account.smtp.user, &secret)?,
        }
        Ok(start.elapsed())
    }

    /// Junk and trash of the accounts that want them gone whenever the app quits.
    fn erase_on_quitting(&self) -> Result<()> {
        let store = &self.inner.store;
        for account in store.accounts()? {
            for (role, days) in [(Role::Junk, account.junk_days), (Role::Trash, account.trash_days)] {
                if days == Some(0)
                    && let Some(folder) = store.folder_with(account.id, role)?
                {
                    store.change(&store.inside(folder.id, false)?, Change::Delete)?;
                }
            }
        }
        Ok(())
    }
}

/// A folder name as the server spells it.
fn folder_name(name: &str, delimiter: Option<char>) -> Result<String> {
    let name = name.trim();
    if name.is_empty() || name.chars().any(char::is_control) || name.contains(['*', '%']) {
        return Err(Error::Refused(Reason::NoName.into()));
    }
    if let Some(delimiter) = delimiter.filter(|delimiter| name.contains(*delimiter)) {
        return Err(Error::Refused(Reason::Splits(delimiter).into()));
    }
    Ok(imap::utf7::encode(name))
}

/// The path a folder gets, or None when it has it already.
fn renamed(store: &Store, folder: FolderId, to: &Rename) -> Result<Option<(Folder, String)>> {
    let folders = store.folders()?;
    let of = |id: FolderId| folders.iter().find(|folder| folder.id == id);
    let Some(own) = of(folder) else { return Ok(None) };
    let cut = own.delimiter.and_then(|delimiter| Some(own.path.rfind(delimiter)? + delimiter.len_utf8())).unwrap_or(0);
    let (above, last) = own.path.split_at(cut);
    let path = match to {
        Rename::To(name) => format!("{above}{name}"),
        Rename::Into(parent) => match (parent.and_then(of), own.delimiter) {
            (Some(parent), Some(delimiter)) => {
                let inside = format!("{}{delimiter}", own.path);
                if parent.account != own.account || parent.id == own.id || parent.path.starts_with(&inside) {
                    return Err(Error::Refused(Reason::NotThere.into()));
                }
                format!("{}{delimiter}{last}", parent.path)
            }
            _ => store::prefix(folders.iter().filter(|other| other.account == own.account).map(|folder| folder.path.as_str()), own.delimiter) + last,
        },
    };
    if path == own.path {
        return Ok(None);
    }
    if let Some(other) = folders.iter().find(|other| other.account == own.account && other.id != own.id && other.path.eq_ignore_ascii_case(&path)) {
        return Err(Error::Refused(Reason::Taken(other.name.clone()).into()));
    }
    Ok(Some((own.clone(), path)))
}

/// Deletes the files of messages that are gone and of drafts that were sent.
fn tidy(inner: &Inner) {
    if let Ok(folders) = std::fs::read_dir(inner.home.join("files")) {
        for folder in folders.flatten() {
            let message: Option<MessageId> = folder.file_name().to_str().and_then(|name| name.parse().ok());
            if message.is_some_and(|message| matches!(inner.store.message(message), Ok(None))) {
                let _ = std::fs::remove_dir_all(folder.path());
            }
        }
    }
    let Ok(used) = inner.store.outgoing_files() else { return };
    let day_ago = std::time::SystemTime::now() - Duration::from_secs(24 * 3600);
    if let Ok(folders) = std::fs::read_dir(inner.home.join("outgoing")) {
        for folder in folders.flatten() {
            let old = folder.metadata().and_then(|details| details.modified()).is_ok_and(|modified| modified < day_ago);
            if old && !used.iter().any(|path| path.starts_with(folder.path())) {
                let _ = std::fs::remove_dir_all(folder.path());
            }
        }
    }
    let _ = inner.store.tidy();
}

/// Signs in to both servers with `kept`. Providers differ in what they call a user: the whole address or the part
/// before `@`; back comes the account with what worked.
pub fn check(account: &Account, kept: &Kept) -> std::result::Result<Account, (Side, Error)> {
    let mut account = account.clone();
    let secret = kept.secret();
    let users = |configured: &str| {
        let local = account.email.split('@').next().unwrap_or_default().to_string();
        let mut users = vec![configured.to_string(), account.email.clone(), local];
        users.retain(|user| !user.is_empty());
        let mut seen = Vec::new();
        users.retain(|user| {
            !seen.contains(user) && {
                seen.push(user.clone());
                true
            }
        });
        users.truncate(if matches!(secret, Secret::Token(_)) { 1 } else { 3 });
        users
    };
    let mut google = false;
    let user = first_that_works(users(&account.imap.user), |user| {
        google = try_incoming(&account, user, &secret)?;
        Ok(())
    });
    let user = user.map_err(|error| (Side::Incoming, error))?;
    let smtp = first_that_works(users(if account.smtp.user.is_empty() { &user } else { &account.smtp.user }), |user| try_outgoing(&account, user, &secret));
    account.imap.user = user;
    match smtp {
        Ok(user) => account.smtp.user = user,
        // With SMTP switched off in the tenant, mail leaves through Graph.
        Err(Error::SignIn(_)) if account.provider == Provider::Microsoft && account.sign_in == SignIn::OAuth => {}
        Err(error) => return Err((Side::Outgoing, error)),
    }
    if google {
        account.provider = Provider::Google;
    }
    Ok(account)
}

/// Signs in to the server mail comes from, and says whether it is Google's.
fn try_incoming(account: &Account, user: &str, secret: &Secret) -> Result<bool> {
    if account.protocol == Protocol::Pop {
        let mut client = pop::Client::connect(&account.imap, &account.accepted)?;
        client.sign_in(user, secret)?;
        client.quit()?;
        return Ok(false);
    }
    let mut client = imap::Client::connect(&account.imap, &account.accepted)?;
    client.sign_in(user, secret)?;
    let google = client.can("X-GM-EXT-1");
    client.sign_out();
    Ok(google)
}

fn try_outgoing(account: &Account, user: &str, secret: &Secret) -> Result<()> {
    let mut client = smtp::Client::connect(&account.smtp, &account.accepted)?;
    client.sign_in(user, secret)?;
    client.quit();
    Ok(())
}

fn first_that_works(users: Vec<String>, mut sign_in: impl FnMut(&str) -> Result<()>) -> Result<String> {
    let mut refusal = Error::SignIn("no user name".into());
    let mut first = true;
    for user in users {
        match sign_in(&user) {
            Ok(()) => return Ok(user),
            // The first refusal is about the name the provider says to use, so it explains the most.
            Err(error @ Error::SignIn(_)) => {
                if std::mem::take(&mut first) {
                    refusal = error;
                }
            }
            Err(error) => return Err(error),
        }
    }
    Err(refusal)
}

#[cfg(test)]
mod tests;
