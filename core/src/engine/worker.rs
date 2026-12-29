//! One thread per account that keeps its copy in step with the server over one connection. Work is cut into small jobs,
//! so that a message someone just opened never waits for the rest of a long download.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant, SystemTime};

use super::arrivals::Asked;
use super::link::{Line, Link, backoff, connect};
use super::options::Check;
use super::{Event, Inner, Status, renamed, roles, watch, write};
use crate::error::{Error, Reason, Result, Said};
use crate::imap::structure::Part;
use crate::imap::{Client, Fetched, Selected, sets};
use crate::mime::{self, Body, Layout, Whole};
use crate::model::{Account, AttachmentId, FilesAhead, Flags, FolderId, MessageId, Role};
use crate::net::own_addresses;
use crate::oauth;
use crate::smime;
use crate::store::{Arrived, FolderState, Opened, Read, Unsettled};

pub(super) enum Command {
    Do(Job),
    /// The folders on screen, which come first from now on.
    Look(Vec<FolderId>),
    /// The network came back, the computer woke up, or the user asked for new mail.
    Refresh,
    /// The user wants no traffic for now.
    Rest,
    /// Do what the user changed and end.
    Finish,
    Stop,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Job {
    /// The text of a message someone opened.
    Body(MessageId),
    File(AttachmentId),
    /// The whole message as a file.
    Source(MessageId),
    /// All of a sealed message, for somebody wants it opened or its signature checked.
    Unseal(MessageId),
    /// More of a folder than is kept by itself.
    Older(FolderId),
    /// What the user changed here.
    Push,
    /// Sent mail and drafts the server has yet to file.
    Upload,
    Edit(Edit),
    Folders,
    /// What is new in a folder; with `true` the flags too where the server does not count changes.
    Sync(FolderId, bool),
    /// New mail the junk filter and the rules have yet to look at.
    Receive,
    /// Messages for a folder of any account; with `true` a copy of them.
    Carry(Vec<MessageId>, FolderId, bool),
    /// The rules for messages the user chose.
    Rules(Vec<MessageId>),
    /// Everything the sender's program and the servers on the way wrote over a message.
    Headers(MessageId),
    /// Takes the files out of a message and leaves this note in their place.
    Strip(MessageId, String),
    /// How much room the mailbox takes.
    Usage,
    Rebuild(FolderId),
    Prefetch(FolderId),
    Fill(FolderId),
    /// Attachments of accounts that want them before anyone opens them.
    Files,
}

/// Where a folder goes or what it is called next. Its path is worked out when its turn comes: the change before may
/// still be on its way to the server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Rename {
    /// Encoded the way servers keep names.
    To(String),
    Into(Option<FolderId>),
}

/// What the user does to a folder itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Edit {
    Rename(FolderId, Rename),
    Remove(FolderId),
    Empty(FolderId),
    ReadAll(FolderId),
    /// Back to how it was before that.
    Unread(FolderId),
}

struct Entry {
    job: Job,
    due: Instant,
    order: u64,
    tries: u8,
}

/// Messages per request for headers.
const STEP: usize = 100;
/// How much of a folder is kept without being asked for: the inbox and what is on screen, and the others.
const WINDOW: (usize, usize) = (2000, 500);
/// How many of the newest messages have their text fetched ahead.
const DEPTH: (usize, usize) = (1000, 200);
/// Text fetched ahead at once, and the largest single one; a longer text waits until someone opens it.
const BATCH: u64 = 2 << 20;
pub(super) const LONG: u64 = 1 << 20;
/// How old in seconds new mail may be to be announced.
pub(super) const RECENT: i64 = 2 * 24 * 3600;

const POLL: Duration = Duration::from_secs(5 * 60);
const POLL_INBOX: Duration = Duration::from_secs(2 * 60);
const RELIST: Duration = Duration::from_secs(30 * 60);
/// How often to see whether the computer is in another network.
const LOOK_AROUND: Duration = Duration::from_secs(5);
/// A password can start to work again after the provider's bad day.
const RETRY_SIGN_IN: Duration = Duration::from_secs(30 * 60);

pub(super) struct Worker {
    pub(super) inner: Arc<Inner>,
    pub(super) account: Account,
    pub(super) link: Arc<Link>,
    commands: mpsc::Receiver<Command>,
    client: Option<Client>,
    queue: Vec<Entry>,
    /// What cannot be done while the user wants no traffic.
    parked: Vec<Entry>,
    order: u64,
    pub(super) inbox: Option<FolderId>,
    visible: Vec<FolderId>,
    /// The UIDs below the window of each folder, ascending, for as long as the program runs.
    older: HashMap<FolderId, Vec<u32>>,
    /// What was unread in a folder before everything in it was marked as read, by UID.
    unread: HashMap<FolderId, Vec<u32>>,
    /// Folders whose window is still being filled.
    filling: HashSet<FolderId>,
    /// Messages whose text did not come or is too long to fetch ahead, and files that did not come.
    skipped: HashSet<MessageId>,
    skipped_files: HashSet<AttachmentId>,
    failures: u32,
    retry_at: Option<Instant>,
    /// The server took this sign-in before, so a refusal now may be its bad day.
    welcome: bool,
    watched: bool,
    polled: Instant,
    polled_inbox: Instant,
    listed: Option<Instant>,
    clock: (SystemTime, Instant),
    /// Where this computer was in the network when it was last looked at.
    addresses: (BTreeSet<IpAddr>, Instant),
}

