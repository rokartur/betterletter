//! A message being written: who gets it, the subject, the text with marks for its looks, files, and the message it
//! answers. It saves itself as a draft while the user writes, and what is left in it when it closes.

mod bar;
mod cards;
mod files;
mod find;
mod head;
mod markup;
mod preview;
mod seals;
mod text;
mod window;

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use betterletter_core::engine::{Engine, Event};
use betterletter_core::marks::Touch;
use betterletter_core::{Address, Conversation, Draft, DraftId, Error, File, Kind, MessageId, oauth};
use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::input::{EditorState, Enter, Escape, InputEvent, InputState, Paste};
use gpui_kit::component::{ActiveTheme as _, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::post::{Post, sign_of};
use crate::settings::{Settings, Spelling};
use crate::spelling::Writing;
use crate::ui::find::{Find, FindEvent};
use crate::ui::mail_list::Dragging;
use crate::ui::reader::DraggedFile;
use crate::ui::recipients::{Recipients, RecipientsEvent};
use crate::ui::{self, Proof, motion, when};
use crate::{keys, spelling, tr};

use markup::Marked;
pub use markup::can as can_mark_up;
pub use preview::letter;
use text::Palette;
pub use window::ComposerWindow;

/// How long the writing rests before the draft is saved.
const REST: Duration = Duration::from_millis(1500);
/// How long a message on its way out waits for the preview of a link in it.
const HURRY: Duration = Duration::from_secs(3);
/// How often what it waits for is looked at.
const STEP: Duration = Duration::from_millis(40);

/// Something the user has to say yes to before a message leaves.
#[derive(Clone)]
struct Question {
    title: SharedString,
    text: SharedString,
    yes: SharedString,
    /// Enter alone is no yes to this one.
    grave: bool,
}

pub enum ComposerEvent {
    /// The message is in the outbox.
    Sent(DraftId),
    /// Discarded, or put aside as a draft.
    Closed,
    /// It goes on in a window of its own, with this draft and what is still on its way into it.
    PopOut(Box<Draft>, Vec<Coming>),
    Failed(Error),
}

/// What is on its way into the message, from a server in most cases.
#[derive(Clone)]
pub enum Coming {
    /// A file of the forwarded message.
    File(File),
    /// A whole message, to go along as a file with this name.
    Message(MessageId, String),
    /// Files and folders from outside the app.
    Outside(Vec<PathBuf>),
    /// What the user still does in Preview to a file that is in it already.
    Marked(Marked),
}

pub struct Composer {
    post: Entity<Post>,
    draft: Draft,
    to: Entity<Recipients>,
    cc: Entity<Recipients>,
    bcc: Entity<Recipients>,
    reply_to: Entity<Recipients>,
    /// Which rows of the head are open beside the first.
    has_cc: bool,
    has_bcc: bool,
    has_reply_to: bool,
    /// The rows a short answer has no use for: the sender and the subject.
    all_rows: bool,
    subject: Entity<InputState>,
    text: Entity<EditorState>,
    /// The bar that finds words in it.
    finder: Entity<Find>,
    hits: find::Hits,
    proof: Entity<Proof>,
    writing: Writing,
    palette: Rc<RefCell<Palette>>,
    /// The highlighter reads it: a text without marks has no looks.
    plain: Rc<Cell<bool>>,
    dressed: Option<text::Dressed>,
    /// The text it started with: a message with nothing more in it is not worth keeping.
    begun: String,
    /// The signature in the text, as it was put there.
    signature: String,
    /// It has the pane or a window to itself.
    whole: bool,
    /// In a window of its own already, whose own buttons close it.
    alone: bool,
    /// The quoted message is unfolded.
    quoted: bool,
    /// What it looks like, made when it is unfolded for the first time.
    quote_html: Option<SharedString>,
    /// The text is shown the way it arrives, by a page that then has the focus in place of the field.
    preview: bool,
    /// When the one took the place of the other.
    turned: Option<Instant>,
    page: FocusHandle,
    coming: Vec<Coming>,
    /// Some of it was not to be had offline.
    refused: bool,
    /// Files being copied for the draft.
    copying: usize,
    links: cards::Links,
    seals: seals::Seals,
    /// Those that are open in Preview.
    marked: Vec<Marked>,
    watching: Task<()>,
    /// Its pictures were made as small as the settings say.
    shrunk: bool,
    /// It waited for the pages it still asked.
    hurried: bool,
    /// Something is still to be done before what the user asked for.
    waiting: bool,
    /// What keeps the message from leaving, until the user goes on.
    warning: Option<SharedString>,
    changed: bool,
    /// A save is running, and what comes after it.
    saving: bool,
    /// The number the draft has got. Whoever saves holds it meanwhile: two at once would make two drafts of it.
    number: Arc<Mutex<DraftId>>,
    resting: Task<()>,
    /// It left as a message or was thrown away, so nothing of it is kept.
    done: bool,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<ComposerEvent> for Composer {}

/// The composers there are, each with the window it is in.
#[derive(Default)]
struct Open(Vec<(WeakEntity<Composer>, AnyWindowHandle)>);

impl Global for Open {}

/// Brings up the composer that has this draft already; false when there is none. Of a draft written in two places at once
/// only what stands in one of them would be kept.
pub fn go_on(id: DraftId, window: &mut Window, cx: &mut App) -> bool {
    let open = cx.default_global::<Open>();
    open.0.retain(|(composer, _)| composer.upgrade().is_some());
    let there: Vec<_> = open.0.iter().filter_map(|(composer, place)| Some((composer.upgrade()?, *place))).collect();
    let has = |composer: &Composer| !composer.done && composer.draft.id == id;
    let Some((composer, place)) = there.into_iter().find(|(composer, _)| has(composer.read(cx))) else { return false };
    if place == window.window_handle() {
        composer.update(cx, |composer, cx| composer.focus_first(window, cx));
    } else {
        let _ = place.update(cx, |_, window, cx| {
            window.activate_window();
            composer.update(cx, |composer, cx| composer.focus_first(window, cx));
        });
    }
    true
}

impl Composer {
    /// `along` is what a forwarded message or the composer before this one still waits for.
    pub fn new(draft: Draft, along: Vec<Coming>, whole: bool, window: &mut Window, cx: &mut Context<Composer>) -> Composer {
        let own = (cx.weak_entity(), window.window_handle());
        cx.default_global::<Open>().0.push(own);
        let post = Post::of(cx);
        let to = cx.new(|cx| Recipients::new("compose.to", draft.to.clone(), window, cx));
        let cc = cx.new(|cx| Recipients::new("compose.cc", draft.cc.clone(), window, cx));
        let bcc = cx.new(|cx| Recipients::new("compose.bcc", draft.bcc.clone(), window, cx));
        let reply_to = cx.new(|cx| Recipients::new("reader.reply_to", draft.reply_to.clone(), window, cx));
        let (palette, plain) = (Rc::new(RefCell::new(Palette::of(cx))), Rc::new(Cell::new(draft.plain)));
        let writing = Writing::marked(plain.clone());
        let subject = cx.new(|cx| spelling::checked(InputState::new(window, cx).default_value(draft.subject.clone()), &writing.beside(), cx));
        let text = text::field(&draft.text, &palette, &plain, &writing, window, cx);
        let finder = cx.new(|cx| Find::new(true, window, cx));
        let hits = find::Hits::new(&text, cx);
        let proof = Proof::new(&text, writing.clone(), cx);
        let mut subscriptions = vec![
            cx.subscribe_in(&subject, window, |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::Change => this.touch(cx),
                InputEvent::PressEnter { secondary: true, .. } => this.send(window, cx),
                InputEvent::PressEnter { .. } => this.text.update(cx, |text, cx| text.focus(window, cx)),
                _ => {}
            }),
            cx.subscribe_in(&text, window, |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    this.touch(cx);
                    this.look_from_caret(cx);
                    this.follow_links(cx);
                }
                InputEvent::PressEnter { secondary: true, .. } => this.send(window, cx),
                InputEvent::Focus | InputEvent::Blur => cx.notify(),
                _ => {}
            }),
            cx.observe_global::<spelling::Words>(|this, cx| {
                spelling::check_again(&this.subject, &this.writing.beside(), cx);
                spelling::check_again(&this.text, &this.writing, cx);
            }),
            // Its height follows the lines, which the field breaks as it draws them.
            cx.observe(&text, |_, _, cx| cx.notify()),
            cx.subscribe_in(&finder, window, |this, _, event: &FindEvent, window, cx| this.found(event, window, cx)),
            cx.subscribe(&post, |this, _, event: &Event, cx| match event {
                Event::File(id, path) => this.file_came(*id, path, cx),
                Event::Source(id, path) => this.message_came(*id, path, cx),
                Event::Status(_) => this.ask_again(cx),
                _ => {}
            }),
            cx.observe_window_activation(window, |this, window, cx| {
                if window.is_window_active() {
                    this.look_for_certificates(cx);
                }
            }),
            cx.on_release(|this, cx| this.keep(cx)),
        ];
        for field in [&to, &cc, &bcc, &reply_to] {
            subscriptions.push(cx.subscribe(field, |this, _, event: &RecipientsEvent, cx| {
                if let RecipientsEvent::Hidden(people) = event {
                    this.has_bcc = true;
                    this.bcc.update(cx, |bcc, cx| bcc.add(people.clone(), cx));
                }
                this.touch(cx);
                this.follow_seals(cx);
            }));
        }
        let signature = post
            .read(cx)
            .account(draft.account)
            .and_then(|account| account.signatures.iter().map(|signature| sign_of(&signature.text)).find(|sign| !sign.is_empty() && (draft.text.ends_with(sign.as_str()) || draft.below == *sign)))
            .unwrap_or_default();
        let mut composer = Composer {
            post,
            to,
            cc,
            bcc,
            reply_to,
            has_cc: !draft.cc.is_empty(),
            has_bcc: !draft.bcc.is_empty(),
            has_reply_to: !draft.reply_to.is_empty(),
            all_rows: whole || draft.kind == Kind::New,
            subject,
            text,
            finder,
            hits,
            proof,
            writing,
            palette,
            plain,
            dressed: None,
            begun: draft.text.clone(),
            signature,
            whole,
            alone: false,
            quoted: false,
            quote_html: None,
            preview: false,
            turned: None,
            page: cx.focus_handle(),
            coming: Vec::new(),
            refused: false,
            copying: 0,
            links: cards::Links::of(&draft.text),
            seals: seals::Seals::default(),
            marked: Vec::new(),
            watching: Task::ready(()),
            shrunk: false,
            hurried: false,
            waiting: false,
            warning: None,
            changed: false,
            saving: false,
            number: Arc::new(Mutex::new(draft.id)),
            resting: Task::ready(()),
            done: false,
            draft,
            _subscriptions: subscriptions,
        };
        for coming in along {
            composer.bring(coming, cx);
        }
        composer.follow_seals(cx);
        composer
    }

    /// The keyboard goes to the first field that lacks something.
    pub fn focus_first(&mut self, window: &mut Window, cx: &mut Context<Composer>) {
        if self.to.read(cx).addresses().is_empty() || self.is_redirect() {
            self.to.update(cx, |to, cx| to.focus(window, cx));
        } else if self.whole && self.draft.kind == Kind::New && self.subject.read(cx).value().is_empty() {
            self.subject.update(cx, |subject, cx| subject.focus(window, cx));
        } else {
            // The signature is under the caret, not before it.
            self.text.update(cx, |text, cx| {
                text.set_selected_range(0..0, cx);
                text.focus(window, cx);
            });
        }
    }

    /// Whether this is an answer to a message.
    pub fn answers(&self, message: MessageId) -> bool {
        self.draft.kind == Kind::Reply && self.draft.source == Some(message)
    }

    /// Goes on with the answer, to these people too.
    pub fn go_on_with(&mut self, to: Vec<Address>, cc: Vec<Address>, window: &mut Window, cx: &mut Context<Composer>) {
        let known: Vec<Address> = [&self.to, &self.cc, &self.bcc].iter().flat_map(|field| field.read(cx).addresses().to_vec()).collect();
        let new = |addresses: Vec<Address>| addresses.into_iter().filter(|address| !known.iter().any(|own| own.same(&address.email))).collect::<Vec<_>>();
        let (to, cc) = (new(to), new(cc));
        self.has_cc |= !cc.is_empty();
        self.to.update(cx, |field, cx| field.add(to, cx));
        self.cc.update(cx, |field, cx| field.add(cc, cx));
        self.text.update(cx, |text, cx| text.focus(window, cx));
        cx.notify();
    }

    /// The number of the draft; 0 until it was saved for the first time.
    pub fn draft_id(&self) -> DraftId {
        self.draft.id
    }

    pub fn title(&self, cx: &App) -> SharedString {
        let subject = self.subject.read(cx).value();
        if subject.trim().is_empty() { tr!("compose.title") } else { subject }
    }

    /// A message sent on as it is has no text of its own.
    fn is_redirect(&self) -> bool {
        self.draft.kind == Kind::Redirect
    }

    // Saving.

    fn touch(&mut self, cx: &mut Context<Composer>) {
        self.changed = true;
        self.warning = None;
        self.resting = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(REST).await;
            let _ = this.update(cx, |this, cx| this.save(cx));
        });
        cx.notify();
    }

    /// The draft as the fields have it now.
    fn collect(&mut self, cx: &App) {
        self.draft.to = self.to.read(cx).addresses().to_vec();
        self.draft.cc = self.cc.read(cx).addresses().to_vec();
        self.draft.bcc = self.bcc.read(cx).addresses().to_vec();
        self.draft.reply_to = self.reply_to.read(cx).addresses().to_vec();
        if self.is_redirect() {
            return;
        }
        self.draft.subject = self.subject.read(cx).value().trim().to_string();
        self.draft.text = self.text.read(cx).value().to_string();
        self.draft.plain = self.plain.get();
    }

    /// Whether there is nothing more in it than what it started with.
    fn is_untouched(&self, cx: &App) -> bool {
        let nobody = self.to.read(cx).addresses().is_empty();
        if self.is_redirect() {
            return nobody;
        }
        let text = self.text.read(cx).value();
        let unwritten = text.trim().is_empty() || text.trim() == self.begun.trim();
        unwritten && self.draft.files.is_empty() && self.coming.is_empty() && (self.draft.kind != Kind::New || self.subject.read(cx).value().trim().is_empty() && nobody)
    }

    /// Saves in the background: a draft with large files takes a while to write out.
    fn save(&mut self, cx: &mut Context<Composer>) {
        if !self.changed || self.saving || self.done || self.is_redirect() || self.is_untouched(cx) && self.draft.id == 0 {
            return;
        }
        self.collect(cx);
        (self.changed, self.saving) = (false, true);
        let (engine, draft, number) = (self.post.read(cx).engine.clone(), self.settled(false, cx), self.number.clone());
        let saved = cx.background_spawn(async move { put_down(&engine, draft, &number) });
        cx.spawn(async move |this, cx| {
            let saved = saved.await;
            let _ = this.update(cx, |this, cx| {
                this.saving = false;
                match saved {
                    Ok(id) => this.draft.id = id,
                    Err(error) => eprintln!("betterletter: draft: {error}"),
                }
                if this.changed {
                    this.touch(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The composer goes: what is in it is kept now, and nothing after that.
    pub fn finish(&mut self, cx: &mut App) {
        self.keep(cx);
        self.done = true;
    }

    /// Saves what is left when the composer closes.
    fn keep(&mut self, cx: &mut App) {
        if self.done || !self.changed || self.is_redirect() || self.is_untouched(cx) && self.draft.id == 0 {
            return;
        }
        self.collect(cx);
        match put_down(&self.post.read(cx).engine, self.settled(false, cx), &self.number) {
            Ok(id) => self.draft.id = id,
            Err(error) => eprintln!("betterletter: draft: {error}"),
        }
    }

    // Sending.

    fn send(&mut self, window: &mut Window, cx: &mut Context<Composer>) {
        let wait = i64::from(cx.global::<Settings>().undo_send);
        self.send_at(oauth::now() + wait, window, cx);
    }

    /// Asks for a time and sends the message then.
    fn send_later(&mut self, window: &mut Window, cx: &mut Context<Composer>) {
        let composer = cx.weak_entity();
        when::ask(tr!("compose.send_when"), tr!("compose.schedule"), window, cx, move |at, window, cx| {
            let _ = composer.update(cx, |composer, cx| composer.send_at(at, window, cx));
        });
    }

    fn send_at(&mut self, at: i64, window: &mut Window, cx: &mut Context<Composer>) {
        // It is on its way already.
        if self.done || self.waiting {
            return;
        }
        let mut wrong = None;
        for field in [&self.to, &self.cc, &self.bcc, &self.reply_to] {
            if !field.update(cx, |field, cx| field.take_typed(window, cx)) {
                wrong.get_or_insert(field.clone());
            }
        }
        if let Some(field) = wrong {
            field.update(cx, |field, cx| field.focus(window, cx));
            return self.warn(tr!("compose.wrong_address"), cx);
        }
        self.collect(cx);
        if self.draft.recipients().is_empty() {
            self.to.update(cx, |to, cx| to.focus(window, cx));
            return self.warn(tr!("compose.no_recipients"), cx);
        }
        if !self.coming.is_empty() || self.copying > 0 {
            let offline = self.copying == 0 && self.post.read(cx).is_offline();
            return self.warn(if offline { tr!("compose.files_offline") } else { tr!("compose.files_coming") }, cx);
        }
        // Who can read it is known in a moment.
        self.follow_seals(cx);
        if self.seals.is_busy() {
            return self.send_once_known(at, window, cx);
        }
        let mut questions = Vec::new();
        if let Some(why) = self.stays_open() {
            questions.push(Question { title: tr!("compose.send_open_title"), text: why, yes: tr!("compose.send_open"), grave: true });
        }
        let mut ask = |title: SharedString, text: SharedString, yes: SharedString| questions.push(Question { title, text, yes, grave: false });
        if !self.is_redirect() {
            if self.draft.subject.is_empty() {
                ask(tr!("compose.no_subject_title"), tr!("compose.no_subject"), tr!("compose.send_anyway"));
            }
            if self.draft.files.iter().all(|file| file.cid.is_some()) && promises_a_file(&self.draft.text) {
                ask(tr!("compose.no_file_title"), tr!("compose.no_file"), tr!("compose.send_anyway"));
            }
            if cx.global::<Settings>().spelling == Spelling::Sending {
                let wrong = spelling::mistakes(&self.draft.text, &self.writing);
                if !wrong.is_empty() {
                    self.writing.show(cx);
                    ask(tr!("compose.spelling_title"), tr!("compose.spelling", words = wrong.join(", ")), tr!("compose.send_anyway"));
                }
            }
        }
        self.ask(questions, at, window, cx);
    }

    /// Sends the message as soon as it is known who has a certificate.
    fn send_once_known(&mut self, at: i64, window: &mut Window, cx: &mut Context<Composer>) {
        self.waiting = true;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            while this.read_with(cx, |this, _| this.seals.is_busy()).unwrap_or(false) {
                cx.background_executor().timer(STEP).await;
            }
            let _ = this.update_in(cx, |this, window, cx| {
                this.waiting = false;
                this.send_at(at, window, cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Puts the questions one after another; the message leaves when each was answered with yes.
    fn ask(&mut self, mut questions: Vec<Question>, at: i64, window: &mut Window, cx: &mut Context<Composer>) {
        if questions.is_empty() {
            return self.leave(at, cx);
        }
        let Question { title, text, yes, grave } = questions.remove(0);
        let composer = cx.weak_entity();
        ui::ask(title, text, yes, grave, window, cx, move |window, cx| {
            let (composer, questions) = (composer.clone(), questions.clone());
            // The next question opens once this one is gone.
            window.defer(cx, move |window, cx| drop(composer.update(cx, |composer, cx| composer.ask(questions, at, window, cx))));
        });
    }

    fn warn(&mut self, text: SharedString, cx: &mut Context<Composer>) {
        self.warning = Some(text);
        cx.notify();
    }

    /// Runs `then` once no save runs: the draft gets its number from one, and without that the message would stay
    /// behind as a draft too.
    fn once_saved(&mut self, cx: &mut Context<Composer>, then: impl FnOnce(&mut Composer, &mut Context<Composer>) + 'static) {
        self.once(|this| !this.saving && this.copying == 0, None, cx, then);
    }

    /// Runs `then` when it `is_ready`, or when it was given long enough for that.
    fn once(&mut self, is_ready: fn(&Composer) -> bool, patience: Option<Duration>, cx: &mut Context<Composer>, then: impl FnOnce(&mut Composer, &mut Context<Composer>) + 'static) {
        self.waiting = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let mut waited = Duration::ZERO;
            while patience.is_none_or(|patience| waited < patience) && this.read_with(cx, |this, _| !is_ready(this)).unwrap_or(false) {
                cx.background_executor().timer(STEP).await;
                waited += STEP;
            }
            let _ = this.update(cx, |this, cx| {
                this.waiting = false;
                then(this, cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn pop_out(&mut self, cx: &mut Context<Composer>) {
        if self.alone {
            return;
        }
        self.once_saved(cx, |this, cx| {
            this.collect(cx);
            this.keep(cx);
            this.done = true;
            cx.emit(ComposerEvent::PopOut(Box::new(this.draft.clone()), this.hand_over()));
        });
    }

    fn leave(&mut self, at: i64, cx: &mut Context<Composer>) {
        if self.done {
            return;
        }
        if self.saving || self.copying > 0 {
            return self.once_saved(cx, move |this, cx| this.leave(at, cx));
        }
        // A page that is being read may still say what it is before the message leaves.
        if self.links.is_busy() && !self.hurried {
            self.hurried = true;
            return self.once(|this| !this.links.is_busy(), Some(HURRY), cx, move |this, cx| this.leave(at, cx));
        }
        if self.shrink(cx) {
            return self.once_saved(cx, move |this, cx| this.leave(at, cx));
        }
        let (engine, mut draft) = (self.post.read(cx).engine.clone(), self.settled(true, cx));
        match engine.send(&mut draft, at) {
            Ok(()) => {
                self.done = true;
                cx.emit(ComposerEvent::Sent(draft.id));
            }
            Err(error) => {
                self.draft.id = draft.id;
                cx.emit(ComposerEvent::Failed(error));
            }
        }
    }

    fn close(&mut self, cx: &mut Context<Composer>) {
        cx.emit(ComposerEvent::Closed);
    }

    fn discard(&mut self, window: &mut Window, cx: &mut Context<Composer>) {
        if self.draft.id == 0 && self.is_untouched(cx) {
            return self.throw_away(cx);
        }
        let composer = cx.weak_entity();
        ui::ask(tr!("compose.discard_title"), tr!("compose.discard_description"), tr!("compose.discard"), true, window, cx, move |_, cx| {
            drop(composer.update(cx, |composer, cx| composer.throw_away(cx)))
        });
    }

    fn throw_away(&mut self, cx: &mut Context<Composer>) {
        self.done = true;
        // A save that still runs would leave it behind.
        self.draft.id = *self.number.lock().unwrap_or_else(PoisonError::into_inner);
        if let Err(error) = self.post.read(cx).engine.discard_draft(&self.draft) {
            cx.emit(ComposerEvent::Failed(error));
        }
        self.close(cx);
    }
}

impl Focusable for Composer {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        if self.is_redirect() { self.to.focus_handle(cx) } else { self.text.read(cx).focus_handle(cx) }
    }
}

impl Render for Composer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Composer>) -> impl IntoElement {
        *self.palette.borrow_mut() = Palette::of(cx);
        self.repaint(cx);
        let head = self.render_head(window, cx);
        let body = if self.is_redirect() { self.render_original(cx) } else { self.render_text(window, cx) };
        let takes = cx.theme().motion_tokens().duration_normal;
        let shown = self.turned.map_or(1., |since| motion::come(since, takes, window, cx));
        let cards = self.render_cards(window, cx);
        let quote = self.render_quote(window, cx);
        let files = self.render_files(window, cx);
        let toolbar = self.render_toolbar(window, cx);
        let focused = self.text.read(cx).focus_handle(cx).contains_focused(window, cx);
        let whole = self.whole;
        let theme = cx.theme();
        let drop = |style: StyleRefinement| style.visible();
        let target = div()
            .absolute()
            .inset_0()
            .invisible()
            .group_drag_over::<ExternalPaths>("composer", drop)
            .group_drag_over::<DraggedFile>("composer", drop)
            .group_drag_over::<Dragging>("composer", drop)
            .flex()
            .items_center()
            .justify_center()
            .rounded(theme.radius_lg)
            .border_2()
            .border_color(theme.ring)
            .bg(theme.background.opacity(0.9))
            .text_sm()
            .child(tr!("compose.drop"));
        let field = v_flex()
            .relative()
            .group("composer")
            .when(!self.is_redirect(), |this| {
                this.on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| this.attach(paths.paths(), cx)))
                    .on_drop(cx.listener(|this, dragged: &DraggedFile, _, cx| this.bring(Coming::File(File { cid: None, ..dragged.file.clone() }), cx)))
                    .on_drop(cx.listener(|this, dragged: &Dragging, _, cx| {
                        let conversations: Vec<Conversation> = dragged.conversations(cx);
                        this.enclose(conversations.iter().flat_map(|conversation| conversation.messages.last().copied()).collect(), cx)
                    }))
            })
            .bg(theme.background)
            .when(!whole, |this| {
                // The border turns strong on hover and focus, as in ade's composer.
                this.border_1().rounded(theme.radius_lg).border_color(if focused { theme.input } else { theme.border }).hover(|this| this.border_color(theme.input)).shadow(ui::resting_shadow(cx))
            })
            .min_h_0()
            .when(whole, |this| this.size_full())
            .child(head)
            .when(!self.is_redirect(), |this| this.child(self.finder.clone()))
            .child(body.opacity(shown))
            .children(cards)
            .children(quote)
            .children(files)
            .child(toolbar)
            .when(!self.is_redirect(), |this| this.child(target));
        v_flex()
            .id("composer")
            .test_support()
            .key_context("Composer")
            .w_full()
            .min_h_0()
            .max_w(px(840.))
            .mx_auto()
            .px_4()
            .pb_4()
            .when(whole, |this| this.h_full().px_2().pb_2())
            .capture_action(cx.listener(|this, _: &Paste, window, cx| {
                if this.paste(window, cx) {
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|this, enter: &Enter, window, cx| {
                if !enter.secondary && !enter.shift && this.go_on(window, cx) {
                    cx.stop_propagation();
                }
            }))
            // What was written stays among the drafts.
            .on_action(cx.listener(|this, _: &Escape, _, cx| if this.alone { cx.propagate() } else { this.close(cx) }))
            .on_action(cx.listener(|this, _: &keys::Send, window, cx| this.send(window, cx)))
            .on_action(cx.listener(|this, _: &keys::SendLater, window, cx| this.send_later(window, cx)))
            .on_action(cx.listener(|this, _: &keys::AttachFiles, window, cx| this.pick_files(false, window, cx)))
            .on_action(cx.listener(|this, _: &keys::AppendMessages, _, cx| this.enclose(crate::windows::chosen_messages(cx), cx)))
            .on_action(cx.listener(|this, _: &keys::DiscardDraft, window, cx| this.discard(window, cx)))
            .on_action(cx.listener(|this, _: &keys::PopOut, _, cx| this.pop_out(cx)))
            .on_action(cx.listener(|this, _: &keys::MarkBold, window, cx| this.touch_up(Touch::Bold, window, cx)))
            .on_action(cx.listener(|this, _: &keys::MarkItalic, window, cx| this.touch_up(Touch::Italic, window, cx)))
            .on_action(cx.listener(|this, _: &keys::MarkUnderline, window, cx| this.touch_up(Touch::Underline, window, cx)))
            .on_action(cx.listener(|this, _: &keys::MarkLink, window, cx| this.mark_link(window, cx)))
            .on_action(cx.listener(|this, _: &keys::MarkList, window, cx| this.mark_lines(text::Lines::List, window, cx)))
            .on_action(cx.listener(|this, _: &keys::MarkNumbers, window, cx| this.mark_lines(text::Lines::Numbers, window, cx)))
            .on_action(cx.listener(|this, _: &keys::QuoteMore, window, cx| this.mark_lines(text::Lines::Deeper, window, cx)))
            .on_action(cx.listener(|this, _: &keys::QuoteLess, window, cx| this.mark_lines(text::Lines::Shallower, window, cx)))
            .on_action(cx.listener(|this, _: &keys::PasteQuoted, window, cx| this.paste_quoted(window, cx)))
            .on_action(cx.listener(|this, _: &keys::TogglePlain, window, cx| this.toggle_plain(window, cx)))
            .on_action(cx.listener(|this, _: &keys::TogglePreview, window, cx| this.toggle_preview(window, cx)))
            .on_action(cx.listener(|this, _: &keys::ToggleCc, window, cx| this.toggle_cc(window, cx)))
            .on_action(cx.listener(|this, _: &keys::ToggleBcc, window, cx| this.toggle_bcc(window, cx)))
            .on_action(cx.listener(|this, _: &keys::ToggleReplyTo, window, cx| this.toggle_reply_to(window, cx)))
            .when(self.can_sign(), |this| this.on_action(cx.listener(|this, _: &keys::ToggleSign, _, cx| this.toggle_sign(cx))))
            .when(self.can_encrypt(), |this| this.on_action(cx.listener(|this, _: &keys::ToggleEncrypt, _, cx| this.toggle_encrypt(cx))))
            .on_action(cx.listener(|this, _: &keys::InsertEmoji, window, cx| this.pick_emoji(window, cx)))
            .on_action(cx.listener(|this, _: &keys::FindInMessage, window, cx| this.find(window, cx)))
            .on_action(cx.listener(|this, _: &keys::FindSelection, window, cx| this.find(window, cx)))
            .on_action(cx.listener(|this, _: &keys::FindNext, window, cx| this.find_step(1, window, cx)))
            .on_action(cx.listener(|this, _: &keys::FindPrevious, window, cx| this.find_step(-1, window, cx)))
            .child(field)
    }
}

/// Saves a draft under the number it has by now.
fn put_down(engine: &Engine, mut draft: Draft, number: &Mutex<DraftId>) -> Result<DraftId, Error> {
    let mut number = number.lock().unwrap_or_else(PoisonError::into_inner);
    draft.id = *number;
    engine.keep_draft(&mut draft)?;
    *number = draft.id;
    Ok(draft.id)
}

/// Whether the text speaks of an attachment.
fn promises_a_file(text: &str) -> bool {
    let text = text.to_lowercase();
    ["w załączeniu", "w załączniku", "załączam", "w zalaczeniu", "w zalaczniku", "zalaczam", "przesyłam w zał", "attached", "attachment", "i attach", "im anhang", "ci-joint"]
        .iter()
        .any(|word| text.contains(word))
}

#[cfg(test)]
mod tests {
    use super::promises_a_file;

    #[test]
    fn a_forgotten_file_is_noticed() {
        assert!(promises_a_file("Cześć,\nw załączniku plan."));
        assert!(promises_a_file("Please find ATTACHED the plan"));
        assert!(!promises_a_file("See you at ten"));
    }
}
