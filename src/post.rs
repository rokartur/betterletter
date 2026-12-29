//! The mail as the windows see it: the engine, what was last read of accounts and folders, and the engine's news, which
//! every view hears from here.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use betterletter_core::engine::{Engine, Event, Status, Task as Work, TaskState};
use betterletter_core::marks;
use betterletter_core::store::Sender;
use betterletter_core::{
    Account, AccountId, Address, Category, Color, Conversation, Draft, DraftState, Error, Folder, FolderId, MessageId, Outgoing, Place, Role, Seal, Signature, Signing, Smart, SmartId,
};
use gpui_kit::{ActivityGuard, App, AppContext as _, Context, Entity, EventEmitter, Global, SharedString, Task};
use rust_i18n::t;

use crate::menus;
use crate::settings::{SelfCopy, Settings};
use crate::tr;

/// Shorter work shows no spinner.
const PATIENCE: Duration = Duration::from_secs(1);
/// Seconds: what leaves within them is on its way already.
const SOON: i64 = 120;

pub struct Post {
    pub engine: Engine,
    pub home: PathBuf,
    /// The accounts with servers that are on: where mail comes from and goes out.
    pub accounts: Vec<Account>,
    /// Every account, also those that are off and the one of the mailboxes on this computer.
    pub known: Vec<Account>,
    /// The folders of every account that is on.
    pub folders: Vec<Folder>,
    /// Where messages opened from files are: a mailbox nothing lists.
    opened: Option<Folder>,
    pub outbox: Vec<Arc<Outgoing>>,
    /// Senders with a mark of their own.
    pub senders: Vec<Sender>,
    pub smarts: Vec<Smart>,
    /// The colours of flags in use, and how many messages have them.
    pub colors: Vec<(Color, u32)>,
    /// Imports and exports of this run, the newest last.
    pub tasks: Vec<Work>,
    /// Unread mail in the places that are searches.
    counts: HashMap<Place, u32>,
    counting: bool,
    /// The mail changed while it was counted.
    recount: bool,
    statuses: HashMap<AccountId, Status>,
    busy: HashMap<AccountId, Instant>,
    /// Held while mail is on its way.
    awake: Option<ActivityGuard>,
    _news: Task<()>,
}

impl EventEmitter<Event> for Post {}

struct Handle(Entity<Post>);

impl Global for Handle {}

impl Post {
    /// Makes the one `Post` of the app and starts listening to the engine.
    pub fn install(engine: Engine, news: async_channel::Receiver<Event>, home: PathBuf, cx: &mut App) -> Entity<Post> {
        let post = cx.new(|cx| {
            let listen = cx.spawn(async move |this, cx| {
                while let Ok(first) = news.recv().await {
                    let mut events = vec![first];
                    while let Ok(more) = news.try_recv() {
                        events.push(more);
                    }
                    if this.update(cx, |post: &mut Post, cx| post.hear(events, cx)).is_err() {
                        break;
                    }
                    // A first sync sends news by the hundred; the windows follow it a few times a second.
                    cx.background_executor().timer(Duration::from_millis(60)).await;
                }
            });
            let mut post = Post {
                engine,
                home,
                accounts: Vec::new(),
                known: Vec::new(),
                folders: Vec::new(),
                opened: None,
                outbox: Vec::new(),
                senders: Vec::new(),
                smarts: Vec::new(),
                colors: Vec::new(),
                tasks: Vec::new(),
                counts: HashMap::new(),
                counting: false,
                recount: false,
                statuses: HashMap::new(),
                busy: HashMap::new(),
                awake: None,
                _news: listen,
            };
            post.reload(cx);
            post
        });
        cx.set_global(Handle(post.clone()));
        post
    }

    pub fn of(cx: &App) -> Entity<Post> {
        cx.global::<Handle>().0.clone()
    }

    /// None while the app starts, and in tests without mail.
    pub fn try_of(cx: &App) -> Option<Entity<Post>> {
        cx.try_global::<Handle>().map(|handle| handle.0.clone())
    }