pub(super) fn run(inner: Arc<Inner>, account: Account, link: Arc<Link>, commands: mpsc::Receiver<Command>) {
    let now = Instant::now();
    let mut worker = Worker {
        inner,
        account,
        link,
        commands,
        client: None,
        queue: Vec::new(),
        parked: Vec::new(),
        order: 0,
        inbox: None,
        visible: Vec::new(),
        older: HashMap::new(),
        unread: HashMap::new(),
        filling: HashSet::new(),
        skipped: HashSet::new(),
        skipped_files: HashSet::new(),
        failures: 0,
        retry_at: None,
        welcome: false,
        watched: false,
        polled: now,
        polled_inbox: now,
        listed: None,
        clock: (SystemTime::now(), now),
        addresses: (own_addresses(), now),
    };
    worker.add(Job::Folders);
    worker.add(Job::Push);
    worker.add(Job::Upload);
    worker.add(Job::Receive);
    worker.add(Job::Files);
    while !worker.link.stopped() {
        // One message no code here expected must not end the account's mail.
        let round = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| worker.round()));
        match round {
            Ok(true) => {}
            Ok(false) => break,
            Err(_) => {
                worker.client = None;
                worker.wait_after(Reason::Bug.into());
            }
        }
    }
    if let Some(client) = worker.client.take().filter(|_| !worker.link.stopped()) {
        client.sign_out();
    }
}

