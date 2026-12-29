//! The window: the sidebar, the list and the conversation, the outbox that takes the list's place, and what the user's
//! commands do to all of them. A window for one conversation is the same with only the conversation in it.

mod changes;
mod commands;
mod panes;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use betterletter_core::engine::{Event, Made, Task as Work, TaskKind, TaskState};
use betterletter_core::{AccountId, Conversation, Draft, DraftId, DraftState, Error, MessageId, Place, Role as Purpose, compose, oauth};
use gpui_kit::base::actions::Cancel;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Theme, WindowExt as _};
use gpui_kit::*;

use crate::errors::{explain, in_short};
use crate::menus::Shown;
use crate::post::{self, Post};
use crate::settings::{self, Layout, Settings};
use crate::ui::accounts::AccountForm;
use crate::ui::composer::{Coming, ComposerEvent, ComposerWindow};
use crate::ui::icons::AppIcon;
use crate::ui::mail_list::{Asking, Cause, MailList, MailListEvent};
use crate::ui::outbox::{Outbox, OutboxEvent};
use crate::ui::palette::{Palette, PaletteEvent};
use crate::ui::reader::{Reader, ReaderEvent};
use crate::ui::sidebar::{Sidebar, SidebarEvent};
use crate::ui::toast::{Countdown, make_room, toast};
use crate::ui::{self, Variant};
use crate::{dates, notify, tr, windows};

use changes::Undone;
use panes::Panes;

/// How long the toast of a change offers to take it back.
const TOAST: Duration = Duration::from_secs(7);
/// Coming back to the window checks the mail, but not at every glance.
const GLANCE: Duration = Duration::from_secs(30);

/// Marks the toast of the last change, so that the next one takes its place.
struct Changed;
/// Marks the toast of a message on its way out.
struct Leaving;
/// Marks the toast of a message that was put aside.
struct Kept;
/// Marks the toast of files that were saved.
struct Saved;
/// Marks the one about something that cannot be done offline.
struct NeedsNetwork;