    fn hear(&mut self, events: Vec<Event>, cx: &mut Context<Post>) {
        self.reload(cx);
        for event in events {
            if let Event::Task(task) = &event {
                match self.tasks.iter_mut().find(|own| own.id == task.id) {
                    Some(own) => *own = task.clone(),
                    None => self.tasks.push(task.clone()),
                }
            }
            cx.emit(event);
        }
        self.stay_awake(cx);
        let now = Instant::now();
        self.busy.retain(|account, _| self.statuses.get(account) == Some(&Status::Busy));
        for (account, _) in self.statuses.iter().filter(|(_, status)| **status == Status::Busy) {
            self.busy.entry(*account).or_insert(now);
        }
        if !self.busy.is_empty() {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(PATIENCE).await;
                let _ = this.update(cx, |_, cx| cx.notify());
            })
            .detach();
        }
        cx.notify();
    }

    pub fn reload(&mut self, cx: &mut Context<Post>) {
        let store = self.engine.store();
        fn read<T: Default>(read: betterletter_core::Result<T>) -> T {
            read.inspect_err(|error| eprintln!("betterletter: {error}")).unwrap_or_default()
        }
        self.known = read(store.accounts());
        self.accounts = self.known.iter().filter(|account| !account.off && !account.is_local()).cloned().collect();
        self.folders = read(store.folders());
        self.opened = self.folders.iter().find(|folder| folder.role == Some(Role::Opened)).cloned();
        self.folders.retain(|folder| folder.role != Some(Role::Opened) && self.known.iter().any(|account| account.id == folder.account && !account.off));
        self.outbox = read(store.outbox()).into_iter().map(Arc::new).collect();
        self.senders = read(store.senders());
        self.smarts = read(store.smarts());
        self.statuses = self.accounts.iter().map(|account| (account.id, self.engine.status(account.id))).collect();
        self.stay_awake(cx);
        self.count_again(cx);
    }

    /// macOS slows down an app that shows nothing, its timers too. What was just sent or is being fetched must not wait
    /// for the user to look at the window again.
    fn stay_awake(&mut self, cx: &App) {
        let soon = betterletter_core::oauth::now() + SOON;
        let leaving = self.outbox.iter().any(|mail| match mail.state {
            DraftState::Sending => true,
            DraftState::Queued(at) => at <= soon,
            DraftState::Editing | DraftState::Failed => false,
        });
        let working = self.statuses.values().any(|status| *status == Status::Busy) || self.tasks.iter().any(|task| task.state == TaskState::Running);
        let held = self.awake.take();
        self.awake = (leaving || working).then(|| held.unwrap_or_else(|| cx.background_executor().prevent_app_nap("mail is on its way")));
    }

    /// Counts what only a search can tell, off the UI thread. News that comes meanwhile waits for one more count.
    fn count_again(&mut self, cx: &mut Context<Post>) {
        if self.counting {
            self.recount = true;
            return;
        }
        self.counting = true;
        let mut places: Vec<Place> = self.smarts.iter().map(|smart| Place::Smart(smart.id)).collect();
        if self.senders.iter().any(|sender| sender.vip) {
            places.push(Place::Vip(None));
            places.extend(self.senders.iter().filter(|sender| sender.vip).map(|sender| Place::Vip(Some(sender.address.email.clone()))));
        }
        let engine = self.engine.clone();
        let count = cx.background_spawn(async move {
            let store = engine.store();
            let mut counts = HashMap::new();
            for place in places {
                counts.insert(place.clone(), store.count_unread(&place)?);
            }
            counts.insert(Place::Reminders, store.reminders()?);
            Ok::<_, Error>((counts, store.colors()?))
        });
        cx.spawn(async move |this, cx| {
            let counted = count.await;
            let _ = this.update(cx, |post, cx| {
                post.counting = false;
                match counted {
                    Ok((counts, colors)) => {
                        if (&post.counts, &post.colors) != (&counts, &colors) {
                            (post.counts, post.colors) = (counts, colors);
                            cx.notify();
                        }
                    }
                    Err(error) => eprintln!("betterletter: {error}"),
                }
                if std::mem::take(&mut post.recount) {
                    post.count_again(cx);
                }
            });
        })
        .detach();
    }

    /// Whether the user wants no traffic for now.
    pub fn is_offline(&self) -> bool {
        self.engine.is_offline()
    }

    pub fn account(&self, id: AccountId) -> Option<&Account> {
        self.known.iter().find(|account| account.id == id)
    }

    /// Whether an address is the user's own, in whichever account.
    pub fn is_me(&self, address: &Address) -> bool {
        self.known.iter().any(|account| account.is_me(&address.email))
    }

    /// The account of the mailboxes that are only on this computer, once there is one.
    pub fn local(&self) -> Option<&Account> {
        self.known.iter().find(|account| account.is_local())
    }

    pub fn folder(&self, id: FolderId) -> Option<&Folder> {
        self.folders.iter().chain(&self.opened).find(|folder| folder.id == id)
    }

    /// What the folders around this one are called, the outermost first.
    pub fn around(&self, folder: &Folder) -> Vec<String> {
        let mut names = folder.parents.clone();
        let over = |folder: &Folder| folder.parent.and_then(|id| self.folder(id));
        for parent in std::iter::successors(over(folder), |parent| over(parent)) {
            // The usual mailboxes have names of their own here.
            if let Some(name) = names.get_mut(parent.parents.len()) {
                *name = folder_name(parent);
            }
        }
        names
    }

    pub fn folder_of(&self, account: AccountId, role: Role) -> Option<&Folder> {
        self.folders.iter().find(|folder| folder.account == account && folder.role == Some(role))
    }

    /// The folders a place is made of; none for the places that are searches.
    pub fn folders_in(&self, place: &Place) -> Vec<&Folder> {
        let inside = |folder: &&Folder| match place {
            Place::Role(role) => folder.role == Some(*role),
            Place::Folder(id) => folder.id == *id,
            Place::Several(ids) => ids.contains(&folder.id),
            Place::Flagged(_) | Place::Vip(_) | Place::Reminders | Place::Smart(_) | Place::Search { .. } => false,
        };
        self.folders.iter().filter(inside).collect()
    }

    /// The role all folders of a place have in common.
    pub fn role_of(&self, place: &Place) -> Option<Role> {
        match place {
            Place::Role(role) => Some(*role),
            Place::Folder(id) => self.folder(*id)?.role,
            _ => {
                let folders = self.folders_in(place);
                let role = folders.first()?.role?;
                folders.iter().all(|folder| folder.role == Some(role)).then_some(role)
            }
        }
    }

    pub fn status(&self, account: AccountId) -> Status {
        self.statuses.get(&account).cloned().unwrap_or_default()
    }

    /// Whether something has been on its way for longer than a moment.
    pub fn working(&self) -> bool {
        self.busy.values().any(|since| since.elapsed() >= PATIENCE)
    }

    /// Imports and exports that still go on.
    pub fn running(&self) -> impl Iterator<Item = &Work> {
        self.tasks.iter().filter(|task| task.state == TaskState::Running)
    }

    pub fn smart(&self, id: SmartId) -> Option<&Smart> {
        self.smarts.iter().find(|smart| smart.id == id)
    }

    pub fn vips(&self) -> impl Iterator<Item = &Sender> {
        self.senders.iter().filter(|sender| sender.vip)
    }

    /// What the user made of a sender; nothing for most of them.
    pub fn sender(&self, email: &str) -> Option<&Sender> {
        self.senders.iter().find(|sender| sender.address.same(email))
    }

    /// The account new messages start from: the user's choice, else the one whose mailbox is open.
    pub fn writer(&self, place: Option<&Place>, cx: &App) -> Option<&Account> {
        let open = || match place? {
            Place::Folder(id) => self.accounts.iter().find(|account| self.folder(*id).is_some_and(|folder| folder.account == account.id)),
            _ => None,
        };
        let chosen = || cx.global::<Settings>().writes_from.and_then(|id| self.accounts.iter().find(|account| account.id == id));
        chosen().or_else(open).or_else(|| self.accounts.first())
    }

    /// Unread messages of a place; for drafts and reminders, how many there are.
    pub fn count(&self, place: &Place) -> u32 {
        let of = |folder: &Folder| if folder.role == Some(Role::Drafts) { folder.total } else { folder.unread };
        match place {
            Place::Role(_) | Place::Folder(_) | Place::Several(_) => self.folders_in(place).into_iter().map(of).sum(),
            Place::Flagged(None) => self.colors.iter().map(|(_, count)| count).sum(),
            Place::Flagged(Some(color)) => self.colors.iter().find(|(own, _)| own == color).map_or(0, |(_, count)| *count),
            Place::Vip(_) | Place::Reminders | Place::Smart(_) => self.counts.get(place).copied().unwrap_or(0),
            Place::Search { .. } => 0,
        }
    }

    /// What a place is called, in the app's language where it is one of the usual folders.
    pub fn name(&self, place: &Place, cx: &App) -> String {
        match place {
            Place::Role(role) => role_name(*role),
            Place::Folder(id) => self.folder(*id).map(folder_name).unwrap_or_default(),
            Place::Flagged(None) => t!("place.flagged").to_string(),
            Place::Flagged(Some(color)) => cx.global::<Settings>().flag_name(*color),
            Place::Vip(None) => t!("place.vips").to_string(),
            Place::Vip(Some(email)) => self.sender(email).map_or_else(|| email.clone(), |sender| sender.address.display().to_string()),
            Place::Reminders => t!("place.reminders").to_string(),
            Place::Smart(id) => self.smart(*id).map(|smart| smart.name.clone()).unwrap_or_default(),
            Place::Several(folders) => t!("place.several", count = folders.len()).to_string(),
            Place::Search { .. } => t!("place.search").to_string(),
        }
    }

    /// Whether a place can still be shown: folders, smart mailboxes and VIPs come and go.
    pub fn has(&self, place: &Place) -> bool {
        match place {
            Place::Role(_) | Place::Flagged(_) | Place::Vip(None) | Place::Reminders | Place::Search { .. } => true,
            Place::Folder(id) => self.folder(*id).is_some(),
            Place::Several(ids) => ids.iter().any(|id| self.folder(*id).is_some()),
            Place::Vip(Some(email)) => self.vips().any(|sender| sender.address.same(email)),
            Place::Smart(id) => self.smart(*id).is_some(),
        }
    }

    /// The folder a message is in.
    pub fn folder_of_message(&self, message: MessageId) -> Option<&Folder> {
        self.engine.store().message(message).ok().flatten().and_then(|message| self.folder(message.folder))
    }

    /// Whether there is nothing to show yet but the question for the first account.
    pub fn is_new(&self, cx: &App) -> bool {
        self.folders.is_empty() && self.known.iter().all(Account::is_local) && !cx.global::<Settings>().without_account
    }

    /// Whether a message was thrown away already, so that deleting it means for good.
    pub fn in_trash(&self, message: MessageId) -> bool {
        self.folder_of_message(message).and_then(|folder| folder.role) == Some(Role::Trash)
    }

    /// The outbox line of a draft on its way out.
    pub fn sending(&self, draft: i64) -> Option<&Outgoing> {
        self.outbox.iter().map(Arc::as_ref).find(|outgoing| outgoing.draft.id == draft)
    }

    /// Messages that wait longer than the undo takes, or did not go out: worth a line in the sidebar.
    pub fn stuck(&self, cx: &App) -> usize {
        let soon = betterletter_core::oauth::now() + i64::from(cx.global::<Settings>().undo_send) + 1;
        self.outbox
            .iter()
            .filter(|outgoing| match outgoing.state {
                DraftState::Queued(at) => at > soon || outgoing.error.is_some() || self.is_offline(),
                DraftState::Failed => true,
                DraftState::Editing | DraftState::Sending => false,
            })
            .count()
    }

    /// A new message from the usual account, as it starts.
    pub fn blank(&self, place: Option<&Place>, cx: &App) -> Option<Draft> {
        let account = self.writer(place, cx)?;
        let mut draft = Draft { account: account.id, from: account.identities().into_iter().next()?, plain: cx.global::<Settings>().plain, ..Draft::default() };
        self.begin(&mut draft, cx);
        Some(draft)
    }

    /// Gives a fresh draft the signature of its account and the copy to the user.
    pub fn begin(&self, draft: &mut Draft, cx: &App) {
        if let Some(account) = self.account(draft.account) {
            let sign = self.next_signature(account).map(|signature| sign_of(&signature.text)).unwrap_or_default();
            if !sign.is_empty() {
                if draft.quote.is_some() && !cx.global::<Settings>().signature_above { draft.below = sign } else { draft.text += &format!("\n\n{sign}") }
            }
            let copy = match cx.global::<Settings>().self_copy {
                SelfCopy::No => return,
                SelfCopy::Cc => &mut draft.cc,
                SelfCopy::Bcc => &mut draft.bcc,
            };
            if !copy.iter().any(|address| address.same(&account.email)) {
                copy.push(Address::new(&*account.name, &*account.email));
            }
        }
    }

    /// The signature a new message of the account starts with. One of several in order moves on to the next.
    pub fn next_signature(&self, account: &Account) -> Option<Signature> {
        let count = account.signatures.len();
        let at = match account.signing {
            _ if count == 0 => return None,
            Signing::None => return None,
            Signing::Fixed(at) => at,
            Signing::InOrder(at) => {
                let moved = Account { signing: Signing::InOrder((at + 1) % count), ..account.clone() };
                if let Err(error) = self.engine.update_account(&moved, None) {
                    eprintln!("betterletter: {error}");
                }
                at % count
            }
            Signing::Random => jiff::Timestamp::now().subsec_nanosecond() as usize / 1000 % count,
        };
        account.signatures.get(at).filter(|signature| !marks::strip(&signature.text).trim().is_empty()).cloned()
    }
}