impl Worker {
    /// One command, one job or one wait. False ends the thread.
    fn round(&mut self) -> bool {
        loop {
            match self.commands.try_recv() {
                Ok(command) => {
                    if !self.obey(command) {
                        return false;
                    }
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => return false,
            }
        }
        self.look_around();
        if self.inner.online().is_err() {
            self.rest();
        } else {
            self.queue.append(&mut self.parked);
        }
        let now = Instant::now();
        let wait = match self.retry_at.filter(|at| *at > now) {
            Some(at) => Some(at - now),
            None => self.queue.iter().map(|entry| entry.due.saturating_duration_since(now)).min().filter(|wait| !wait.is_zero()).or(if self.queue.is_empty() { Some(POLL) } else { None }),
        };
        let Some(wait) = wait else {
            self.step();
            return true;
        };
        if self.client.is_some() && self.retry_at.is_none() {
            self.link.set_status(&self.inner, Status::Online);
        }
        // Not longer, so that a wake from sleep is noticed soon.
        match self.commands.recv_timeout(wait.min(Duration::from_secs(20))) {
            Ok(command) => self.obey(command),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                self.poll();
                true
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => false,
        }
    }

    fn obey(&mut self, command: Command) -> bool {
        match command {
            Command::Do(job) => self.add(job),
            Command::Look(folders) => {
                for folder in &folders {
                    self.add(Job::Sync(*folder, true));
                    self.add(Job::Prefetch(*folder));
                }
                self.visible = folders;
            }
            Command::Refresh => {
                self.retry_at = None;
                self.failures = 0;
                // Another device may have made or renamed folders.
                self.listed = None;
                self.link.wake();
                self.poll_all();
            }
            Command::Rest => {}
            Command::Finish => {
                self.finish();
                return false;
            }
            Command::Stop => return false,
        }
        true
    }

    /// Without a connection only what is about this computer goes on.
    fn rest(&mut self) {
        self.client = None;
        (self.retry_at, self.failures) = (None, 0);
        if !self.account.is_local() {
            self.link.set_status(&self.inner, Status::Paused);
        }
    }

    /// The last things before the app ends, as long as the server is there.
    fn finish(&mut self) {
        if self.client.is_none() || self.retry_at.is_some() {
            return;
        }
        if let Err(error) = self.push().and_then(|_| self.upload()) {
            eprintln!("betterletter: {}: {error}", self.account.email);
        }
    }

    pub(super) fn add(&mut self, job: Job) {
        self.add_in(job, Duration::ZERO);
    }

    pub(super) fn add_in(&mut self, job: Job, delay: Duration) {
        let due = Instant::now() + delay;
        let same = |own: &Job| match (own, &job) {
            (Job::Sync(own, _), Job::Sync(folder, _)) => own == folder,
            // Out of a folder, back, and out again are three.
            (Job::Edit(_), _) => false,
            (own, job) => own == job,
        };
        if let Some(entry) = self.queue.iter_mut().chain(&mut self.parked).find(|entry| same(&entry.job)) {
            entry.due = entry.due.min(due);
            if let (Job::Sync(_, full), Job::Sync(_, asked)) = (&mut entry.job, &job) {
                *full |= asked;
            }
            return;
        }
        self.order += 1;
        self.queue.push(Entry { job, due, order: self.order, tries: 0 });
    }

    fn near(&self, folder: FolderId) -> bool {
        self.inbox == Some(folder) || self.visible.contains(&folder)
    }

    fn priority(&self, job: &Job) -> u8 {
        match job {
            Job::Body(_) | Job::File(_) | Job::Source(_) | Job::Unseal(_) | Job::Headers(_) | Job::Older(_) => 0,
            Job::Push | Job::Upload | Job::Usage => 1,
            Job::Edit(_) | Job::Strip(..) | Job::Rules(_) | Job::Rebuild(_) => 2,
            Job::Folders => 3,
            Job::Receive => 4,
            Job::Sync(folder, _) if self.near(*folder) => 4,
            Job::Carry(..) => 5,
            Job::Prefetch(folder) if self.near(*folder) => 5,
            Job::Fill(folder) if self.near(*folder) => 6,
            Job::Sync(..) => 7,
            Job::Fill(_) => 8,
            Job::Prefetch(_) => 9,
            Job::Files => 10,
        }
    }

    fn step(&mut self) {
        let now = Instant::now();
        let next = self.queue.iter().enumerate().filter(|(_, entry)| entry.due <= now).min_by_key(|(_, entry)| (self.priority(&entry.job), entry.order)).map(|(at, _)| at);
        let Some(mut entry) = next.map(|at| self.queue.remove(at)) else { return };
        // The connection may have died of old age while nothing went over it, which the first try finds out.
        let reused = self.client.is_some();
        match self.perform(&entry.job) {
            Ok(()) => self.failures = 0,
            // Whatever the server's last word was: the connection was cut here.
            Err(error) if self.inner.online().is_err() && error.is_on_the_way() => self.put_off(entry),
            // Back online before the refusal arrived.
            Err(Error::Paused) => self.queue.push(entry),
            Err(error) if error.is_temporary() => {
                let connected = self.client.take().is_some();
                entry.tries += 1;
                if reused && entry.tries == 1 {
                    self.queue.push(entry);
                    return;
                }
                if connected && entry.tries > 3 {
                    // The server hangs up over this very job: without it the rest can go on.
                    self.give_up(entry.job, error.clone());
                } else {
                    self.queue.push(entry);
                }
                self.wait_after(error.said());
            }
            Err(error) if error.needs_user() => {
                self.client = None;
                self.queue.push(entry);
                if self.welcome && matches!(error, Error::SignIn(_)) {
                    self.welcome = false;
                    self.wait_after(error.said());
                    return;
                }
                self.link.set_status(&self.inner, Status::Blocked(error));
                self.retry_at = Some(Instant::now() + RETRY_SIGN_IN);
            }
            Err(error) => self.give_up(entry.job, error),
        }
    }

    /// Something the user waits for is refused, as they can go online for it. The rest is done when they do.
    fn put_off(&mut self, entry: Entry) {
        self.client = None;
        match entry.job {
            Job::File(_) | Job::Source(_) | Job::Unseal(_) | Job::Headers(_) | Job::Usage | Job::Edit(_) | Job::Strip(..) | Job::Rebuild(_) => self.give_up(entry.job, Error::Paused),
            _ => self.parked.push(entry),
        }
    }

    fn wait_after(&mut self, reason: Said) {
        self.failures += 1;
        self.retry_at = Some(Instant::now() + backoff(self.failures));
        self.link.set_status(&self.inner, Status::Offline(reason));
    }

    /// A job that will not work however often it is tried.
    fn give_up(&mut self, job: Job, error: Error) {
        match job {
            Job::Body(message) => {
                let _ = self.inner.store.fail_body(message);
                self.inner.emit(Event::Body(message));
            }
            Job::File(file) => self.inner.emit(Event::File(file, Err(error))),
            Job::Source(message) => self.inner.emit(Event::Source(message, Err(error))),
            Job::Unseal(message) => self.inner.settle_seal(message, Opened::failed(error)),
            Job::Headers(message) => self.inner.emit(Event::Headers(message)),
            Job::Usage => self.inner.emit(Event::Usage(self.account.id, None)),
            Job::Edit(_) => {
                self.inner.emit(Event::Refused(self.account.id, error));
                self.add(Job::Folders);
            }
            Job::Carry(..) | Job::Strip(..) | Job::Rules(_) | Job::Rebuild(_) => self.inner.emit(Event::Refused(self.account.id, error)),
            Job::Receive => {
                eprintln!("betterletter: {}: new mail was not looked through: {error}", self.account.email);
                // Better unsorted than unseen.
                let fresh = self.inner.store.fresh(self.account.id).unwrap_or_default();
                let _ = self.inner.store.settle_fresh(&fresh.iter().map(|(id, _)| *id).collect::<Vec<_>>());
                let _ = self.announce(&fresh.into_iter().filter(|(_, news)| *news).map(|(id, _)| id).collect::<Vec<_>>(), Asked::default());
            }
            Job::Upload => self.add_in(Job::Upload, Duration::from_secs(15 * 60)),
            _ => {
                eprintln!("betterletter: {}: {job:?}: {error}", self.account.email);
                // Another device may have renamed or deleted the folder.
                if matches!(job, Job::Sync(..)) && self.listed.is_some_and(|listed| listed.elapsed() > Duration::from_secs(60)) {
                    self.add(Job::Folders);
                }
            }
        }
    }

    fn perform(&mut self, job: &Job) -> Result<()> {
        if self.account.keeps_mail_here() && self.perform_here(job)? {
            return Ok(());
        }
        match job {
            Job::Body(message) => self.body(*message),
            Job::File(file) => self.file(*file),
            Job::Source(message) => self.source(*message),
            Job::Unseal(message) => self.unseal(*message),
            Job::Older(folder) => self.fill(*folder, STEP * 2, false),
            Job::Push => self.push(),
            Job::Upload => self.upload(),
            Job::Edit(edit) => self.edit(edit),
            Job::Folders => self.folders(),
            Job::Sync(folder, full) => self.sync(*folder, *full),
            Job::Receive => self.receive(),
            Job::Carry(messages, to, keep) => self.carry_on(messages, *to, *keep),
            Job::Rules(messages) => self.apply_rules(messages),
            Job::Headers(message) => {
                self.whole_header(*message)?;
                self.inner.emit(Event::Headers(*message));
                Ok(())
            }
            Job::Strip(message, note) => self.strip(*message, note),
            Job::Usage => {
                let usage = self.client()?.quota()?;
                self.inner.emit(Event::Usage(self.account.id, usage));
                Ok(())
            }
            Job::Rebuild(folder) => {
                self.inner.store.rebuild(*folder)?;
                self.older.remove(folder);
                self.changed();
                self.sync(*folder, true)
            }
            Job::Prefetch(folder) => self.prefetch(*folder),
            Job::Fill(folder) => self.fill(*folder, STEP, true),
            Job::Files => self.files_ahead(),
        }
    }

    pub(super) fn client(&mut self) -> Result<&mut Client> {
        if self.client.is_none() {
            if !matches!(self.link.status(), Status::Offline(_) | Status::Blocked(_)) {
                self.link.set_status(&self.inner, Status::Connecting);
            }
            let client = connect(&self.inner, &self.account, &self.link, Line::Work)?;
            let watch = client.can("IDLE") && !std::mem::replace(&mut self.watched, true);
            self.client = Some(client);
            (self.retry_at, self.welcome) = (None, true);
            self.link.set_status(&self.inner, Status::Busy);
            if watch {
                let (inner, account, link) = (self.inner.clone(), self.account.clone(), self.link.clone());
                self.inner.spawn(format!("inbox of {}", self.account.id), move || watch::run(inner, account, link));
            } else {
                self.link.wake();
            }
            // Anything may have happened while there was no connection.
            self.poll_all();
        } else {
            self.link.set_status(&self.inner, Status::Busy);
        }
        Ok(self.client.as_mut().expect("connected above"))
    }

    /// After a sleep and in another network the connections look alive and are not. What failed before is tried at once
    /// then, as the network may be back.
    fn look_around(&mut self) {
        let (wall, up) = (SystemTime::now(), Instant::now());
        let slept = wall.duration_since(self.clock.0).unwrap_or_default().saturating_sub(up - self.clock.1);
        self.clock = (wall, up);
        let moved = self.addresses.1.elapsed() >= LOOK_AROUND && {
            let addresses = own_addresses();
            let moved = addresses != self.addresses.0;
            self.addresses = (addresses, up);
            moved
        };
        if slept > Duration::from_secs(30) || moved {
            self.client = None;
            self.link.hang_up(Line::Watch);
            (self.retry_at, self.failures) = (None, 0);
            self.poll_all();
        }
    }

    fn poll(&mut self) {
        let (all, inbox) = match self.inner.options().check {
            Check::Always => (POLL, if self.link.watching.load(Ordering::Relaxed) { POLL } else { POLL_INBOX }),
            Check::Every(minutes) => {
                let wait = Duration::from_secs(u64::from(minutes.max(1)) * 60);
                (wait, wait)
            }
            Check::ByHand => return,
        };
        if self.polled.elapsed() >= all {
            self.poll_all();
        } else if self.polled_inbox.elapsed() >= inbox {
            self.polled_inbox = Instant::now();
            if let Some(inbox) = self.inbox {
                self.add(Job::Sync(inbox, false));
            }
        }
    }

    fn poll_all(&mut self) {
        let now = Instant::now();
        (self.polled, self.polled_inbox) = (now, now);
        if self.listed.is_none_or(|listed| listed.elapsed() >= RELIST) {
            self.add(Job::Folders);
        } else {
            for (folder, _) in self.inner.store.synced(self.account.id).unwrap_or_default() {
                self.add(Job::Sync(folder, false));
            }
        }
        self.add(Job::Upload);
        self.add(Job::Push);
    }

    pub(super) fn changed(&self) {
        self.inner.emit(Event::Mail(self.account.id));
    }

    fn folders(&mut self) -> Result<()> {
        let mut found = roles::found(&self.client()?.list()?);
        roles::prefer(&mut found, &self.account.roles);
        let account = self.account.id;
        if self.inner.store.sync_folders(account, &found)? {
            self.inner.emit(Event::Accounts);
        }
        self.listed = Some(Instant::now());
        let folders = self.inner.store.synced(account)?;
        self.inbox = folders.iter().find(|(_, role)| *role == Some(Role::Inbox)).map(|(id, _)| *id);
        for (folder, _) in folders {
            self.add(Job::Sync(folder, false));
        }
        Ok(())
    }

    fn sync(&mut self, id: FolderId, full: bool) -> Result<()> {
        let inner = self.inner.clone();
        let store = &inner.store;
        let Some((path, _)) = store.spot(id)? else { return Ok(()) };
        let mut state = store.folder_state(id)?;
        let status = self.client()?.status(&path)?;
        let same = state.uid_validity == status.uid_validity.max(1)
            && (status.uid_next, status.messages, status.unseen) == (state.uid_next, state.messages, state.unseen)
            && status.uid_next != 0
            && status.modseq.is_none_or(|modseq| modseq == state.modseq);
        if same && !(full && status.modseq.is_none()) {
            return Ok(());
        }
        let selected = self.client()?.select(&path)?;
        let validity = selected.uid_validity.max(1);
        if state.uid_validity != validity {
            if state.uid_validity != 0 {
                store.forget_uids(id)?;
                self.older.remove(&id);
            }
            return self.begin(id, &selected, status.unseen);
        }
        let before = state.high;
        let mut new = Vec::new();
        if selected.uid_next == 0 || selected.uid_next > before + 1 {
            // The range `9:*` always has the last message, even when it is older than 9.
            new = self.client()?.search(&format!("UID {}:*", before + 1))?;
            new.retain(|uid| *uid > before);
        }
        // After a long time away the news comes in pieces, with what the user does in between.
        let more = new.len() > STEP * 3;
        new.truncate(STEP * 3);
        for uids in new.chunks(STEP) {
            self.take_in(id, uids, true)?;
            state.high = uids.last().copied().unwrap_or(state.high);
            store.set_folder_state(id, &state)?;
        }
        if more {
            self.add(Job::Sync(id, full));
            return Ok(());
        }
        if new.is_empty() {
            state.high = state.high.max(selected.uid_next.saturating_sub(1));
        }
        let mut changed = !new.is_empty() || status.unseen != state.unseen;
        let known: Vec<u32> = store.uids(id, 0)?.into_iter().filter(|uid| *uid <= before).collect();
        // A search brings in messages from below the window; they are looked after one by one.
        let mut watched = sets(&known.iter().copied().filter(|uid| *uid < state.low).collect::<Vec<_>>());
        if state.low <= before {
            watched.push(format!("{}:{before}", state.low));
        }
        let mut here: Option<HashSet<u32>> = None;
        let mut flags = Vec::new();
        match selected.modseq.filter(|_| state.modseq > 0) {
            Some(modseq) => {
                if modseq != state.modseq {
                    for set in &watched {
                        let since = format!("(UID FLAGS) (CHANGEDSINCE {})", state.modseq);
                        self.client()?.fetch(set, &since, &mut |fetched| flags.extend(fetched.flags.map(|flags| (fetched.uid, Flags::of(&flags)))))?;
                    }
                }
                if full || selected.messages as usize != state.messages as usize + new.len() {
                    let mut found = HashSet::new();
                    for set in &watched {
                        found.extend(self.client()?.search(&format!("UID {set}"))?);
                    }
                    here = Some(found);
                }
            }
            None => {
                let mut found = HashSet::new();
                for set in &watched {
                    self.client()?.fetch(set, "(UID FLAGS)", &mut |fetched| {
                        if let Some(own) = fetched.flags {
                            found.insert(fetched.uid);
                            flags.push((fetched.uid, Flags::of(&own)));
                        }
                    })?;
                }
                here = Some(found);
            }
        }
        changed |= store.sync_flags(id, &flags, Flags::kept(|name| selected.keeps(name)))? > 0;
        if let Some(here) = here {
            let gone: Vec<u32> = known.iter().copied().filter(|uid| !here.contains(uid)).collect();
            changed |= store.vanish(id, &gone)? > 0;
            let known: HashSet<u32> = known.into_iter().collect();
            let mut missing: Vec<u32> = here.into_iter().filter(|uid| *uid <= before && *uid >= state.low && !known.contains(uid)).collect();
            missing.sort_unstable();
            missing.truncate(STEP * 3);
            for uids in missing.chunks(STEP) {
                self.take_in(id, uids, false)?;
            }
        }
        state = FolderState { uid_next: selected.uid_next, modseq: selected.modseq.unwrap_or(0), messages: selected.messages, unseen: status.unseen, ..state };
        store.set_folder_state(id, &state)?;
        if !self.filling.contains(&id) {
            store.drop_lost(id)?;
        }
        if changed {
            self.changed();
            self.add(Job::Prefetch(id));
        }
        if !state.complete && !self.filling.contains(&id) && store.count(id)? < self.window(id) {
            self.filling.insert(id);
            self.add(Job::Fill(id));
        }
        // A message that waited for its number here can go on now.
        self.add(Job::Push);
        Ok(())
    }

    fn window(&self, folder: FolderId) -> usize {
        if self.near(folder) { WINDOW.0 } else { WINDOW.1 }
    }

    /// The first look into a folder: its newest messages, and a list of the rest to go on with.
    fn begin(&mut self, id: FolderId, selected: &Selected, unseen: u32) -> Result<()> {
        let uids = if selected.messages == 0 { Vec::new() } else { self.client()?.search("ALL")? };
        let high = uids.last().copied().unwrap_or(0).max(selected.uid_next.saturating_sub(1));
        let state = FolderState {
            uid_validity: selected.uid_validity.max(1),
            uid_next: selected.uid_next,
            modseq: selected.modseq.unwrap_or(0),
            messages: selected.messages,
            unseen,
            low: high + 1,
            high,
            complete: uids.is_empty(),
        };
        self.inner.store.set_folder_state(id, &state)?;
        self.older.insert(id, uids);
        self.filling.insert(id);
        self.fill(id, STEP, true)
    }

    /// Takes in the next `amount` of older messages; with `goes_on` until the window is full.
    fn fill(&mut self, id: FolderId, amount: usize, goes_on: bool) -> Result<()> {
        let inner = self.inner.clone();
        let store = &inner.store;
        let Some((path, _)) = store.spot(id)? else { return Ok(()) };
        let mut state = store.folder_state(id)?;
        if state.uid_validity == 0 {
            self.add(Job::Sync(id, false));
            return Ok(());
        }
        if !state.complete {
            let selected = self.client()?.enter(&path)?;
            if selected.uid_validity.max(1) != state.uid_validity {
                self.add(Job::Sync(id, false));
                return Ok(());
            }
            if !self.older.contains_key(&id) {
                let uids = if state.low > 1 { self.client()?.search(&format!("UID 1:{}", state.low - 1))? } else { Vec::new() };
                self.older.insert(id, uids);
            }
            let older = self.older.get_mut(&id).expect("listed above");
            older.truncate(older.partition_point(|uid| *uid < state.low));
            let batch = older.split_off(older.len().saturating_sub(amount));
            let rest = older.len();
            for uids in batch.rchunks(STEP) {
                // Booked only when it is here: after a broken connection the same ones are asked for again.
                if let Err(error) = self.take_in(id, uids, false) {
                    self.older.remove(&id);
                    return Err(error);
                }
                state.low = uids[0];
                store.set_folder_state(id, &state)?;
            }
            if rest == 0 {
                (state.complete, state.low) = (true, 1);
                store.set_folder_state(id, &state)?;
            }
        }
        if goes_on && !state.complete && store.count(id)? < self.window(id) {
            self.add(Job::Fill(id));
        } else if goes_on {
            self.filling.remove(&id);
            store.drop_lost(id)?;
        }
        self.changed();
        self.add(Job::Prefetch(id));
        Ok(())
    }

    /// Fetches the headers of `uids` in the open folder and books them; with `fresh` as mail that just came: that of
    /// the inbox is to be looked through.
    fn take_in(&mut self, id: FolderId, uids: &[u32], fresh: bool) -> Result<()> {
        let arrived = headers(self.client()?, uids)?;
        let rows = self.inner.store.arrive(self.account.id, id, &arrived)?;
        let role = self.inner.store.spot(id)?.and_then(|(_, role)| role);
        // What came while this computer was off for days is no news.
        let recent = oauth::now() - RECENT;
        if fresh && role.is_none() {
            // Put here by the server, unless it is a copy or was moved by hand.
            let new: Vec<MessageId> =
                rows.iter().zip(&arrived).filter(|((_, new), message)| *new && message.internal_date > recent && !message.flags.has(Flags::SEEN)).map(|((id, _), _)| *id).collect();
            let new = self.inner.store.only_copies(&new)?;
            if !new.is_empty() {
                self.inner.emit(Event::Elsewhere(self.account.id, new));
            }
        }
        if fresh && role == Some(Role::Inbox) {
            for news in [true, false] {
                let new: Vec<MessageId> = rows.iter().zip(&arrived).filter(|((_, new), message)| *new && (message.internal_date > recent) == news).map(|((id, _), _)| *id).collect();
                if !new.is_empty() {
                    self.inner.store.set_fresh(&new, news)?;
                    self.add(Job::Receive);
                }
            }
        }
        self.changed();
        if self.account.files != FilesAhead::None {
            self.add(Job::Files);
        }
        Ok(())
    }

    /// Fetches one attachment nobody asked for yet, and looks for the next one.
    fn files_ahead(&mut self) -> Result<()> {
        let since = match self.account.files {
            FilesAhead::None => return Ok(()),
            FilesAhead::Recent => oauth::now() - 31 * 24 * 3600,
            FilesAhead::All => 0,
        };
        let Some(file) = self.inner.store.next_file(self.account.id, since, &self.skipped_files)? else { return Ok(()) };
        match self.file(file) {
            Err(error) if error.is_on_the_way() => return Err(error),
            Err(_) => drop(self.skipped_files.insert(file)),
            Ok(()) => {}
        }
        self.add(Job::Files);
        Ok(())
    }

    /// The text of the newest messages, a few at a time.
    fn prefetch(&mut self, id: FolderId) -> Result<()> {
        let depth = if self.near(id) { DEPTH.0 } else { DEPTH.1 };
        let rows = self.inner.store.bodiless(id, depth, 60 + self.skipped.len())?;
        let (mut batch, mut size) = (Vec::new(), 0);
        for (message, uid, part) in rows {
            let length = self.weight(message, part.as_ref())?;
            if self.skipped.contains(&message) {
                continue;
            }
            if length > LONG {
                self.skipped.insert(message);
                continue;
            }
            if batch.len() == 20 || size + length > BATCH {
                break;
            }
            size += length;
            batch.push((message, uid, part));
        }
        if batch.is_empty() {
            return Ok(());
        }
        let Some((path, _)) = self.inner.store.spot(id)? else { return Ok(()) };
        self.client()?.enter(&path)?;
        let asked: Vec<MessageId> = batch.iter().map(|(message, ..)| *message).collect();
        let came = self.bodies(batch)?;
        self.skipped.extend(asked.into_iter().filter(|message| !came.contains(message)));
        self.changed();
        self.add(Job::Prefetch(id));
        Ok(())
    }

    /// How much has to come for the text of a message.
    pub(super) fn weight(&self, message: MessageId, part: Option<&Part>) -> Result<u64> {
        Ok(match part.filter(|part| !smime::seal(part).is_closed()) {
            Some(part) => mime::layout(part).text.iter().map(|part| part.size).sum(),
            None => self.inner.store.message(message)?.map_or(0, |message| message.size),
        })
    }

    /// Fetches the text of messages in the open folder; back come those whose text is here now, or that are here and take
    /// a key.
    pub(super) fn bodies(&mut self, rows: Vec<(MessageId, u32, Option<Part>)>) -> Result<HashSet<MessageId>> {
        let mut came = HashSet::new();
        let mut found: Vec<(MessageId, Body)> = Vec::new();
        let mut whole: Vec<(MessageId, u32)> = Vec::new();
        let mut groups: BTreeMap<String, Vec<(MessageId, u32, Layout)>> = BTreeMap::new();
        for (message, uid, part) in rows {
            match part.filter(|part| !smime::seal(part).is_closed()).map(|part| mime::layout(&part)) {
                None => whole.push((message, uid)),
                // A bare file has no text to wait for.
                Some(layout) if layout.text.is_empty() => found.push((message, Body::default())),
                Some(layout) => {
                    let items = layout.text.iter().map(|part| format!("BODY.PEEK[{}]", part.section)).collect::<Vec<_>>().join(" ");
                    groups.entry(items).or_default().push((message, uid, layout));
                }
            }
        }
        for (items, group) in groups {
            let uids: Vec<u32> = group.iter().map(|(_, uid, _)| *uid).collect();
            for set in sets(&uids) {
                let answer = self.client()?.fetch(&set, &format!("(UID {items})"), &mut |fetched| {
                    if let Some((message, _, layout)) = group.iter().find(|(_, uid, _)| *uid == fetched.uid).filter(|_| !fetched.sections.is_empty()) {
                        found.push((*message, mime::body(layout, |section| fetched.section(section).map(<[u8]>::to_vec))));
                    }
                });
                match answer {
                    // The server cannot take one of them apart: each comes whole then.
                    Err(Error::Refused(_)) => whole.extend(group.iter().filter(|(message, ..)| !found.iter().any(|(own, _)| own == message)).map(|(message, uid, _)| (*message, *uid))),
                    other => other?,
                }
            }
        }
        for (message, uid) in whole {
            match self.client()?.section(uid, "") {
                Ok(Some(raw)) => {
                    let Some(whole) = Whole::parse(raw.clone()) else { continue };
                    let read = Read::of(&whole, &raw);
                    // Only the whole message told what is in it.
                    if read.seal.is_closed() || self.inner.store.structure(message)?.is_none() {
                        if read.body.is_none() {
                            self.inner.keep_sealed(message, &raw)?;
                        }
                        self.inner.store.set_read(message, &read)?;
                        came.insert(message);
                    } else {
                        found.push((message, read.body.unwrap_or_default()));
                    }
                }
                Ok(None) | Err(Error::Refused(_)) => {}
                Err(error) => return Err(error),
            }
        }
        for (message, body) in &found {
            self.inner.store.set_body(*message, body)?;
            came.insert(*message);
        }
        Ok(came)
    }

    fn body(&mut self, message: MessageId) -> Result<()> {
        if self.inner.store.body(message)?.is_none()
            && let Some((folder, uid)) = self.inner.store.place(message)?
            && let Some((path, _)) = self.inner.store.spot(folder)?
        {
            self.client()?.enter(&path)?;
            let part = self.inner.store.structure(message)?;
            if self.bodies(vec![(message, uid, part)])?.is_empty() {
                self.inner.store.fail_body(message)?;
            }
            self.changed();
        }
        self.inner.emit(Event::Body(message));
        Ok(())
    }

    /// The bytes of a whole message, from here when they are here.
    pub(super) fn raw(&mut self, message: MessageId) -> Result<Vec<u8>> {
        if let Some(raw) = self.inner.whole(message)? {
            return Ok(raw);
        }
        let gone = || Error::Refused(Reason::MessageGone.into());
        let (folder, uid) = self.inner.store.place(message)?.ok_or_else(gone)?;
        let (path, _) = self.inner.store.spot(folder)?.ok_or_else(gone)?;
        self.client()?.enter(&path)?;
        self.client()?.section(uid, "")?.ok_or_else(gone)
    }

    fn file(&mut self, id: AttachmentId) -> Result<()> {
        let gone = || Error::Refused(Reason::MessageGone.into());
        let file = self.inner.store.file(id)?.ok_or_else(gone)?;
        if let Some(path) = file.path {
            self.inner.emit(Event::File(id, Ok(path)));
            return Ok(());
        }
        let local = self.inner.store.upload(file.message)?.is_some();
        let closed = self.inner.store.message(file.message)?.is_some_and(|message| message.seal.is_closed());
        let bytes = if local || closed || self.inner.store.structure(file.message)?.is_none() {
            let raw = self.raw(file.message)?;
            // The section is one of the message inside.
            let raw = if closed { smime::bare(&raw).unwrap_or(raw) } else { raw };
            let whole = Whole::parse(raw).ok_or_else(|| Error::Refused(Reason::MessageBroken.into()))?;
            whole.attachments().into_iter().find(|(own, _)| own.section == file.section).map(|(_, bytes)| bytes).ok_or_else(gone)?
        } else {
            let (folder, uid) = self.inner.store.place(file.message)?.ok_or_else(gone)?;
            let (path, _) = self.inner.store.spot(folder)?.ok_or_else(gone)?;
            self.client()?.enter(&path)?;
            mime::decode(&file.encoding, &self.client()?.section(uid, &file.section)?.ok_or_else(gone)?)
        };
        let path = self.inner.write_file(&PathBuf::from(file.message.to_string()).join(id.to_string()).join(&file.name), &bytes)?;
        self.inner.store.set_file_path(id, &path, bytes.len() as u64)?;
        self.inner.emit(Event::File(id, Ok(path)));
        Ok(())
    }

    fn source(&mut self, message: MessageId) -> Result<()> {
        let path = self.inner.travelled(message);
        if !path.exists() {
            let raw = self.raw(message)?;
            write(&path, &raw)?;
        }
        self.inner.emit(Event::Source(message, Ok(path)));
        Ok(())
    }

    /// Makes the server agree with what the user sees.
    fn push(&mut self) -> Result<()> {
        let inner = self.inner.clone();
        let store = &inner.store;
        for (folder, path) in store.pending_folders(self.account.id)? {
            match self.client()?.create(&path) {
                // It may be there already, made by another program a moment ago.
                Err(Error::Refused(text)) if self.client()?.status(&path).is_err() => {
                    store.remove_folder(folder)?;
                    self.inner.emit(Event::Refused(self.account.id, Error::Refused(text)));
                }
                Err(Error::Refused(_)) | Ok(()) => store.folder_made(folder)?,
                Err(error) => return Err(error),
            }
            self.inner.emit(Event::Accounts);
        }
        let mut folders: BTreeMap<FolderId, Vec<Unsettled>> = BTreeMap::new();
        for row in store.unsettled(self.account.id)? {
            folders.entry(row.server_folder).or_default().push(row);
        }
        for (folder, rows) in folders {
            let Some((path, _)) = store.spot(folder)? else { continue };
            let selected = self.client()?.enter(&path)?;
            let (deleted, rows): (Vec<Unsettled>, Vec<Unsettled>) = rows.into_iter().partition(|row| row.deleted);
            if !deleted.is_empty() {
                let result = self.client()?.delete(&deleted.iter().map(|row| row.uid).collect::<Vec<_>>());
                let messages: Vec<MessageId> = deleted.iter().map(|row| row.id).collect();
                if self.accepted(result, &messages)? {
                    store.delete_rows(&messages)?;
                }
            }
            self.push_flags(&selected, &rows)?;
            self.push_moves(folder, &rows)?;
        }
        Ok(())
    }

    /// Whether the server did what was asked. When it refused, the messages go back to how it has them.
    fn accepted(&mut self, result: Result<()>, messages: &[MessageId]) -> Result<bool> {
        match result {
            Ok(()) => Ok(true),
            Err(Error::Refused(text)) => {
                self.inner.store.revert(messages)?;
                self.inner.emit(Event::Refused(self.account.id, Error::Refused(text)));
                self.changed();
                Ok(false)
            }
            Err(error) => Err(error),
        }
    }

    fn push_flags(&mut self, selected: &Selected, rows: &[Unsettled]) -> Result<()> {
        // Rows with the same changes go in one command.
        let mut changes: BTreeMap<(bool, Vec<&'static str>), Vec<&Unsettled>> = BTreeMap::new();
        for row in rows.iter().filter(|row| row.flags != row.server_flags) {
            for (add, flags) in [(true, row.flags.without(row.server_flags)), (false, row.server_flags.without(row.flags))] {
                let names: Vec<&'static str> = flags.names().into_iter().filter(|name| name.starts_with('\\') || selected.keeps(name)).collect();
                if !names.is_empty() {
                    changes.entry((add, names)).or_default().push(row);
                }
            }
        }
        let mut refused = HashSet::new();
        for ((add, names), rows) in changes {
            let result = self.client()?.store(&rows.iter().map(|row| row.uid).collect::<Vec<_>>(), add, &names);
            let messages: Vec<MessageId> = rows.iter().map(|row| row.id).collect();
            if !self.accepted(result, &messages)? {
                refused.extend(messages);
            }
        }
        for row in rows.iter().filter(|row| row.flags != row.server_flags && !refused.contains(&row.id)) {
            self.inner.store.settle_flags(row.id, row.flags)?;
        }
        Ok(())
    }

    fn push_moves(&mut self, from: FolderId, rows: &[Unsettled]) -> Result<()> {
        let mut moves: BTreeMap<FolderId, Vec<&Unsettled>> = BTreeMap::new();
        for row in rows.iter().filter(|row| row.folder != from) {
            moves.entry(row.folder).or_default().push(row);
        }
        for (target, rows) in moves {
            let Some((path, _)) = self.inner.store.spot(target)? else { continue };
            let messages: Vec<MessageId> = rows.iter().map(|row| row.id).collect();
            let mut pairs = Vec::new();
            let result = self.client()?.move_to(&rows.iter().map(|row| row.uid).collect::<Vec<_>>(), &path).map(|own| pairs = own);
            if !self.accepted(result, &messages)? {
                continue;
            }
            for row in &rows {
                let uid = pairs.iter().find(|(old, _)| *old == row.uid).map(|(_, new)| *new);
                self.inner.store.settle_move(row.id, target, uid)?;
            }
            self.add(Job::Sync(target, false));
            // On Gmail a message that goes to the trash leaves All Mail too.
            for (folder, role) in self.inner.store.synced(self.account.id)? {
                if role == Some(Role::All) {
                    self.add(Job::Sync(folder, false));
                }
            }
        }
        Ok(())
    }

    fn upload(&mut self) -> Result<()> {
        let inner = self.inner.clone();
        let store = &inner.store;
        for upload in store.uploads(self.account.id, oauth::now())? {
            let Some((path, _)) = store.spot(upload.folder)? else { continue };
            if upload.ask {
                self.client()?.select(&path)?;
                if let Some(uid) = self.client()?.search_header("Message-ID", &upload.message_id)?.pop() {
                    store.uploaded(upload.message, upload.folder, upload.flags, Some(uid))?;
                    continue;
                }
            }
            if upload.deleted {
                // It never got there.
                store.delete_rows(&[upload.message])?;
                continue;
            }
            // Had the answer to this one been lost, the next try would file a second copy.
            if !store.ask_first(upload.message)? {
                continue;
            }
            let uid = self.client()?.append(&path, &upload.flags.names(), upload.date, upload.raw)?;
            store.uploaded(upload.message, upload.folder, upload.flags, uid)?;
            self.add(Job::Sync(upload.folder, false));
        }
        if let Some(at) = store.next_upload(self.account.id)? {
            let wait = Duration::from_secs((at - oauth::now()).max(1) as u64);
            self.add_in(Job::Upload, wait);
            // A copy the server files by itself comes sooner than that.
            if let Some((sent, _)) = store.synced(self.account.id)?.into_iter().find(|(_, role)| *role == Some(Role::Sent)) {
                self.add_in(Job::Sync(sent, false), wait.min(Duration::from_secs(5)));
            }
        }
        // A draft replaced by a newer version goes from the server too.
        self.push()
    }

    fn edit(&mut self, edit: &Edit) -> Result<()> {
        let inner = self.inner.clone();
        let store = &inner.store;
        let (Edit::Rename(id, _) | Edit::Remove(id) | Edit::Empty(id) | Edit::ReadAll(id) | Edit::Unread(id)) = edit;
        let Some((path, _)) = store.spot(*id)? else { return Ok(()) };
        match edit {
            Edit::Rename(_, to) => {
                if let Some((folder, to)) = renamed(store, *id, to)? {
                    self.client()?.rename(&folder.path, &to)?;
                    store.rename_folder(self.account.id, &folder.path, &to, folder.delimiter)?;
                }
            }
            Edit::Remove(_) => {
                // What is inside goes to the trash, where it can be found again.
                let inside = self.client()?.select(&path)?.messages;
                let trash = store.synced(self.account.id)?.into_iter().find(|(_, role)| *role == Some(Role::Trash)).map(|(id, _)| id);
                if let Some((id, trash)) = trash.filter(|_| inside > 0).map(|id| Ok::<_, Error>((id, store.spot(id)?))).transpose()? {
                    let uids = self.client()?.search("ALL")?;
                    if let Some((trash, _)) = trash {
                        self.client()?.move_to(&uids, &trash)?;
                        self.add(Job::Sync(id, false));
                    }
                }
                self.client()?.remove(&path)?;
                store.remove_folder(*id)?;
            }
            Edit::Empty(_) => {
                self.client()?.select(&path)?;
                self.client()?.empty()?;
                store.delete_rows(&store.inside(*id, false)?)?;
                self.add(Job::Sync(*id, false));
            }
            Edit::ReadAll(_) => {
                if self.client()?.select(&path)?.messages > 0 {
                    let unread = self.client()?.search("UNSEEN")?;
                    self.client()?.mark_all_read()?;
                    self.unread.entry(*id).or_default().extend(unread);
                }
                self.add(Job::Sync(*id, true));
            }
            Edit::Unread(_) => {
                let unread = self.unread.remove(id).unwrap_or_default();
                if !unread.is_empty() && self.client()?.select(&path)?.messages > 0 {
                    self.client()?.store(&unread, false, &["\\Seen"])?;
                }
                self.add(Job::Sync(*id, true));
            }
        }
        self.inner.emit(Event::Accounts);
        self.changed();
        Ok(())
    }
}

/// The headers of `uids` in the open folder.
pub(super) fn headers(client: &mut Client, uids: &[u32]) -> Result<Vec<Arrived>> {
    let google = if client.can("X-GM-EXT-1") { " X-GM-THRID" } else { "" };
    let items = |structure: &str| format!("(UID FLAGS INTERNALDATE RFC822.SIZE{google}{structure} BODY.PEEK[HEADER.FIELDS ({})])", mime::FIELDS);
    let mut found: BTreeMap<u32, Arrived> = BTreeMap::new();
    for set in sets(uids) {
        let mut take = |fetched: Fetched| {
            // An answer without headers is a flag that changed meanwhile.
            if let Some(message) = arrived(&fetched).filter(|_| uids.contains(&fetched.uid)) {
                found.insert(fetched.uid, message);
            }
        };
        match client.fetch(&set, &items(" BODYSTRUCTURE"), &mut take) {
            Err(Error::Refused(_)) => {
                // One message the server cannot describe spoils the answer for all: each on its own then.
                for uid in uids {
                    let mut one = |structure| client.fetch(&uid.to_string(), &items(structure), &mut take);
                    match one(" BODYSTRUCTURE") {
                        Err(Error::Refused(_)) => match one("") {
                            Err(Error::Refused(_)) => {}
                            other => other?,
                        },
                        other => other?,
                    }
                }
                break;
            }
            other => other?,
        }
    }
    Ok(found.into_values().collect())
}

fn arrived(fetched: &Fetched) -> Option<Arrived> {
    let (_, header) = fetched.sections.first()?;
    Some(Arrived {
        uid: Some(fetched.uid),
        flags: Flags::of(fetched.flags.as_deref().unwrap_or_default()),
        headers: mime::headers(header),
        internal_date: fetched.internal_date.unwrap_or(0),
        size: fetched.size.unwrap_or(0),
        structure: fetched.structure.clone(),
        google_thread: fetched.google_thread,
    })
}