pub struct BetterLetter {
    post: Entity<Post>,
    sidebar: Entity<Sidebar>,
    list: Entity<MailList>,
    reader: Entity<Reader>,
    outbox: Entity<Outbox>,
    /// While there is no account: the form for the first one, in place of the mail.
    welcome: Option<Entity<AccountForm>>,
    /// The window is for this one line of a list.
    only: Option<i64>,
    /// The outbox stands in the list's place.
    sending: bool,
    undone: Vec<Undone>,
    /// What was taken back and can be done again, the last one last.
    redone: Vec<Undone>,
    /// The commands, or the mailboxes to choose from, over the window.
    palette: Option<(Entity<Palette>, Subscription)>,
    /// What had the keyboard when the button of the menu was pressed.
    before_menu: Option<FocusHandle>,
    /// The panel put away last, while it fades.
    leaving: Option<Entity<Palette>>,
    panes: Panes,
    saving_panes: Option<Task<()>>,
    /// The sidebar lies over the other panes of a window that has no room for it beside them.
    drawer: bool,
    /// When the window was laid out as it is now: it fades in then.
    laid: Option<Instant>,
    checked: Instant,
    /// What was saved last, and when: several files at once have one toast.
    saved: (Instant, Vec<PathBuf>),
    saving_bounds: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl BetterLetter {
    pub fn new(place: Place, only: Option<i64>, window: &mut Window, cx: &mut Context<BetterLetter>) -> BetterLetter {
        let post = Post::of(cx);
        let sidebar = cx.new(Sidebar::new);
        let list = cx.new(|cx| MailList::new(place.clone(), only, window, cx));
        let reader = cx.new(|cx| Reader::new(only.is_some(), window, cx));
        let outbox = cx.new(Outbox::new);
        if only.is_none() {
            sidebar.update(cx, |sidebar, cx| sidebar.set_current(Some(place), cx));
        }
        Theme::update(cx, |theme| theme.notification.placement = Anchor::BottomRight);
        let laid = |settings: &Settings| (settings.layout, settings.compact);
        let mut before = laid(cx.global::<Settings>());
        let subscriptions = vec![
            cx.subscribe_in(&post, window, |this, _, event: &Event, window, cx| this.hear(event, window, cx)),
            cx.observe_in(&post, window, |this, _, window, cx| {
                this.welcome(window, cx);
                cx.notify();
            }),
            // The layout and the widths are settings, and another window may change them.
            cx.observe_global::<Settings>(move |this, cx| {
                let settings = cx.global::<Settings>();
                let now = laid(settings);
                if this.saving_panes.is_none() {
                    this.panes = Panes::of(settings);
                }
                if std::mem::replace(&mut before, now) != now {
                    this.laid = Some(cx.background_executor().now());
                }
                cx.notify();
            }),
            cx.subscribe_in(&sidebar, window, BetterLetter::on_sidebar),
            cx.subscribe_in(&list, window, BetterLetter::on_list),
            cx.subscribe_in(&reader, window, BetterLetter::on_reader),
            cx.subscribe_in(&outbox, window, BetterLetter::on_outbox),
            // Its message stands in the reader's place.
            cx.observe(&outbox, |_, _, cx| cx.notify()),
            // What the bars show belongs to these two.
            cx.observe_in(&list, window, |this, list, window, cx| {
                this.close_when_gone(window, cx);
                let empty = list.read(cx).is_empty(cx);
                this.reader.update(cx, |reader, cx| reader.set_alone(empty, cx));
                cx.notify();
            }),
            cx.observe(&reader, |_, reader, cx| {
                make_room(reader.read(cx).composer().is_some(), cx);
                cx.notify();
            }),
            // Without a focused element no command would find its way here.
            cx.on_focus_lost(window, |this, window, cx| this.focus_list(window, cx)),
            cx.observe_window_activation(window, BetterLetter::on_activation),
            cx.observe_window_bounds(window, |this, window, cx| this.save_bounds(window, cx)),
        ];
        let mut betterletter = BetterLetter {
            post,
            sidebar,
            list,
            reader,
            outbox,
            welcome: None,
            only,
            sending: false,
            undone: Vec::new(),
            redone: Vec::new(),
            palette: None,
            before_menu: None,
            leaving: None,
            panes: Panes::of(cx.global::<Settings>()),
            saving_panes: None,
            drawer: false,
            laid: None,
            checked: Instant::now(),
            saved: (Instant::now(), Vec::new()),
            saving_bounds: Task::ready(()),
            _subscriptions: subscriptions,
        };
        betterletter.welcome(window, cx);
        betterletter.name_window(window, cx);
        betterletter.focus_list(window, cx);
        betterletter.tell_menus(cx);
        betterletter
    }

    /// Asks for the first account while there is none, and makes room for the mail once there is.
    fn welcome(&mut self, window: &mut Window, cx: &mut Context<BetterLetter>) {
        let empty = self.only.is_none() && self.post.read(cx).is_new(cx);
        if empty && self.welcome.is_none() {
            self.welcome = Some(cx.new(|cx| AccountForm::new(None, window, cx)));
        } else if !empty && self.welcome.is_some() {
            self.welcome = None;
        } else {
            return;
        }
        self.laid = Some(cx.background_executor().now());
        self.focus_list(window, cx);
    }

    fn on_activation(&mut self, window: &mut Window, cx: &mut Context<BetterLetter>) {
        if !window.is_window_active() {
            return;
        }
        if self.only.is_none() {
            windows::became_active(window, cx);
        }
        self.tell_menus(cx);
        if self.checked.elapsed() > GLANCE {
            self.check_mail(cx);
        }
    }

    /// The menus mark what is so in the window in front.
    fn tell_menus(&self, cx: &mut App) {
        let listing = self.list.read(cx).listing();
        let shown = Shown { sort: listing.sort, ascending: listing.ascending, filtered: listing.filter.is_on() };
        if *cx.global::<Shown>() != shown {
            cx.set_global(shown);
        }
    }

    /// Remembers where the window is, once it rests there.
    fn save_bounds(&mut self, window: &mut Window, cx: &mut Context<BetterLetter>) {
        let WindowBounds::Windowed(bounds) = window.window_bounds() else { return };
        if self.only.is_some() {
            return;
        }
        self.saving_bounds = cx.spawn(async move |_, cx| {
            cx.background_executor().timer(Duration::from_millis(600)).await;
            cx.update(|cx| {
                let frame = [bounds.origin.x, bounds.origin.y, bounds.size.width, bounds.size.height].map(f32::from);
                settings::change(cx, |settings| settings.window = Some(frame));
            });
        });
    }

    /// A window for one conversation goes with it, unless an answer is being written there.
    fn close_when_gone(&mut self, window: &mut Window, cx: &mut Context<BetterLetter>) {
        if self.only.is_some() && self.list.read(cx).is_empty(cx) && self.reader.read(cx).composer().is_none() {
            if let Some(last) = self.undone.pop() {
                windows::in_main(cx, |betterletter, window, cx| betterletter.take_over(last, window, cx));
            }
            window.remove_window();
        }
    }

    // What the views say.

    fn hear(&mut self, event: &Event, window: &mut Window, cx: &mut Context<BetterLetter>) {
        // Said once, by the window used last.
        if !windows::speaks_for_app(window, cx) {
            return;
        }
        match event {
            Event::Sent(id) => {
                notify::sent(cx);
                window.push_notification(Notification::success(tr!("toast.sent")).id1::<Leaving>(*id as usize), cx);
            }
            Event::Unsent(id, error) => {
                let (betterletter, id) = (cx.weak_entity(), *id);
                let note = Notification::error(explain(error)).id1::<Leaving>(id as usize).title(tr!("toast.unsent")).autohide(false).action(move |_, _, _| {
                    let betterletter = betterletter.clone();
                    ui::button("open-outbox", Variant::Secondary, tr!("toast.show")).on_click(move |_, window, cx| {
                        let _ = betterletter.update(cx, |betterletter, cx| {
                            betterletter.outbox.update(cx, |outbox, cx| outbox.choose(id, cx));
                            betterletter.show_outbox(window, cx);
                        });
                    })
                });
                notify::failed(cx);
                window.push_notification(note, cx);
            }
            Event::Refused(_, Error::Paused) => self.fail(&Error::Paused, window, cx),
            Event::Refused(_, error) => window.push_notification(Notification::error(explain(error)), cx),
            Event::Task(task) => self.task_ended(task, window, cx),
            _ => {}
        }
    }

    fn on_sidebar(&mut self, _: &Entity<Sidebar>, event: &SidebarEvent, window: &mut Window, cx: &mut Context<BetterLetter>) {
        // The arrow keys walk through the mailboxes and open each on the way.
        if matches!(event, SidebarEvent::Open(_) | SidebarEvent::Outbox) && !window.last_input_was_keyboard() {
            self.shut_drawer(window, cx);
        }
        match event {
            SidebarEvent::Open(place) => self.go(place.clone(), window, cx),
            SidebarEvent::Outbox => self.show_outbox(window, cx),
            SidebarEvent::Drop(act, conversations) => self.act(*act, conversations.clone(), window, cx),
            SidebarEvent::Fix(account) => ui::accounts::fix(*account, cx),
            SidebarEvent::Account(account) => ui::settings::open(ui::settings::Page::Account(*account), cx),
            SidebarEvent::Info(account) => ui::accounts::info(*account, window, cx),
            SidebarEvent::Smart(smart) => ui::conditions::edit_smart(*smart, window, cx),
            SidebarEvent::Export(folder) => self.export(*folder, window, cx),
            SidebarEvent::ReadAll(place) => self.read_all(place, window, cx),
            SidebarEvent::Failed(error) => self.fail(error, window, cx),
        }
    }

    fn on_list(&mut self, _: &Entity<MailList>, event: &MailListEvent, window: &mut Window, cx: &mut Context<BetterLetter>) {
        match event {
            MailListEvent::Chosen(cause) => self.show_chosen(*cause, window, cx),
            MailListEvent::Open => self.open_chosen(window, cx),
            MailListEvent::Act(act, conversations) => self.act(*act, conversations.clone(), window, cx),
            MailListEvent::Mark(mark, conversations) => self.mark_senders(*mark, conversations, window, cx),
            MailListEvent::Ask(asking, conversations) => self.ask(*asking, conversations.clone(), window, cx),
            MailListEvent::Place => {
                if self.only.is_none() && !self.sending {
                    let home = self.list.read(cx).home().clone();
                    self.sidebar.update(cx, |sidebar, cx| sidebar.set_current(Some(home), cx));
                }
                self.show_chosen(Cause::Asked, window, cx);
                self.name_window(window, cx);
                if window.is_window_active() {
                    self.tell_menus(cx);
                }
            }
        }
    }

    fn on_reader(&mut self, _: &Entity<Reader>, event: &ReaderEvent, window: &mut Window, cx: &mut Context<BetterLetter>) {
        match event {
            ReaderEvent::Act(act, conversations) => self.act(*act, conversations.clone(), window, cx),
            ReaderEvent::Mark(mark, address) => self.mark(*mark, std::slice::from_ref(address), window, cx),
            ReaderEvent::Ask(asking, conversations) => self.ask(*asking, conversations.clone(), window, cx),
            ReaderEvent::Contact(address) => self.add_contact(address, window, cx),
            ReaderEvent::Search(query) => {
                if self.only.is_some() {
                    let query = query.clone();
                    return windows::with_main(cx, move |betterletter, window, cx| betterletter.search(&query, window, cx));
                }
                self.search(query, window, cx);
            }
            ReaderEvent::Said(text) => window.push_notification(Notification::success(text.clone()), cx),
            ReaderEvent::Saved(path) => self.say_saved(path.clone(), window, cx),
            ReaderEvent::Failed(error) => self.fail(error, window, cx),
            ReaderEvent::PopOut(draft, along) => {
                open_composer(Draft::clone(draft), along.clone(), cx);
                self.show_chosen(Cause::News, window, cx);
            }
            ReaderEvent::Sending(id) => self.offer_to_take_back(*id, window, cx),
            ReaderEvent::Kept(id) => self.offer_to_go_on(*id, window, cx),
            ReaderEvent::Done => {
                // The list may have gone on to something else while this was written.
                self.show_chosen(Cause::News, window, cx);
                self.focus_list(window, cx);
                self.close_when_gone(window, cx);
            }
        }
    }

    fn on_outbox(&mut self, _: &Entity<Outbox>, event: &OutboxEvent, window: &mut Window, cx: &mut Context<BetterLetter>) {
        match event {
            OutboxEvent::Edit(draft) => {
                window.remove_notification::<Leaving>(cx);
                self.compose(Draft::clone(draft), Vec::new(), window, cx);
            }
            OutboxEvent::Changed => window.remove_notification::<Leaving>(cx),
            OutboxEvent::Failed(error) => self.fail(error, window, cx),
        }
    }

    pub fn fail(&self, error: &Error, window: &mut Window, cx: &mut Context<BetterLetter>) {
        if *error != Error::Paused {
            return window.push_notification(Notification::error(explain(error)), cx);
        }
        let note = toast(explain(error), |_, _| Icon::new(AppIcon::WifiOff).size_4().into_any_element()).id::<NeedsNetwork>().action(|_, _, _| {
            ui::button("go-online", Variant::Secondary, tr!("status.go_online")).on_click(|_, window, cx| {
                window.remove_notification::<NeedsNetwork>(cx);
                post::set_offline(false, cx);
            })
        });
        window.push_notification(note.timeout(Some(TOAST)), cx);
    }

    /// Says how an import or an export ended, with a way to what came of it.
    fn task_ended(&self, task: &Work, window: &mut Window, cx: &mut Context<BetterLetter>) {
        let import = task.kind == TaskKind::Import;
        if let TaskState::Failed(error) = &task.state {
            let title = if import { tr!("toast.import_failed") } else { tr!("toast.export_failed") };
            return window.push_notification(Notification::error(in_short(error)).title(title), cx);
        }
        if task.state != TaskState::Done {
            return;
        }
        let text = if import { tr!("toast.imported", count = task.done, name = task.name) } else { tr!("toast.exported", count = task.done, name = task.name) };
        let color = cx.theme().success;
        let mut note = toast(text, move |_, _| Icon::new(IconName::CircleCheck).size_4().text_color(color).into_any_element());
        if let Some(made) = task.made.clone() {
            let betterletter = cx.weak_entity();
            note = note.id1::<Work>(task.id as usize).action(move |_, _, _| {
                let (betterletter, made) = (betterletter.clone(), made.clone());
                let label = if import { tr!("toast.show") } else { tr!(crate::here_or("file.reveal", "file.reveal_here")) };
                ui::button("show-made", Variant::Secondary, label).on_click(move |_, window, cx| {
                    match &made {
                        Made::File(path) => cx.reveal_path(path),
                        Made::Folder(folder) => drop(betterletter.update(cx, |betterletter, cx| betterletter.go(Place::Folder(*folder), window, cx))),
                    }
                    window.remove_notification::<Work>(cx);
                })
            });
        }
        window.push_notification(note.timeout(Some(TOAST)), cx);
    }

    /// Says which file was saved, with a way to it.
    fn say_saved(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<BetterLetter>) {
        if self.saved.0.elapsed() > Duration::from_secs(2) {
            self.saved.1.clear();
        }
        self.saved.0 = Instant::now();
        self.saved.1.push(path);
        let paths = self.saved.1.clone();
        let text = match paths.as_slice() {
            [one] => tr!("reader.saved", name = one.file_name().unwrap_or_default().to_string_lossy()),
            several => tr!("reader.saved_several", count = several.len()),
        };
        let color = cx.theme().success;
        let note = toast(text, move |_, _| Icon::new(IconName::CircleCheck).size_4().text_color(color).into_any_element()).id::<Saved>().action(move |_, _, _| {
            let first = paths[0].clone();
            ui::button("reveal", Variant::Secondary, tr!(crate::here_or("file.reveal", "file.reveal_here"))).on_click(move |_, window, cx| {
                cx.reveal_path(&first);
                window.remove_notification::<Saved>(cx);
            })
        });
        window.push_notification(note.timeout(Some(TOAST)), cx);
    }

    /// Says that something worked, or why it did not.
    fn report(&self, done: Result<(), Error>, said: Option<SharedString>, window: &mut Window, cx: &mut Context<BetterLetter>) {
        match (done, said) {
            (Err(error), _) => self.fail(&error, window, cx),
            (Ok(()), Some(said)) => window.push_notification(Notification::success(said), cx),
            (Ok(()), None) => {}
        }
    }

    // Where to look.

    pub fn go(&mut self, place: Place, window: &mut Window, cx: &mut Context<BetterLetter>) {
        if self.only.is_some() {
            return windows::with_main(cx, move |betterletter, window, cx| betterletter.go(place, window, cx));
        }
        let from_outbox = std::mem::take(&mut self.sending);
        self.sidebar.update(cx, |sidebar, cx| sidebar.set_current(Some(place.clone()), cx));
        self.list.update(cx, |list, cx| list.show(place, window, cx));
        if from_outbox {
            self.show_chosen(Cause::Asked, window, cx);
        }
        self.name_window(window, cx);
        cx.notify();
    }

    fn search(&mut self, query: &str, window: &mut Window, cx: &mut Context<BetterLetter>) {
        self.leave_outbox(window, cx);
        self.list.update(cx, |list, cx| list.search_for(query, window, cx));
    }

    fn leave_outbox(&mut self, window: &mut Window, cx: &mut Context<BetterLetter>) {
        if std::mem::take(&mut self.sending) {
            let home = self.list.read(cx).home().clone();
            self.sidebar.update(cx, |sidebar, cx| sidebar.set_current(Some(home), cx));
            self.name_window(window, cx);
            cx.notify();
        }
    }

    /// Shows the conversation of a message, as a click on its notification asks for.
    pub fn open_message(&mut self, id: MessageId, window: &mut Window, cx: &mut Context<BetterLetter>) {
        let post = self.post.read(cx);
        let Ok(Some(message)) = post.engine.store().message(id) else { return };
        let place = match post.folder(message.folder).and_then(|folder| folder.role) {
            Some(Purpose::Inbox) => Place::Role(Purpose::Inbox),
            _ => Place::Folder(message.folder),
        };
        self.go(place, window, cx);
        self.list.update(cx, |list, cx| {
            let key = list.key_of(message.id, message.thread);
            list.expect(vec![key], true, window, cx);
        });
        self.focus_list(window, cx);
    }

    /// Shows a message and starts an answer to it.
    pub fn answer_message(&mut self, id: MessageId, window: &mut Window, cx: &mut Context<BetterLetter>) {
        self.open_message(id, window, cx);
        self.reader.update(cx, |reader, cx| reader.answer_when_here(id, window, cx));
    }

    pub fn show_outbox(&mut self, window: &mut Window, cx: &mut Context<BetterLetter>) {
        if self.only.is_some() {
            return windows::with_main(cx, |betterletter, window, cx| betterletter.show_outbox(window, cx));
        }
        self.sending = true;
        // What the toasts say stands beside each message there.
        window.remove_notification::<Leaving>(cx);
        self.sidebar.update(cx, |sidebar, cx| sidebar.set_current(None, cx));
        let place = self.list.read(cx).place().clone();
        self.reader.update(cx, |reader, cx| reader.show(Vec::new(), place, window, cx));
        self.outbox.focus_handle(cx).focus(window, cx);
        self.name_window(window, cx);
        cx.notify();
    }

    fn name_window(&self, window: &mut Window, cx: &App) {
        let name = match (self.only, self.list.read(cx).chosen(cx).as_slice()) {
            (Some(_), [one]) => crate::post::subject_of(&one.subject, one.seal).to_string(),
            (Some(_), _) => return,
            _ if self.sending => tr!("place.outbox").to_string(),
            _ => self.post.read(cx).name(self.list.read(cx).place(), cx),
        };
        window.set_window_title(&name);
    }

    fn show_chosen(&mut self, cause: Cause, window: &mut Window, cx: &mut Context<BetterLetter>) {
        if self.sending {
            return;
        }
        let list = self.list.read(cx);
        let (chosen, place) = (list.chosen(cx), list.place().clone());
        self.reader.update(cx, |reader, cx| {
            if !reader.is_held(&chosen, cause) {
                reader.show(chosen, place, window, cx);
            }
        });
        if self.only.is_some() {
            self.name_window(window, cx);
        }
    }

    /// Whether the conversation stands beside the list or under it.
    fn reads_here(&self, cx: &App) -> bool {
        self.only.is_some() || cx.global::<Settings>().layout != Layout::Hidden
    }

    fn open_chosen(&mut self, window: &mut Window, cx: &mut Context<BetterLetter>) {
        if self.sending {
            return self.outbox.update(cx, |outbox, cx| outbox.edit_shown(cx));
        }
        match self.reader.read(cx).draft_alone() {
            Some(draft) if self.reads_here(cx) => self.reader.update(cx, |reader, cx| reader.edit(draft, window, cx)),
            Some(draft) => match self.post.read(cx).engine.store().draft_of(draft) {
                Ok(Some(own)) => open_composer(own.draft, Vec::new(), cx),
                Ok(None) => self.open_windows(window, cx),
                Err(error) => self.fail(&error, window, cx),
            },
            // Enter goes on to the conversation that is here already; a double click gives it a window.
            None if self.reads_here(cx) && window.last_input_was_keyboard() => self.reader.focus_handle(cx).focus(window, cx),
            None => self.open_windows(window, cx),
        }
    }

    /// Opens the chosen conversations in windows of their own.
    fn open_windows(&mut self, window: &mut Window, cx: &mut Context<BetterLetter>) {
        self.ask(Asking::Window, self.chosen(cx), window, cx);
    }

    pub fn focus_list(&self, window: &mut Window, cx: &mut Context<BetterLetter>) {
        if let Some(form) = &self.welcome {
            form.focus_handle(cx).focus(window, cx);
        } else if self.only.is_some() {
            self.reader.focus_handle(cx).focus(window, cx);
        } else if self.sending {
            self.outbox.focus_handle(cx).focus(window, cx);
        } else {
            self.list.update(cx, |list, cx| list.focus(window, cx));
        }
    }

    /// F6 walks the panes: the sidebar, the list, the conversation, the composer in it.
    fn focus_pane(&mut self, by: isize, window: &mut Window, cx: &mut Context<BetterLetter>) {
        let mut panes = Vec::new();
        if self.only.is_none() {
            if self.drawer || (cx.global::<Settings>().sidebar && !self.is_narrow(window, cx)) {
                panes.push(self.sidebar.focus_handle(cx));
            }
            panes.push(if self.sending { self.outbox.focus_handle(cx) } else { self.list.focus_handle(cx) });
        }
        if self.reads_here(cx) {
            panes.push(self.reader.focus_handle(cx));
            panes.extend(self.reader.read(cx).composer().map(|composer| composer.focus_handle(cx)));
        }
        // The composer is inside the reader, so the innermost pane is where the keyboard is.
        let now = panes.iter().rposition(|pane| pane.contains_focused(window, cx)).unwrap_or(0) as isize;
        let next = &panes[(now + by).rem_euclid(panes.len() as isize) as usize];
        next.focus(window, cx);
        if self.drawer && *next != self.sidebar.focus_handle(cx) {
            self.drawer = false;
            cx.notify();
        }
    }

    fn check_mail(&mut self, cx: &mut Context<BetterLetter>) {
        self.checked = Instant::now();
        post::check_mail(None, cx);
        cx.notify();
    }

    /// Shows the row of a place in the sidebar.
    pub fn reveal(&mut self, place: Place, cx: &mut Context<BetterLetter>) {
        self.sidebar.update(cx, |sidebar, cx| sidebar.reveal(place, cx));
    }

    /// The account the open mailbox belongs to, or else the first one.
    fn account_here(&self, cx: &App) -> Option<AccountId> {
        let post = self.post.read(cx);
        let here = match self.list.read(cx).place() {
            Place::Folder(id) => post.folder(*id).map(|folder| folder.account),
            _ => None,
        };
        here.or_else(|| post.accounts.first().map(|account| account.id))
    }

    // The panel over the window.

    /// Shows a panel in place of the open one. Its own key puts it away and leaves things as they were.
    fn show_palette(&mut self, make: impl FnOnce(&mut Window, &mut Context<Palette>) -> Palette + 'static, window: &mut Window, cx: &mut Context<BetterLetter>) {
        // A menu that is open goes first: it would stay under the panel, and take the keyboard back when it closes.
        if window.context_stack().iter().any(|context| context.contains("PopupMenu")) {
            window.dispatch_action(Box::new(Cancel), cx);
            return cx.defer_in(window, move |this, window, cx| this.open_palette(make, window, cx));
        }
        self.open_palette(make, window, cx);
    }

    fn open_palette(&mut self, make: impl FnOnce(&mut Window, &mut Context<Palette>) -> Palette, window: &mut Window, cx: &mut Context<BetterLetter>) {
        let open = self.palette.take().map(|(open, _)| open);
        if let Some(open) = &open {
            self.leave_palette(open, window, cx);
        }
        let palette = cx.new(|cx| make(window, cx));
        if open.is_some_and(|open| open.read(cx).id() == palette.read(cx).id()) {
            return;
        }
        self.leaving = None;
        palette.update(cx, |palette, cx| palette.focus(window, cx));
        let events = cx.subscribe_in(&palette, window, |this, palette, event: &PaletteEvent, window, cx| {
            if this.palette.take().is_none() {
                return;
            }
            this.leave_palette(palette, window, cx);
            match event {
                PaletteEvent::Closed => {}
                PaletteEvent::Run(action) => window.dispatch_action(action.boxed_clone(), cx),
                PaletteEvent::Go(place) => this.go(place.clone(), window, cx),
                PaletteEvent::Act(act, conversations) => this.act(*act, conversations.clone(), window, cx),
                PaletteEvent::OtherTime(conversations) => this.ask(Asking::Remind, conversations.clone(), window, cx),
                PaletteEvent::Search(query) => this.search(query, window, cx),
            }
        });
        self.palette = Some((palette, events));
        cx.notify();
    }

    /// The keyboard goes back to what had it before the panel: a command from it is for that.
    fn leave_palette(&mut self, palette: &Entity<Palette>, window: &mut Window, cx: &mut Context<BetterLetter>) {
        self.leaving = Some(palette.clone());
        match palette.read(cx).before().cloned() {
            Some(before) => before.focus(window, cx),
            None => self.focus_list(window, cx),
        }
        cx.notify();
    }

    // Writing.

    pub fn new_message(&mut self, window: &mut Window, cx: &mut Context<BetterLetter>) {
        let place = self.list.read(cx).place().clone();
        match self.post.read(cx).blank(Some(&place), cx) {
            Some(draft) => self.compose(draft, Vec::new(), window, cx),
            // Nothing can be written from nowhere.
            None => ui::accounts::add(cx),
        }
    }

    /// A new message with files from outside the app.
    pub fn send_files(&mut self, paths: Vec<PathBuf>, window: &mut Window, cx: &mut Context<BetterLetter>) {
        match self.post.read(cx).blank(None, cx) {
            Some(draft) => self.compose(draft, vec![Coming::Outside(paths)], window, cx),
            None => ui::accounts::add(cx),
        }
    }

    fn compose(&mut self, draft: Draft, along: Vec<Coming>, window: &mut Window, cx: &mut Context<BetterLetter>) {
        if self.only.is_some() || !self.reads_here(cx) {
            return open_composer(draft, along, cx);
        }
        self.reader.update(cx, |reader, cx| reader.compose(draft, along, true, window, cx));
        cx.notify();
    }

    /// A `mailto:` link from another app.
    pub fn open_link(&mut self, link: &str, window: &mut Window, cx: &mut Context<BetterLetter>) {
        let post = self.post.read(cx);
        let Some(account) = post.writer(None, cx) else { return ui::accounts::add(cx) };
        let Some(mut draft) = compose::mailto(link, account) else { return };
        draft.plain = cx.global::<Settings>().plain;
        post.begin(&mut draft, cx);
        self.compose(draft, Vec::new(), window, cx);
    }

    /// Says when a message leaves, and lets the user take it back until then.
    pub fn offer_to_take_back(&mut self, id: DraftId, window: &mut Window, cx: &mut Context<BetterLetter>) {
        self.post.update(cx, |post, cx| post.reload(cx));
        // With the reason, when it was tried already and the server was not there.
        let Some((at, tried)) = self.post.read(cx).sending(id).and_then(|outgoing| match outgoing.state {
            DraftState::Queued(at) => Some((at, outgoing.error.as_ref().map(in_short))),
            _ => None,
        }) else {
            return;
        };
        let left = at - oauth::now();
        let later = left > i64::from(cx.global::<Settings>().undo_send) + 1 && tried.is_none();
        let waits = match tried {
            _ if later => None,
            _ if self.post.read(cx).is_offline() => Some(tr!("toast.waits")),
            tried => tried.map(|reason| tr!("outbox.waits", reason = reason)),
        };
        if left <= 0 && waits.is_none() {
            return;
        }
        let stays = if later || waits.is_some() { TOAST } else { Duration::from_secs(left as u64) };
        let note = if let Some(waits) = waits {
            toast(waits, |_, _| Icon::new(AppIcon::WifiOff).size_4().into_any_element())
        } else if later {
            toast(tr!("toast.later", time = dates::long(at, &dates::now())), |_, _| Icon::new(AppIcon::CalendarClock).size_4().into_any_element())
        } else {
            let countdown = cx.new(|cx| Countdown::new(stays, cx));
            toast(tr!("toast.sending"), move |_, _| countdown.clone().into_any_element())
        };
        let betterletter = cx.weak_entity();
        let note = note.id1::<Leaving>(id as usize).action(move |_, _, _| {
            let betterletter = betterletter.clone();
            ui::button("take-back", Variant::Secondary, tr!("command.undo")).on_click(move |_, window, cx| {
                let _ = betterletter.update(cx, |betterletter, cx| betterletter.take_back(id, window, cx));
            })
        });
        window.push_notification(note.timeout(Some(stays)), cx);
    }

    /// Says where a message went that was put aside, and brings it back.
    fn offer_to_go_on(&mut self, id: DraftId, window: &mut Window, cx: &mut Context<BetterLetter>) {
        let betterletter = cx.weak_entity();
        let note = toast(tr!("toast.kept"), |_, _| Icon::new(AppIcon::FilePenLine).size_4().into_any_element()).id::<Kept>().action(move |_, _, _| {
            let betterletter = betterletter.clone();
            ui::button("go-on", Variant::Secondary, tr!("reader.continue_draft")).on_click(move |_, window, cx| {
                let _ = betterletter.update(cx, |betterletter, cx| betterletter.go_on(id, window, cx));
            })
        });
        window.push_notification(note.timeout(Some(TOAST)), cx);
    }

    /// Goes on with a draft, wherever it is being written.
    fn go_on(&mut self, id: DraftId, window: &mut Window, cx: &mut Context<BetterLetter>) {
        window.remove_notification::<Kept>(cx);
        if ui::composer::go_on(id, window, cx) {
            return;
        }
        match self.post.read(cx).engine.store().draft(id) {
            Ok(Some(own)) if own.state == DraftState::Editing => self.compose(own.draft, Vec::new(), window, cx),
            Ok(_) => {}
            Err(error) => self.fail(&error, window, cx),
        }
    }

    fn take_back(&mut self, id: DraftId, window: &mut Window, cx: &mut Context<BetterLetter>) {
        window.remove_notification::<Leaving>(cx);
        match self.post.read(cx).engine.cancel_send(id) {
            // The answer to an invitation is given with a button, not written.
            Ok(Some(draft)) if draft.calendar.is_some() => {}
            Ok(Some(draft)) if !self.reads_here(cx) => open_composer(draft, Vec::new(), cx),
            Ok(Some(draft)) => {
                // An answer goes on under its conversation if that is still in view.
                let whole = draft.source.is_none() || self.reader.read(cx).chosen().len() != 1;
                self.reader.update(cx, |reader, cx| reader.compose(draft, Vec::new(), whole, window, cx));
            }
            Ok(None) => window.push_notification(Notification::warning(tr!("toast.too_late")), cx),
            Err(error) => self.fail(&error, window, cx),
        }
    }

    // What is chosen.

    fn chosen(&self, cx: &App) -> Vec<Conversation> {
        if self.sending { Vec::new() } else { self.list.read(cx).chosen(cx) }
    }

    pub fn chosen_messages(&self, cx: &App) -> Vec<MessageId> {
        self.chosen(cx).into_iter().flat_map(|conversation| conversation.messages).collect()
    }
}

/// Opens a composer in a window of its own. What becomes of the message is told in the main window.
pub fn open_composer(draft: Draft, along: Vec<Coming>, cx: &mut App) {
    windows::open(tr!("compose.title"), size(px(760.), px(640.)), cx, move |window, cx| {
        cx.new(|cx| {
            ComposerWindow::new(draft, along, window, cx, |event, cx| {
                if let ComposerEvent::Sent(id) = event {
                    let id = *id;
                    windows::with_main(cx, move |betterletter, window, cx| betterletter.offer_to_take_back(id, window, cx));
                }
            })
        })
    });
}