/// A signature as it stands in a text: without the empty lines around it.
pub fn sign_of(signature: &str) -> String {
    signature.trim_matches('\n').trim_end().to_string()
}

/// The sender a line is about: the newest person in it who is not the user.
pub fn sender_of(conversation: &Conversation) -> Option<&Address> {
    if conversation.outgoing {
        return None;
    }
    conversation.people.iter().rev().find(|person| !person.me && !person.address.email.is_empty()).map(|person| &person.address)
}

/// A subject as it is shown. One that was encrypted with the words has a stand-in on the outside (RFC 9788).
pub fn subject_of(subject: &str, seal: Seal) -> SharedString {
    match subject.trim() {
        "" => tr!("list.no_subject"),
        "[...]" | "..." | "…" if seal == Seal::Encrypted => tr!("list.hidden_subject"),
        subject => subject.to_string().into(),
    }
}

/// How the text of a message begins, or that this is not for everyone to see.
pub fn start_of(snippet: &str, seal: Seal) -> SharedString {
    match snippet.trim() {
        "" if seal == Seal::Encrypted => tr!("list.encrypted"),
        start => start.to_string().into(),
    }
}

pub fn role_name(role: Role) -> String {
    let key = match role {
        Role::Inbox => "place.inbox",
        Role::Drafts => "place.drafts",
        Role::Sent => "place.sent",
        Role::Archive => "place.archive",
        Role::Junk => "place.junk",
        Role::Trash => "place.trash",
        Role::All => "place.all",
        Role::View => "place.view",
        Role::Opened => "place.opened",
    };
    t!(key).to_string()
}

