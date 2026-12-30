//! The conversation beside the list: its messages in order, the read ones folded to a line, and under them the answer
//! being written.

mod answers;
mod bar;
mod files;
mod find;
mod found;
mod invitation;
mod menu;
mod message;
mod seals;
mod sheet;

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::panic::AssertUnwindSafe;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use betterletter_core::engine::{Engine, Event};
use betterletter_core::page::{self, Page};
use betterletter_core::store::{Change, Mark, Opened};
use betterletter_core::{Address, AttachmentId, BodyState, Conversation, Draft, DraftId, DraftState, Error, File, Flags, Message, MessageId, Place, Role as Purpose, Seal, html, readable};
use gpui_kit::base::ElementExt as _;
use gpui_kit::component::scroll::Scrollbar;
use gpui_kit::component::{ActiveTheme as _, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::acts::Act;
use crate::contacts::Contacts;
use crate::detect::Found;
use crate::pictures::{self, Pictures};
use crate::post::Post;
use crate::settings::{self, Layout, Settings};
use crate::ui::composer::{Coming, Composer};
use crate::ui::find::{Find, FindEvent};
use crate::ui::mail_list::{Asking, Cause};
use crate::ui::{self, BAR, EmptyState};
use crate::{dates, tr};

pub use answers::{Answer, file_name, head_lines};
pub use files::DraggedFile;
use files::Want;
use invitation::Invited;

/// Text wider than this is hard to follow from line to line.
const COLUMN: Pixels = px(840.);
/// Pictures up to this size come from the server by themselves when their message is open.
const PREVIEW: u64 = 5_000_000;
/// How long a message is in view before it counts as seen today.
const GLANCE: Duration = Duration::from_millis(500);

pub enum ReaderEvent {
    Act(Act, Vec<Conversation>),
    /// Something about a person in the conversation.
    Mark(Mark, Address),
    /// What the window has to ask the user first: where to, when.
    Ask(Asking, Vec<Conversation>),
    /// The person as a card for the address book.
    Contact(Address),
    /// Other mail with this person.
    Search(String),
    /// Something worked that is not in plain sight.
    Said(SharedString),
    /// A file was written where the user wanted it.
    Saved(PathBuf),
    Failed(Error),
    /// The composer goes on in a window of its own.
    PopOut(Box<Draft>, Vec<Coming>),
    /// A message left the composer and can still be taken back.
    Sending(i64),
    /// What was being written in the whole pane is among the drafts now.
    Kept(DraftId),
    /// The writer is done here; the list has the keyboard again.
    Done,
}

/// A text in pieces, each with how deep in quotes it is.
type Pieces = Vec<(u8, SharedString)>;

/// A message's text, read and made safe.
struct Shown {
    own: Pieces,
    quote: Pieces,
    /// The same in the design the writer gave it, where there is one.
    own_page: Option<Arc<Page>>,
    quote_page: Option<Arc<Page>>,
    /// Pictures from the network wait for the user.
    withheld: bool,
    /// They may come: the user or the settings allow it.
    pictures: bool,
    /// It came as a page and as plain text.
    both: bool,
    /// What is shown is the plain text.
    plain: bool,
}

#[derive(Default)]
enum Text {
    #[default]
    No,
    Reading,
    /// On its way from the server.
    Coming,
    /// Encrypted, and being opened: the system may be asking for the key.
    Opening,
    Here(Shown),
    Failed,
    /// It stays encrypted, and why.
    Closed(Error),
}

/// A message made ready to be shown.
#[derive(Default)]
struct Ready {
    text: Text,
    files: Vec<File>,
    /// Those to be sent for. That is done once the reader has the list: a file may come sooner than this.
    wants: Vec<AttachmentId>,
    invitation: Option<Invited>,
    opened: Option<Opened>,
}

struct Entry {
    message: Message,
    /// Which of the drafts written here it is a version of; 0 for everything else.
    draft: DraftId,
    open: bool,
    /// Every address is listed.
    details: bool,
    /// Every header field is shown.
    all_headers: bool,
    headers: Option<SharedString>,
    text: Text,
    /// How often it was read. Only what the latest reading found counts.
    reads: usize,
    files: Vec<File>,
    /// What was found under its seal, once somebody looked.
    opened: Option<Opened>,
    /// The event it is about.
    invitation: Option<Invited>,
    /// Dates, places and the like that its text names, and whether it was looked through for them.
    found: Vec<Found>,
    looked: bool,
    quoted: bool,
    /// The user asked for this message's pictures.
    pictures: bool,
    /// The plain text is shown in place of the page.
    plain: bool,
    /// Pictures among the files stand as icons.
    icons: bool,
    /// It was marked read once; if the user takes that back, it stays so.
    seen: bool,
    /// When it came into the conversation that was open: it unfolds then.
    came: Option<Instant>,
    /// When its text came from the server.
    arrived: Option<Instant>,
}

/// A message that left the conversation, while it folds away.
struct Gone {
    entry: Entry,
    /// The message it stood before.
    before: Option<MessageId>,
    since: Instant,
}

/// A scroll from one place to another.
struct Glide {
    from: Pixels,
    to: Pixels,
    since: Instant,
    takes: Duration,
}

impl Entry {
    fn new(message: Message, draft: DraftId, open: bool) -> Entry {
        let seen = message.flags.has(Flags::SEEN);
        Entry {
            message,
            draft,
            open,
            details: false,
            all_headers: false,
            headers: None,
            text: Text::No,
            reads: 0,
            files: Vec::new(),
            opened: None,
            invitation: None,
            found: Vec::new(),
            looked: false,
            quoted: false,
            pictures: false,
            plain: false,
            icons: false,
            seen,
            came: None,
            arrived: None,
        }
    }

    fn is_draft(&self) -> bool {
        self.message.flags.has(Flags::DRAFT)
    }

    /// The same message under another number: it moved to another folder, or it is a draft that was saved again.
    fn is_same(&self, message: &Message, draft: DraftId) -> bool {
        self.message.message_id == message.message_id || draft != 0 && self.draft == draft
    }
}

pub struct Reader {
    post: Entity<Post>,
    /// It has a window to itself, with no list beside it.
    apart: bool,
    place: Place,
    chosen: Vec<Conversation>,
    /// The list beside it has nothing to choose from.
    alone: bool,
    /// The messages of the conversation, the oldest first however they are shown.
    entries: Vec<Entry>,
    gone: Vec<Gone>,
    /// When what stands here came: it fades in then.
    entered: Option<Instant>,
    /// The messages of the thread are being read for the first time.
    loading: bool,
    /// The middle of a long thread is hidden.
    folded: bool,
    /// The message to keep at the top until the user scrolls: the first one to read.
    hold: Option<MessageId>,
    /// The message the user stepped to, which commands are for.
    current: Option<MessageId>,
    scroll: ScrollHandle,
    focus: FocusHandle,
    /// The user wanted no traffic the last time an account said how it does.
    offline: bool,
    /// What waits for a file to come from the server.
    wants: Vec<(AttachmentId, Want)>,
    /// A file for the answer that is about to open, to be marked up there.
    to_mark: Option<PathBuf>,
    /// What waits for the whole message as it came.
    wholes: Vec<(MessageId, answers::Whole)>,
    /// An answer that waits for the text of the message it quotes.
    answering: Option<(MessageId, Answer)>,
    /// A draft of another computer that opens once its text is here.
    editing: Option<MessageId>,
    /// The words that were chosen when a menu opened, for the answer it leads to.
    words: SharedString,
    /// A message to answer as soon as its conversation is here: a notification asked for it.
    awaited: Option<MessageId>,
    composer: Option<(Entity<Composer>, Subscription)>,
    /// The composer has the pane to itself: a new message, not an answer.
    writing: bool,
    /// The composer that was put away last, while it slides out.
    leaving: Option<Entity<Composer>>,
    /// The bar that finds words, and where they are.
    finder: Entity<Find>,
    hits: find::Hits,
    sheets: sheet::Sheets,
    /// The conversation on its way to another place.
    glide: Option<Glide>,
    /// How high the pane is; an answer takes a share of it.
    tall: Rc<Cell<Pixels>>,
    /// How wide it is, and its bar.
    room: Pixels,
    /// Where the link under the pointer leads, and the last one led.
    over: Option<SharedString>,
    was_over: SharedString,
    reading: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<ReaderEvent> for Reader {}

impl Focusable for Reader {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Reader {
    pub fn new(apart: bool, window: &mut Window, cx: &mut Context<Reader>) -> Reader {
        let post = Post::of(cx);
        let mut looks = Looks::of(cx);
        let finder = cx.new(|cx| Find::new(false, window, cx));
        let subscriptions = vec![
            cx.subscribe_in(&finder, window, |this, _, event: &FindEvent, window, cx| this.found(event, window, cx)),
            cx.subscribe_in(&post, window, |this, _, event: &Event, window, cx| this.hear(event, window, cx)),
            cx.observe(&Pictures::of(cx), |_, _, cx| cx.notify()),
            cx.observe(&Contacts::of(cx), |_, _, cx| cx.notify()),
            cx.observe_window_activation(window, |this, window, cx| this.mark_soon(window, cx)),
            // Some settings change which messages there are or what their text is, not only how they are drawn.
            cx.observe_global_in::<Settings>(window, move |this, window, cx| {
                let now = Looks::of(cx);
                let old = std::mem::replace(&mut looks, now.clone());
                if old.pictures != now.pictures {
                    for id in this.entries.iter().filter(|entry| entry.open).map(|entry| entry.message.id).collect::<Vec<_>>() {
                        this.read(id, cx);
                    }
                }
                if old.related != now.related {
                    this.reload(window, cx);
                }
                this.want_chosen_headers(cx);
                // The conversation came into view.
                if old.hidden && !now.hidden {
                    this.mark_soon(window, cx);
                }
            }),
        ];
        Reader {
            post,
            apart,
            room: px(640.),
            place: Place::Role(Purpose::Inbox),
            chosen: Vec::new(),
            entries: Vec::new(),
            gone: Vec::new(),
            entered: None,
            loading: false,
            folded: true,
            hold: None,
            current: None,
            scroll: ScrollHandle::new(),
            focus: cx.focus_handle(),
            wants: Vec::new(),
            to_mark: None,
            wholes: Vec::new(),
            answering: None,
            editing: None,
            words: SharedString::default(),
            offline: false,
            awaited: None,
            composer: None,
            writing: false,
            leaving: None,
            finder,
            hits: find::Hits::default(),
            sheets: sheet::Sheets::default(),
            glide: None,
            tall: Rc::new(Cell::new(px(0.))),
            over: None,
            alone: false,
            was_over: SharedString::default(),
            reading: Task::ready(()),
            _subscriptions: subscriptions,
        }
    }

    /// The conversation shown, when it is one alone.
    fn shown(&self) -> Option<&Conversation> {
        match self.chosen.as_slice() {
            [one] => Some(one),
            _ => None,
        }
    }

    fn key(&self) -> Option<i64> {
        self.shown().map(Conversation::key)
    }

    /// Whether what is being written here keeps the pane although the list has `chosen` something else. It closes only
    /// for something the user wants to read, or together with the conversation it answers when they send that away: not
    /// for a change that came from elsewhere, nor for a look into another mailbox.
    pub fn is_held(&self, chosen: &[Conversation], cause: Cause) -> bool {
        let same = matches!(chosen, [one] if Some(one.key()) == self.key());
        self.composer.is_some()
            && !same
            && match cause {
                Cause::Asked => chosen.is_empty(),
                Cause::SentAway => self.writing,
                Cause::News => true,
            }
    }

    /// Shows what the list has chosen. The conversation already shown only follows its news.
    pub fn show(&mut self, chosen: Vec<Conversation>, place: Place, window: &mut Window, cx: &mut Context<Reader>) {
        let before = self.key();
        // The same conversation with news in it: the reader hears of those by itself.
        if before.is_some() && self.place == place && matches!(chosen.as_slice(), [one] if Some(one.key()) == before) {
            // Without the related messages the line says which ones there are.
            let others = self.chosen[0].messages != chosen[0].messages;
            self.chosen = chosen;
            if others && !cx.global::<Settings>().related {
                self.reload(window, cx);
            }
            return cx.notify();
        }
        self.chosen = chosen;
        self.place = place;
        if self.key().is_none() || self.key() != before {
            self.entries.clear();
            self.gone.clear();
            self.folded = true;
            self.hold = None;
            self.current = None;
            self.answering = None;
            self.editing = None;
            self.wants.clear();
            self.to_mark = None;
            self.wholes.clear();
            self.over = None;
            self.glide = None;
            self.hits = find::Hits::default();
            self.loading = self.key().is_some();
            self.entered = Some(cx.background_executor().now());
            self.scroll.set_offset(point(px(0.), px(0.)));
            // The composer saves what is in it as it goes.
            self.put_aside(cx);
        }
        self.reload(window, cx);
        cx.notify();
    }

    pub fn chosen(&self) -> &[Conversation] {
        &self.chosen
    }

    pub fn set_alone(&mut self, alone: bool, cx: &mut Context<Reader>) {
        if std::mem::replace(&mut self.alone, alone) != alone {
            cx.notify();
        }
    }

    /// Whether a new message has the pane to itself, so that commands for the mail behind it make no sense.
    pub fn is_writing(&self) -> bool {
        self.writing
    }

    /// Whether anything of this can be seen: with the list alone in the window, the conversation is read only for the
    /// commands about it.
    fn is_hidden(&self, cx: &App) -> bool {
        !self.apart && cx.global::<Settings>().layout == Layout::Hidden
    }

    /// Closes the composer and says where to find what was written, unless its line is right here in the conversation.
    fn put_aside(&mut self, cx: &mut Context<Reader>) {
        if let Some(id) = self.put_away(cx) {
            cx.emit(ReaderEvent::Kept(id));
        }
    }

    /// Closes the composer, which keeps what is written as a draft unless it was sent or thrown away. Gives the draft
    /// of a message that had the pane to itself.
    fn put_away(&mut self, cx: &mut Context<Reader>) -> Option<DraftId> {
        cx.notify();
        let (composer, _) = self.composer.take()?;
        composer.update(cx, |composer, cx| composer.finish(cx));
        let id = composer.read(cx).draft_id();
        let kept = matches!(self.post.read(cx).engine.store().draft(id), Ok(Some(own)) if own.state == DraftState::Editing);
        if std::mem::take(&mut self.writing) {
            self.entered = Some(cx.background_executor().now());
            return kept.then_some(id);
        }
        // What was sent or thrown away leaves no line behind; a draft that is kept gets its own back.
        self.entries.retain(|entry| kept || entry.draft == 0 || entry.draft != id);
        self.leaving = Some(composer);
        None
    }

    fn entry(&mut self, id: MessageId) -> Option<&mut Entry> {
        self.entries.iter_mut().find(|entry| entry.message.id == id)
    }

    /// Whether this is what is being written under the conversation: it has no line of its own meanwhile.
    fn is_written(&self, entry: &Entry, cx: &App) -> bool {
        entry.draft != 0 && !self.writing && self.composer().is_some_and(|composer| composer.read(cx).draft_id() == entry.draft)
    }

    /// The message that commands are for: the one the user stepped to, else the newest that is no draft.
    fn aim(&self) -> Option<&Entry> {
        let current = self.current.and_then(|id| self.entries.iter().find(|entry| entry.message.id == id));
        current.or_else(|| self.entries.iter().rev().find(|entry| !entry.is_draft()))
    }

    // Reading.

    fn hear(&mut self, event: &Event, window: &mut Window, cx: &mut Context<Reader>) {
        match event {
            Event::Mail(account) if self.chosen.first().is_some_and(|conversation| conversation.account == *account) => self.reload(window, cx),
            Event::Accounts | Event::Marks => cx.notify(),
            Event::Outbox => self.hear_answers(cx),
            Event::Body(id) => {
                // One that was folded away while it was on its way is waited for all the same.
                let known = self.entry(*id).map(|entry| (entry.open || !matches!(entry.text, Text::No), entry.message.seal));
                if known.is_some_and(|(wanted, _)| wanted) {
                    self.read(*id, cx);
                }
                // An opened message has a subject and files the outside did not tell of.
                if known.is_some_and(|(_, seal)| seal == Seal::Encrypted) {
                    self.reload(window, cx);
                }
                if let Some((_, how)) = self.answering.take_if(|(message, _)| message == id) {
                    self.answer_to(*id, how, window, cx);
                }
                if self.editing.take_if(|message| message == id).is_some() {
                    self.open_draft(*id, false, window, cx);
                }
            }
            Event::File(id, path) => self.file_came(*id, path, window, cx),
            Event::Source(id, path) => self.source_came(*id, path, window, cx),
            Event::Headers(id) => self.headers_came(*id, cx),
            Event::Status(_) => {
                let offline = self.post.read(cx).is_offline();
                if std::mem::replace(&mut self.offline, offline) == offline {
                    return;
                }
                // What could not come meanwhile is asked for once more.
                let open: Vec<MessageId> = self.entries.iter().filter(|entry| entry.open && !offline).map(|entry| entry.message.id).collect();
                open.into_iter().for_each(|id| self.read(id, cx));
                cx.notify();
            }
            _ => {}
        }
    }

    /// Reads which messages the conversation has now. What was open stays open.
    fn reload(&mut self, window: &mut Window, cx: &mut Context<Reader>) {
        let Some(shown) = self.shown().cloned() else { return };
        let key = shown.key();
        let related = cx.global::<Settings>().related;
        let (engine, place) = (self.post.read(cx).engine.clone(), self.place.clone());
        let read = cx.background_spawn(async move {
            let store = engine.store();
            let messages = store.shown(&shown, &place, related)?;
            let mut drafts = HashMap::new();
            for message in messages.iter().filter(|message| message.flags.has(Flags::DRAFT)) {
                drafts.extend(store.draft_of(message.id)?.map(|own| (message.id, own.draft.id)));
            }
            Ok::<_, Error>((messages, drafts))
        });
        self.reading = cx.spawn_in(window, async move |this, cx| {
            let read = read.await;
            let _ = this.update_in(cx, |this, window, cx| match read {
                Ok((messages, drafts)) if this.key() == Some(key) => this.settle(messages, &drafts, window, cx),
                Ok(_) => {}
                Err(error) => eprintln!("betterletter: {error}"),
            });
        });
    }

    fn settle(&mut self, messages: Vec<Message>, drafts: &HashMap<MessageId, DraftId>, window: &mut Window, cx: &mut Context<Reader>) {
        let first_time = std::mem::take(&mut self.loading);
        let since = cx.background_executor().now();
        if first_time {
            self.entered = Some(since);
        }
        let stood: Vec<MessageId> = self.entries.iter().map(|entry| entry.message.id).collect();
        let mut old: HashMap<MessageId, Entry> = std::mem::take(&mut self.entries).into_iter().map(|entry| (entry.message.id, entry)).collect();
        let last = messages.iter().rposition(|message| !message.flags.has(Flags::DRAFT)).unwrap_or(messages.len().saturating_sub(1));
        let known: HashSet<String> = old.values().map(|entry| entry.message.message_id.clone()).collect();
        let begun: HashSet<DraftId> = old.values().map(|entry| entry.draft).filter(|draft| *draft != 0).collect();
        let here: HashSet<MessageId> = messages.iter().map(|message| message.id).collect();
        let mut anew: Vec<MessageId> = Vec::new();
        for (at, message) in messages.into_iter().enumerate() {
            let unread = !message.flags.has(Flags::SEEN);
            let draft = drafts.get(&message.id).copied().unwrap_or_default();
            // Without its files, or in another account, a message has another number; it stays as it stood.
            let renumbered = |entry: &Entry| !here.contains(&entry.message.id) && !entry.is_draft() && !message.message_id.is_empty() && entry.message.message_id == message.message_id;
            let stood = old.remove(&message.id).or_else(|| match old.values().find(|entry| renumbered(entry)).map(|entry| entry.message.id) {
                Some(id) => old.remove(&id),
                None => self.gone.iter().position(|gone| renumbered(&gone.entry)).map(|at| self.gone.remove(at).entry),
            });
            let entry = match stood {
                Some(entry) if entry.message.id == message.id => Entry { message, draft, ..entry },
                Some(entry) => {
                    for own in [&mut self.current, &mut self.hold] {
                        *own = own.map(|own| if own == entry.message.id { message.id } else { own });
                    }
                    anew.push(message.id);
                    let text = if entry.open { entry.text } else { Text::No };
                    Entry { message, draft, text, headers: None, looked: false, ..entry }
                }
                None => {
                    let new = first_time || !known.contains(&message.message_id) && !begun.contains(&draft);
                    let open = !message.flags.has(Flags::DRAFT) && (unread && new || first_time && at == last);
                    Entry { came: (new && !first_time).then_some(since), ..Entry::new(message, draft, open) }
                }
            };
            self.entries.push(entry);
        }
        // What is not in the conversation any more folds away from where it stood.
        self.gone.retain(|gone| since.saturating_duration_since(gone.since) < Duration::from_secs(1));
        for (at, id) in stood.iter().enumerate().filter(|_| !first_time) {
            let left = |entry: &Entry| !self.is_written(entry, cx) && !self.entries.iter().any(|other| other.is_same(&entry.message, entry.draft));
            let Some(entry) = old.remove(id).filter(left) else { continue };
            let before = stood[at + 1..].iter().copied().find(|id| self.entries.iter().any(|entry| entry.message.id == *id));
            self.gone.push(Gone { entry, before, since });
        }
        if first_time && !cx.global::<Settings>().newest_first {
            self.hold = self.entries.iter().find(|entry| entry.open).map(|entry| entry.message.id);
        }
        for id in self.entries.iter().filter(|entry| entry.open && (matches!(entry.text, Text::No) || anew.contains(&entry.message.id))).map(|entry| entry.message.id).collect::<Vec<_>>() {
            self.read(id, cx);
        }
        if self.finder.read(cx).is_open() {
            for id in self.entries.iter().filter(|entry| !entry.is_draft() && matches!(entry.text, Text::No)).map(|entry| entry.message.id).collect::<Vec<_>>() {
                self.read(id, cx);
            }
            self.look(cx);
        }
        self.want_chosen_headers(cx);
        self.mark_soon(window, cx);
        if let Some(id) = self.awaited
            && self.entry(id).is_some()
        {
            self.awaited = None;
            self.answer_to(id, Answer::Reply, window, cx);
        }
        cx.notify();
    }

    /// Reads the text of a message off the UI thread, or sends for it.
    fn read(&mut self, id: MessageId, cx: &mut Context<Reader>) {
        let asked = cx.global::<Settings>().pictures;
        let engine = self.post.read(cx).engine.clone();
        let Some(entry) = self.entry(id) else { return };
        // One that is on its way already says so until it is here.
        if !matches!(entry.text, Text::Here(_) | Text::Coming | Text::Opening) {
            entry.text = Text::Reading;
        }
        entry.reads += 1;
        let (reads, own, plain) = (entry.reads, entry.pictures, entry.plain);
        // A page made to break its reader breaks this one message and not the app.
        let read = cx.background_spawn(async move {
            std::panic::catch_unwind(AssertUnwindSafe(|| prepare(&engine, id, asked, own, plain))).unwrap_or_else(|_| Ok(Ready { text: Text::Failed, ..Ready::default() }))
        });
        cx.spawn(async move |this, cx| {
            let read = read.await;
            let _ = this.update(cx, |this, cx| {
                let engine = this.post.read(cx).engine.clone();
                let Some(entry) = this.entry(id).filter(|entry| entry.reads == reads) else { return };
                match read {
                    Ok(ready) => {
                        let addresses: Vec<SharedString> = match &ready.text {
                            Text::Here(shown) => shown.own.iter().flat_map(|(_, html)| pictures::addresses(html)).filter(|address| pictures::is_from_network(address)).collect(),
                            _ => Vec::new(),
                        };
                        if matches!((&entry.text, &ready.text), (Text::Coming | Text::Opening, Text::Here(_))) {
                            entry.arrived = Some(cx.background_executor().now());
                        }
                        (entry.text, entry.files, entry.invitation, entry.opened) = (ready.text, ready.files, ready.invitation, ready.opened);
                        for file in ready.wants {
                            if let Err(error) = engine.fetch_file(file) {
                                eprintln!("betterletter: {error}");
                            }
                        }
                        this.find_things(id, cx);
                        if this.finder.read(cx).is_open() {
                            this.look(cx);
                        }
                        Pictures::of(cx).update(cx, |pictures, cx| {
                            pictures.try_again(&addresses);
                            for address in &addresses {
                                pictures.want(address, cx);
                            }
                        });
                    }
                    Err(error) => {
                        entry.text = Text::Failed;
                        eprintln!("betterletter: {error}");
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Marks the open messages read once they have been in view for as long as the settings say, and notes that they
    /// were looked at today.
    fn mark_soon(&mut self, window: &mut Window, cx: &mut Context<Reader>) {
        let Some(key) = self.key().filter(|_| window.is_window_active()) else { return };
        if self.is_hidden(cx) || !self.entries.iter().any(|entry| entry.open && !entry.is_draft()) {
            return;
        }
        let delay = cx.global::<Settings>().reading.delay();
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(delay.unwrap_or(GLANCE).max(GLANCE)).await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.key() != Some(key) || !window.is_window_active() || this.is_hidden(cx) {
                    return;
                }
                let engine = this.post.read(cx).engine.clone();
                let open: Vec<MessageId> = this.entries.iter().filter(|entry| entry.open && !entry.is_draft()).map(|entry| entry.message.id).collect();
                cx.background_spawn(async move {
                    if let Err(error) = engine.store().viewed(&open, betterletter_core::oauth::now()) {
                        eprintln!("betterletter: {error}");
                    }
                })
                .detach();
                if delay.is_none() {
                    return;
                }
                let mut read = Vec::new();
                for entry in this.entries.iter_mut().filter(|entry| entry.open && !entry.seen) {
                    entry.seen = true;
                    if !entry.message.flags.has(Flags::SEEN) {
                        read.push(entry.message.id);
                    }
                }
                if !read.is_empty()
                    && let Err(error) = this.post.read(cx).engine.change(&read, Change::Add(Flags::SEEN))
                {
                    eprintln!("betterletter: {error}");
                }
            });
        })
        .detach();
    }

    // What the user does to the conversation.

    /// The conversation as the app's commands act on it.
    fn act(&mut self, act: Act, cx: &mut Context<Reader>) {
        if !self.chosen.is_empty() {
            cx.emit(ReaderEvent::Act(act, self.chosen.clone()));
        }
    }

    /// One message as a line of the list, for an act on it alone.
    fn alone(&self, id: MessageId) -> Vec<Conversation> {
        let Some(entry) = self.entries.iter().find(|entry| entry.message.id == id) else { return Vec::new() };
        let message = &entry.message;
        vec![Conversation { thread: message.thread, single: Some(id), account: message.account, subject: message.subject.clone(), messages: vec![id], ..Conversation::default() }]
    }

    fn toggle(&mut self, id: MessageId, window: &mut Window, cx: &mut Context<Reader>) {
        self.hold = None;
        let Some(entry) = self.entry(id) else { return };
        entry.open = !entry.open;
        if entry.open && matches!(entry.text, Text::No | Text::Failed | Text::Closed(_)) {
            self.read(id, cx);
        }
        self.want_chosen_headers(cx);
        self.mark_soon(window, cx);
        cx.notify();
    }

    pub fn expand_all(&mut self, window: &mut Window, cx: &mut Context<Reader>) {
        self.folded = false;
        for id in self.entries.iter().filter(|entry| !entry.open && !entry.is_draft()).map(|entry| entry.message.id).collect::<Vec<_>>() {
            self.toggle(id, window, cx);
        }
        cx.notify();
    }

    /// Folds every message but the one the user is at.
    pub fn collapse_all(&mut self, cx: &mut Context<Reader>) {
        let aim = self.aim().map(|entry| entry.message.id);
        for entry in &mut self.entries {
            entry.open = Some(entry.message.id) == aim;
        }
        self.hold = None;
        cx.notify();
    }

    /// Goes to the next message of the conversation as it is shown, or the one before, and opens it.
    pub fn step(&mut self, by: isize, window: &mut Window, cx: &mut Context<Reader>) {
        let mut order: Vec<MessageId> = self.entries.iter().map(|entry| entry.message.id).collect();
        if cx.global::<Settings>().newest_first {
            order.reverse();
        }
        let at = self.aim().and_then(|entry| order.iter().position(|id| *id == entry.message.id));
        let Some(next) = at.and_then(|at| at.checked_add_signed(by)).and_then(|at| order.get(at)).copied() else { return };
        self.folded = false;
        self.current = Some(next);
        if self.entry(next).is_some_and(|entry| !entry.open && !entry.is_draft()) {
            self.toggle(next, window, cx);
        }
        self.hold = Some(next);
        cx.notify();
    }

    pub fn show_pictures(&mut self, cx: &mut Context<Reader>) {
        let withheld: Vec<MessageId> = self.entries.iter().filter(|entry| matches!(&entry.text, Text::Here(shown) if shown.withheld)).map(|entry| entry.message.id).collect();
        for id in withheld {
            if let Some(entry) = self.entry(id) {
                entry.pictures = true;
            }
            self.read(id, cx);
        }
    }

    /// Shows every header field of the message at hand, or hides them again.
    pub fn show_headers(&mut self, cx: &mut Context<Reader>) {
        if let Some(id) = self.aim().map(|entry| entry.message.id) {
            self.toggle_headers(id, cx);
        }
    }

    fn toggle_headers(&mut self, id: MessageId, cx: &mut Context<Reader>) {
        let Some(entry) = self.entry(id) else { return };
        entry.all_headers = !entry.all_headers;
        entry.details = entry.all_headers;
        if entry.all_headers {
            self.want_headers(id, cx);
        }
        cx.notify();
    }

    fn toggle_details(&mut self, id: MessageId, cx: &mut Context<Reader>) {
        self.hold = None;
        let Some(entry) = self.entry(id) else { return };
        entry.details = !entry.details;
        entry.all_headers &= entry.details;
        cx.notify();
    }

    /// The header fields the user chose stand under the head of every open message.
    fn want_chosen_headers(&mut self, cx: &mut Context<Reader>) {
        if cx.global::<Settings>().headers.is_empty() {
            return;
        }
        for id in self.entries.iter().filter(|entry| entry.open && !entry.is_draft()).map(|entry| entry.message.id).collect::<Vec<_>>() {
            self.want_headers(id, cx);
        }
    }

    fn want_headers(&mut self, id: MessageId, cx: &mut Context<Reader>) {
        if self.entry(id).is_some_and(|entry| entry.headers.is_some()) {
            return;
        }
        self.headers_came(id, cx);
        if self.entry(id).is_some_and(|entry| entry.headers.is_none())
            && let Err(error) = self.post.read(cx).engine.fetch_headers(id)
        {
            cx.emit(ReaderEvent::Failed(error));
        }
    }

    fn headers_came(&mut self, id: MessageId, cx: &mut Context<Reader>) {
        match self.post.read(cx).engine.store().headers(id) {
            Ok(headers) => {
                if let Some(entry) = self.entry(id) {
                    entry.headers = headers.map(|headers| headers.trim_end().to_string().into());
                }
            }
            Err(error) => eprintln!("betterletter: {error}"),
        }
        cx.notify();
    }

    fn toggle_plain(&mut self, id: MessageId, cx: &mut Context<Reader>) {
        if let Some(entry) = self.entry(id) {
            entry.plain = !entry.plain;
        }
        self.read(id, cx);
    }

    // Moving through the text.

    /// Scrolls so far down, or up, from where it is going already.
    fn scroll_by(&mut self, by: f32, cx: &mut Context<Reader>) {
        let from = self.glide.as_ref().map_or(self.scroll.offset().y, |glide| glide.to);
        let to = (from - px(by)).clamp(-self.scroll.max_offset().y, px(0.));
        let times = cx.theme().motion_tokens();
        self.glide_to(to, if by.abs() > 100. { times.duration_normal } else { times.duration_fast }, cx);
    }

    fn glide_to(&mut self, to: Pixels, takes: Duration, cx: &mut Context<Reader>) {
        self.hold = None;
        self.glide = Some(Glide { from: self.scroll.offset().y, to, since: cx.background_executor().now(), takes });
        cx.notify();
    }

    /// Takes the conversation as far as it is by now.
    fn go_on(&mut self, window: &mut Window, cx: &mut Context<Reader>) {
        let Some(glide) = &self.glide else { return };
        let gone = cx.background_executor().now().saturating_duration_since(glide.since).as_secs_f32() / glide.takes.as_secs_f32();
        let part = if cx.reduce_motion() { 1. } else { gone.min(1.) };
        // Fast at once and slow at the end, so that a key held down moves it without a stop.
        let y = glide.from + (glide.to - glide.from) * (1. - (1. - part).powi(3));
        self.scroll.set_offset(point(self.scroll.offset().x, y.clamp(-self.scroll.max_offset().y, px(0.))));
        if part < 1. {
            window.request_animation_frame();
        } else {
            self.glide = None;
        }
    }

    /// Scrolls a page on, or back; false when there is nothing to scroll.
    pub fn page(&mut self, back: bool, cx: &mut Context<Reader>) -> bool {
        if self.chosen.len() != 1 || self.writing {
            return false;
        }
        let page = f32::from(self.scroll.bounds().size.height) * 0.88;
        self.scroll_by(if back { -page } else { page }, cx);
        true
    }

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Reader>) {
        let modifiers = event.keystroke.modifiers;
        if modifiers.platform || modifiers.control || modifiers.alt || self.writing || ui::types(window) {
            return;
        }
        let page = f32::from(self.scroll.bounds().size.height) * 0.88;
        match event.keystroke.key.as_str() {
            "escape" if self.finder.read(cx).is_open() => self.finder.update(cx, |finder, cx| finder.close(window, cx)),
            "space" => self.scroll_by(if modifiers.shift { -page } else { page }, cx),
            "pagedown" => self.scroll_by(page, cx),
            "pageup" => self.scroll_by(-page, cx),
            "down" => self.scroll_by(60., cx),
            "up" => self.scroll_by(-60., cx),
            "home" => self.scroll_by(-1e9, cx),
            "end" => self.scroll_by(1e9, cx),
            _ => return,
        }
        cx.stop_propagation();
    }
}

/// The settings that change what the reader reads.
#[derive(Clone, PartialEq)]
struct Looks {
    pictures: settings::Pictures,
    related: bool,
    hidden: bool,
}

impl Looks {
    fn of(cx: &App) -> Looks {
        let settings = cx.global::<Settings>();
        Looks { pictures: settings.pictures, related: settings.related, hidden: settings.layout == Layout::Hidden }
    }
}

/// The text of a message made ready to draw, its files, its seal and its event. Sends for a text that is not here yet.
fn prepare(engine: &Engine, id: MessageId, asked: settings::Pictures, own: bool, plain: bool) -> Result<Ready, Error> {
    let store = engine.store();
    let files = store.files(id)?;
    let Some(message) = store.message(id)? else { return Ok(Ready { text: Text::Failed, files, ..Ready::default() }) };
    let opened = store.opened(id);
    let (body, wait) = match message.body {
        BodyState::Here => (store.body(id)?, Text::Coming),
        BodyState::Missing => {
            engine.fetch_body(id)?;
            (None, Text::Coming)
        }
        BodyState::Failed => (None, Text::Failed),
        BodyState::Sealed => match seals::stays_closed(opened.as_ref()) {
            Some(why) => (None, Text::Closed(why)),
            None => {
                engine.unseal(id);
                (None, Text::Opening)
            }
        },
    };
    let Some(body) = body else { return Ok(Ready { text: wait, files, opened, ..Ready::default() }) };
    // The words can be read at once, whoever signed them.
    if message.seal != Seal::None && opened.is_none() {
        engine.unseal(id);
    }
    let mut wants = Vec::new();
    let invitation = Invited::read(store, &message, &files, &mut wants)?;
    let from = &message.from.email;
    let sender = store.sender(from)?;
    // Somebody on the way may have put a picture around the words of an encrypted message, to be told what they are.
    let known = || Ok::<_, Error>(asked == settings::Pictures::Always || sender.trusted || asked == settings::Pictures::Known && (sender.known || store.knows(from)?));
    let pictures = own || message.seal != Seal::Encrypted && known()?;
    let page = body.html.as_ref().filter(|_| !plain).map(|html| {
        let clean = html::clean(html);
        let page = readable::readable(&clean.html, pictures);
        let pages = page::pages(html, &clean, !page.quote.is_empty(), pictures);
        (page, pages, clean)
    });
    let page = page.filter(|(page, ..)| !page.html.is_empty());
    let pieces = |html: &str| readable::levels(html).into_iter().map(|(depth, html)| (depth, SharedString::from(html))).collect::<Pieces>();
    let shown = match page {
        Some((page, pages, clean)) => {
            // The pictures inside the text are fetched with it.
            let within = |file: &&File| file.cid.as_ref().is_some_and(|cid| clean.html.contains(cid.as_str()));
            wants.extend(files.iter().filter(|file| file.path.is_none()).filter(within).map(|file| file.id));
            let remote = page.remote || [&pages.own, &pages.quote].into_iter().flatten().any(|page| page.remote);
            let (own, quote) = (pieces(&page.html), pieces(&page.quote));
            Shown { own, quote, own_page: pages.own.map(Arc::new), quote_page: pages.quote.map(Arc::new), withheld: remote && !pictures, pictures, both: true, plain: false }
        }
        None => {
            let (own, quote) = html::split_quote(body.text.trim_end());
            let (own, quote) = (pieces(&html::from_text(own)), pieces(&html::from_text(quote.trim_end())));
            Shown { own, quote, own_page: None, quote_page: None, withheld: false, pictures, both: body.html.is_some(), plain: true }
        }
    };
    // So are small ones beside it, to be looked at without a click.
    wants.extend(files.iter().filter(|file| file.path.is_none() && !file.inline && file.mime.starts_with("image/") && file.size <= PREVIEW).map(|file| file.id));
    Ok(Ready { text: Text::Here(shown), files, wants, invitation, opened })
}

impl Render for Reader {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Reader>) -> impl IntoElement {
        let times = cx.theme().motion_tokens();
        let (fast, normal) = (times.duration_fast, times.duration_normal);
        let solid = self.entered.map_or(1., |entered| ui::motion::come(entered, fast, window, cx));
        self.entered.take_if(|_| solid >= 1.);
        self.gone.retain(|gone| ui::motion::come(gone.since, normal, window, cx) < 1.);
        self.go_on(window, cx);
        self.repaint(cx);
        self.hits.clear_drawn();
        self.place_sheets(window, cx);
        // Without a conversation to look in the bar has nothing to say.
        let finder = (self.key().is_some() && !self.writing).then(|| self.finder.clone());
        let body = if self.writing {
            div().size_full().into_any_element()
        } else if self.chosen.len() > 1 {
            self.render_several(cx)
        } else if self.chosen.is_empty() && self.alone {
            // The list says already that there is nothing.
            div().size_full().into_any_element()
        } else if self.chosen.is_empty() {
            let state = EmptyState::new("nothing-chosen", gpui_kit::component::IconName::Inbox, tr!("reader.nothing")).description(tr!("reader.nothing_hint"));
            v_flex().size_full().items_center().justify_center().pb(BAR).child(state).into_any_element()
        } else {
            self.render_thread(&dates::now(), window, cx)
        };
        if let Some(over) = &self.over {
            self.was_over = over.clone();
        }
        let hovers = ui::motion::presence("link-under", self.over.is_some(), window, cx);
        let theme = cx.theme();
        let over = (hovers > 0.).then(|| {
            div()
                .absolute()
                .bottom_0()
                .left_0()
                .opacity(hovers)
                .max_w(relative(0.8))
                .px_2()
                .py_0p5()
                .rounded_tr(theme.radius)
                .border_1()
                .border_color(theme.border)
                .bg(theme.popover)
                .text_xs()
                .text_color(theme.muted_foreground)
                .truncate()
                .child(self.was_over.clone())
        });
        // In a window of its own there is nothing else the keyboard could be with.
        let ring = ui::focus_ring(self.focus.is_focused(window) && !self.apart, window, cx);
        let (writing, background) = (self.writing, theme.background);
        // An answer slides up from the lower edge and back down, a new message fades in where the mail was.
        let up = ui::motion::sliding("answer-slides", self.composer.is_some() && !writing, window, cx);
        let comes = ui::motion::presence("message-comes", writing, window, cx);
        if up == 0. {
            self.leaving = None;
        }
        let composer = self.composer().cloned();
        let answer = composer.clone().filter(|_| !writing).or(self.leaving.clone().filter(|_| !writing)).map(|answer| {
            // The conversation fades out under it instead of being cut off.
            let fade =
                div().absolute().left_0().right_0().top(px(-24.)).h(px(24.)).opacity(up).bg(linear_gradient(180., linear_color_stop(background.opacity(0.), 0.), linear_color_stop(background, 1.)));
            // What slides out takes no more clicks.
            let closed = composer.is_none().then(|| div().absolute().inset_0().occlude());
            let pane = v_flex().relative().w_full().max_h(self.tall.get() * 0.72).child(answer).children(closed);
            div().relative().flex_none().child(fade).child(ui::motion::Reveal::new("answer", up, pane))
        });
        let tall = self.tall.clone();
        v_flex()
            .id("reader")
            .size_full()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Reader::on_key))
            .on_prepaint(move |bounds, window, _| {
                // An answer that is open gets its share of the new height in the next frame.
                if tall.replace(bounds.size.height) != bounds.size.height {
                    window.request_animation_frame();
                }
            })
            .children(finder)
            .when(!writing, |this| {
                this.child(div().relative().flex_1().min_h_0().child(div().size_full().opacity(solid).child(body)).child(Scrollbar::vertical(&self.scroll)).children(over).children(ring))
            })
            .children(composer.filter(|_| writing).map(|composer| div().flex_1().min_h_0().relative().top(rems(0.5) * (1. - comes)).opacity(comes).child(composer)))
            .children(answer)
    }
}