pub fn folder_name(folder: &Folder) -> String {
    match folder.role {
        Some(role) if role != Role::View => role_name(role),
        _ => folder.name.clone(),
    }
}

/// What an account is called; the one of the mailboxes on this computer has no address to show.
pub fn account_name(account: &Account) -> String {
    if account.is_local() { t!(crate::here_or("place.local", "place.local_here")).to_string() } else { account.title().to_string() }
}

pub fn category_name(category: Option<Category>) -> String {
    t!(match category {
        None => "category.all",
        Some(Category::Primary) => "category.primary",
        Some(Category::Transactions) => "category.transactions",
        Some(Category::Updates) => "category.updates",
        Some(Category::Promotions) => "category.promotions",
    })
    .to_string()
}

/// Takes the app off the network, or back on it.
pub fn set_offline(offline: bool, cx: &mut App) {
    Post::of(cx).update(cx, |post, cx| {
        post.engine.set_offline(offline);
        cx.notify();
    });
    // One of them says which it is.
    menus::renew(cx);
}

/// Asks for new mail, of one account or of all. Whoever does so while they are offline wants to be online again.
pub fn check_mail(account: Option<AccountId>, cx: &mut App) {
    let engine = Post::of(cx).read(cx).engine.clone();
    match account {
        _ if engine.is_offline() => set_offline(false, cx),
        Some(account) => engine.refresh_account(account),
        None => engine.refresh(),
    }
}
