//! The messages on their way out: those that wait for their time or for the network, and those the server did not take.
//! The chosen one stands beside them the way it will arrive.

use std::sync::Arc;

use betterletter_core::{Address, Draft, DraftId, DraftState, Error, Kind, Outgoing, oauth};
use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _, StyledExt as _, TitleBar, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::errors::{explain, in_short};
use crate::post::{Post, set_offline};
use crate::settings::Settings;
use crate::ui::composer::letter;
use crate::ui::icons::AppIcon;
use crate::ui::motion::{self, Reveal};
use crate::ui::{self, BAR, EmptyState, Submenu as _, TEXT, Tone, Variant, when};
use crate::{dates, files, tr};

/// Text wider than this is hard to follow from line to line.
const COLUMN: Pixels = px(840.);

pub enum OutboxEvent {
    /// Taken back, to be written on.
    Edit(Box<Draft>),
    /// Leaves at another time, or not at all: what was said of it before is no longer so.
    Changed,
    Failed(Error),
}

pub struct Outbox {
    post: Entity<Post>,
    focus: FocusHandle,
    /// The message beside the list; the first one until the user chooses.
    chosen: Option<DraftId>,
    _news: Subscription,
}

impl EventEmitter<OutboxEvent> for Outbox {}

impl Focusable for Outbox {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// Until when a message only waits for the user to change their mind: it is as good as gone.
fn soon(cx: &App) -> i64 {
    oauth::now() + i64::from(cx.global::<Settings>().undo_send) + 1
}

/// Whether a message would be gone if the user were online.
fn needs_network(outgoing: &Outgoing, cx: &App) -> bool {
    Post::of(cx).read(cx).is_offline() && matches!(outgoing.state, DraftState::Queued(at) if at <= soon(cx) || outgoing.error.is_some())
}

/// Why a message is still here, in words, with an icon.
fn state(outgoing: &Outgoing, cx: &App) -> (Icon, SharedString, Tone) {
    let soon = soon(cx);
    match (&outgoing.state, &outgoing.error) {
        _ if needs_network(outgoing, cx) => (AppIcon::WifiOff.into(), tr!("toast.waits"), Tone::Neutral),
        (DraftState::Queued(at), None) if *at <= soon => (AppIcon::Send.into(), tr!("outbox.sending"), Tone::Neutral),
        (DraftState::Failed, error) => (IconName::TriangleAlert.into(), error.as_ref().map(explain).unwrap_or_default().into(), Tone::Danger),
        (DraftState::Queued(_), Some(error)) => (AppIcon::WifiOff.into(), tr!("outbox.waits", reason = in_short(error)), Tone::Warning),
        (DraftState::Queued(at), None) => (AppIcon::Clock.into(), tr!("outbox.at", time = dates::long(*at, &dates::now())), Tone::Neutral),
        _ => (AppIcon::Send.into(), tr!("outbox.sending"), Tone::Neutral),
    }
}

fn subject(draft: &Draft) -> SharedString {
    if draft.subject.is_empty() { tr!("list.no_subject") } else { draft.subject.clone().into() }
}

impl Outbox {
    pub fn new(cx: &mut Context<Outbox>) -> Outbox {
        let post = Post::of(cx);
        let news = cx.observe(&post, |_, _, cx| cx.notify());
        Outbox { post, focus: cx.focus_handle(), chosen: None, _news: news }
    }

    fn waiting<'a>(&self, cx: &'a App) -> &'a [Arc<Outgoing>] {
        &self.post.read(cx).outbox
    }

    /// The message shown: the chosen one, or the next to leave.
    fn shown<'a>(&self, cx: &'a App) -> Option<&'a Outgoing> {
        let waiting = self.waiting(cx);
        waiting.iter().find(|outgoing| Some(outgoing.draft.id) == self.chosen).or_else(|| waiting.first()).map(Arc::as_ref)
    }

    fn shown_id(&self, cx: &App) -> Option<DraftId> {
        self.shown(cx).map(|outgoing| outgoing.draft.id)
    }

    pub fn choose(&mut self, id: DraftId, cx: &mut Context<Outbox>) {
        self.chosen = Some(id);
        cx.notify();
    }

    /// The next message of the list, or the one before.
    pub fn step(&mut self, by: isize, cx: &mut Context<Outbox>) {
        let waiting = self.waiting(cx);
        let now = waiting.iter().position(|outgoing| Some(outgoing.draft.id) == self.shown_id(cx)).unwrap_or(0);
        if let Some(next) = now.checked_add_signed(by).and_then(|at| waiting.get(at)) {
            self.chosen = Some(next.draft.id);
            cx.notify();
        }
    }

    // What can be done to a message that has not left.

    /// Whether the user wrote it: the answer to an invitation is given with a button.
    fn is_written(&self, id: DraftId, cx: &App) -> bool {
        self.post.read(cx).sending(id).is_some_and(|outgoing| outgoing.draft.calendar.is_none())
    }

    fn edit(&mut self, id: DraftId, cx: &mut Context<Outbox>) {
        if !self.is_written(id, cx) {
            return;
        }
        match self.post.read(cx).engine.cancel_send(id) {
            Ok(Some(draft)) => cx.emit(OutboxEvent::Edit(Box::new(draft))),
            // It left a moment ago; the news of that takes the line away.
            Ok(None) => cx.notify(),
            Err(error) => cx.emit(OutboxEvent::Failed(error)),
        }
    }

    pub fn edit_shown(&mut self, cx: &mut Context<Outbox>) {
        if let Some(id) = self.shown_id(cx) {
            self.edit(id, cx);
        }
    }

    /// Lets it leave at another time.
    fn send_at(&mut self, id: DraftId, at: i64, cx: &mut Context<Outbox>) {
        let post = self.post.read(cx);
        let Some(mut draft) = post.sending(id).filter(|outgoing| outgoing.state != DraftState::Sending).map(|outgoing| outgoing.draft.clone()) else { return };
        match post.engine.send(&mut draft, at) {
            Ok(()) => cx.emit(OutboxEvent::Changed),
            Err(error) => cx.emit(OutboxEvent::Failed(error)),
        }
    }

    fn send_now(&mut self, id: DraftId, cx: &mut Context<Outbox>) {
        self.send_at(id, oauth::now(), cx);
    }

    fn ask_when(&mut self, id: DraftId, window: &mut Window, cx: &mut Context<Outbox>) {
        let outbox = cx.weak_entity();
        when::ask(tr!("compose.send_when"), tr!("compose.schedule"), window, cx, move |at, _, cx| drop(outbox.update(cx, |outbox, cx| outbox.send_at(id, at, cx))));
    }

    /// Throws a message away once the user said yes: nothing brings it back.
    fn delete(&mut self, id: DraftId, window: &mut Window, cx: &mut Context<Outbox>) {
        let outbox = cx.weak_entity();
        ui::ask(tr!("outbox.delete_title"), tr!("outbox.delete_description"), tr!("outbox.delete"), true, window, cx, move |_, cx| {
            let _ = outbox.update(cx, |outbox, cx| {
                let engine = outbox.post.read(cx).engine.clone();
                let gone = engine.cancel_send(id).and_then(|draft| draft.map_or(Ok(()), |draft| engine.discard_draft(&draft)));
                match gone {
                    Ok(()) => cx.emit(OutboxEvent::Changed),
                    Err(error) => cx.emit(OutboxEvent::Failed(error)),
                }
            });
        });
    }

    pub fn delete_shown(&mut self, window: &mut Window, cx: &mut Context<Outbox>) {
        if let Some(id) = self.shown(cx).filter(|outgoing| outgoing.state != DraftState::Sending).map(|outgoing| outgoing.draft.id) {
            self.delete(id, window, cx);
        }
    }

    // The menus.

    /// The times it could leave at instead.
    fn times(outbox: &WeakEntity<Outbox>, id: DraftId, mut menu: PopupMenu) -> PopupMenu {
        let now = dates::now();
        for (name, at) in dates::later(&now) {
            let outbox = outbox.clone();
            menu = menu.item(ui::timed(name, dates::long(at, &now).into()).on_click(move |_, _, cx| drop(outbox.update(cx, |outbox, cx| outbox.send_at(id, at, cx)))));
        }
        let outbox = outbox.clone();
        menu.separator()
            .item(PopupMenuItem::new(tr!("later.other")).icon(ui::in_menu(AppIcon::CalendarClock)).on_click(move |_, window, cx| drop(outbox.update(cx, |outbox, cx| outbox.ask_when(id, window, cx)))))
    }

    fn menu(outbox: WeakEntity<Outbox>, id: DraftId, menu: PopupMenu, window: &mut Window, cx: &mut Context<PopupMenu>) -> PopupMenu {
        let item = |label: SharedString, icon: Icon, run: fn(&mut Outbox, DraftId, &mut Window, &mut Context<Outbox>)| {
            let outbox = outbox.clone();
            PopupMenuItem::new(label).icon(ui::in_menu(icon)).on_click(move |_, window, cx| drop(outbox.update(cx, |outbox, cx| run(outbox, id, window, cx))))
        };
        let whose = outbox.clone();
        let written = outbox.upgrade().is_some_and(|outbox| outbox.read(cx).is_written(id, cx));
        menu.min_w(px(200.))
            .item(item(tr!("outbox.send_now"), AppIcon::Send.into(), |this, id, _, cx| this.send_now(id, cx)))
            .inner(AppIcon::Clock, tr!("outbox.change_time"), window, cx, move |menu, _, _| Outbox::times(&whose, id, menu))
            .when(written, |menu| menu.item(item(tr!("outbox.edit"), AppIcon::Pencil.into(), |this, id, _, cx| this.edit(id, cx))))
            .separator()
            .item(item(tr!("outbox.delete_ask"), AppIcon::Trash.into(), |this, id, window, cx| this.delete(id, window, cx)).danger())
    }

    // The list.

    pub fn render_bar(&self, left: Pixels, cx: &App) -> TitleBar {
        let count = self.waiting(cx).len();
        TitleBar::new().window_controls(false).h(BAR).pr_2().border_0().bg(cx.theme().background).pl(left).child(
            h_flex()
                .flex_1()
                .min_w_0()
                .gap_2()
                .child(div().min_w_0().truncate().text_size(TEXT).font_semibold().child(tr!("place.outbox")))
                .when(count > 0, |title| title.child(div().flex_none().text_xs().text_color(cx.theme().muted_foreground).child(tr!("outbox.waiting", count = count)))),
        )
    }

    /// A message as a line of the mail lists: who gets it, when it leaves, the subject, and what keeps it.
    fn render_line(&self, outgoing: &Outgoing, chosen: bool, cx: &mut Context<Outbox>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let (id, muted) = (outgoing.draft.id, theme.muted_foreground);
        let to = outgoing.draft.recipients().iter().map(|address| address.short().to_string()).collect::<Vec<_>>().join(", ");
        let (icon, text, tone) = state(outgoing, cx);
        let color = match tone {
            Tone::Danger => theme.danger,
            Tone::Warning => theme.warning,
            _ => muted,
        };
        let account = self.post.read(cx).account(outgoing.draft.account).filter(|_| self.post.read(cx).accounts.len() > 1).map(crate::post::account_name);
        let account = account.map(|name| div().flex_none().max_w(px(110.)).truncate().px_1p5().rounded_sm().bg(theme.muted).text_size(px(11.)).line_height(px(15.)).text_color(muted).child(name));
        let (current, hover) = (theme.foreground.opacity(if theme.is_dark() { 0.1 } else { 0.07 }), theme.foreground.opacity(if theme.is_dark() { 0.05 } else { 0.035 }));
        let leaving = outgoing.state == DraftState::Sending;
        let clip = outgoing.draft.files.iter().any(|file| file.cid.is_none()).then(|| Icon::new(AppIcon::Paperclip).size_3p5().flex_none().text_color(muted));
        let outbox = cx.weak_entity();
        let block = v_flex()
            .id(("outgoing", id as u64))
            .test_support()
            .role(Role::ListItem)
            .aria_label(format!("{to}. {}. {text}", subject(&outgoing.draft)))
            .aria_selected(chosen)
            .w_full()
            .gap_0p5()
            .pl(px(26.))
            .pr_3()
            .py_2()
            .rounded(theme.radius)
            .when(chosen, |this| this.bg(current))
            .when(!chosen, |this| this.hover(|this| this.bg(hover)))
            .child(h_flex().h(px(20.)).gap_1p5().text_size(px(14.)).child(div().flex_1().min_w_0().truncate().child(to)).children(clip))
            .child(div().h(px(18.)).truncate().text_size(TEXT).text_color(theme.secondary_foreground).child(subject(&outgoing.draft)))
            .child(
                h_flex()
                    .items_start()
                    .gap_1p5()
                    .text_xs()
                    .line_height(px(18.))
                    .text_color(color)
                    .child(if leaving { Spinner::new().xsmall().into_any_element() } else { icon.size_3p5().flex_none().mt(px(2.)).into_any_element() })
                    .child(div().flex_1().min_w_0().line_clamp(2).child(text))
                    .children(account),
            )
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                this.chosen = Some(id);
                this.focus.focus(window, cx);
                if event.click_count() == 2 {
                    this.edit(id, cx);
                }
                cx.notify();
            }));
        let line = div().px_1p5().py_px();
        if leaving { line.child(block) } else { line.child(block.context_menu(move |menu, window, cx| Outbox::menu(outbox.clone(), id, menu, window, cx))) }
    }

    // The message.

    /// What can be done to the message shown.
    pub fn render_letter_bar(&self, cx: &mut Context<Outbox>) -> TitleBar {
        let shown = self.shown(cx).filter(|outgoing| outgoing.state != DraftState::Sending);
        let (id, waits) = (shown.map(|outgoing| outgoing.draft.id), shown.is_some_and(|outgoing| needs_network(outgoing, cx)));
        let bar = TitleBar::new().h(BAR).pl_3().pr(ui::bar_end(cx)).border_0().bg(cx.theme().background);
        let Some(id) = id else { return bar };
        let edit = self
            .is_written(id, cx)
            .then(|| ui::button("outbox-edit", Variant::Ghost, tr!("outbox.edit")).h(px(28.)).icon(AppIcon::Pencil).on_click(cx.listener(move |this, _, _, cx| this.edit(id, cx))));
        let button = |name: &'static str, icon: Icon, label: SharedString| ui::icon_button(name, Variant::Ghost, IconName::Ellipsis, label).icon(icon);
        let outbox = cx.weak_entity();
        bar.child(h_flex().flex_1().child(button("outbox-delete", AppIcon::Trash.into(), tr!("outbox.delete_ask")).on_click(cx.listener(move |this, _, window, cx| this.delete(id, window, cx)))))
            .child(
                h_flex()
                    .flex_none()
                    .gap_1p5()
                    .children(edit)
                    .child(
                        ui::button("outbox-time", Variant::Secondary, tr!("outbox.change_time"))
                            .h(px(28.))
                            .icon(AppIcon::Clock)
                            .dropdown_caret(true)
                            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| Outbox::times(&outbox, id, menu)),
                    )
                    .child(if waits {
                        ui::button("outbox-online", Variant::Primary, tr!("status.go_online")).h(px(28.)).on_click(|_, _, cx| set_offline(false, cx))
                    } else {
                        ui::button("outbox-now", Variant::Primary, tr!("outbox.send_now")).h(px(28.)).on_click(cx.listener(move |this, _, _, cx| this.send_now(id, cx)))
                    }),
            )
    }

    /// The message shown, the way it will arrive.
    pub fn render_letter(&self, cx: &App) -> AnyElement {
        let Some(outgoing) = self.shown(cx) else { return div().into_any_element() };
        let (theme, draft) = (cx.theme(), &outgoing.draft);
        let muted = theme.muted_foreground;
        let (icon, text, tone) = state(outgoing, cx);
        let state = if outgoing.state == DraftState::Sending { Spinner::new().small().into_any_element() } else { icon.size_4().into_any_element() };
        let person = |address: &Address| if address.name.is_empty() { address.email.clone() } else { format!("{} <{}>", address.name, address.email) };
        let line = |name: SharedString, addresses: &[Address]| {
            let names = addresses.iter().map(person).collect::<Vec<_>>().join(", ");
            h_flex().items_start().gap_2().line_height(px(20.)).child(div().flex_none().w(px(92.)).text_color(muted).child(name)).child(div().flex_1().min_w_0().child(names))
        };
        let lists: [(&'static str, &[Address]); 5] =
            [("reader.from", std::slice::from_ref(&draft.from)), ("reader.reply_to", &draft.reply_to), ("compose.to", &draft.to), ("compose.cc", &draft.cc), ("compose.bcc", &draft.bcc)];
        let head = v_flex()
            .w_full()
            .px_4()
            .py_3()
            .gap_0p5()
            .text_xs()
            .border_b_1()
            .border_color(theme.border)
            .children(lists.into_iter().filter(|(_, addresses)| !addresses.is_empty()).map(|(name, addresses)| line(tr!(name), addresses)));
        // What is sent on as it is stands in the conversation it came with.
        let body = if draft.kind == Kind::Redirect {
            div().text_size(TEXT).text_color(muted).child(tr!("compose.redirect_note")).into_any_element()
        } else {
            letter(draft, &draft.text, draft.plain, cx).into_any_element()
        };
        let along: Vec<AnyElement> = draft
            .files
            .iter()
            .filter(|file| file.cid.is_none())
            .enumerate()
            .map(|(at, file)| {
                let path = file.path.clone();
                ui::chip(file, cx)
                    .pr_3()
                    .id(("outbox-file", at))
                    .cursor_pointer()
                    .hover(|this| this.bg(theme.muted))
                    .child(div().flex_none().text_color(muted).child(files::size_text(file.size)))
                    .on_click(move |_, _, cx| files::open(&path, cx))
                    .into_any_element()
            })
            .collect();
        let card = ui::card(cx)
            .w_full()
            .overflow_hidden()
            .child(head)
            .child(div().px_4().pt_4().pb_3().child(body))
            .when(!along.is_empty(), |this| this.child(h_flex().flex_wrap().gap_1p5().px_4().pb_4().children(along)));
        let column = v_flex()
            .w_full()
            .max_w(COLUMN)
            .mx_auto()
            .px_4()
            .pt_2()
            .pb_4()
            .gap_3()
            .child(div().px_1().font_family(ui::DISPLAY_FONT).text_size(px(20.)).line_height(relative(1.25)).font_medium().child(subject(draft)))
            .child(ui::Alert::new("outbox-state", tone, text).icon(state))
            .child(card);
        // Another message starts at its top.
        div().id(("letter", draft.id as u64)).test_support().size_full().overflow_y_scroll().child(column).into_any_element()
    }
}

impl Render for Outbox {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Outbox>) -> impl IntoElement {
        let shown = self.shown_id(cx);
        let waiting = self.waiting(cx).iter().map(|outgoing| (("line", outgoing.draft.id as u64).into(), outgoing.clone())).collect();
        let lines: Vec<Reveal> = motion::kept("lines", waiting, window, cx)
            .into_iter()
            .map(|line| {
                let look = self.render_line(&line.thing, Some(line.thing.draft.id) == shown, cx);
                line.show(Axis::Vertical, look)
            })
            .collect();
        let body = if lines.is_empty() {
            let empty = div().child(EmptyState::new("outbox-empty", IconName::CircleCheck, tr!("outbox.empty")).description(tr!("outbox.empty_hint")));
            v_flex().size_full().pt(px(72.)).items_center().child(ui::appear("nothing", empty, cx)).into_any_element()
        } else {
            v_flex().id("outbox-lines").role(Role::List).size_full().overflow_y_scroll().children(lines).into_any_element()
        };
        div()
            .id("outbox")
            .size_full()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                match event.keystroke.key.as_str() {
                    "down" if !event.keystroke.modifiers.modified() => this.step(1, cx),
                    "up" if !event.keystroke.modifiers.modified() => this.step(-1, cx),
                    "enter" if !event.keystroke.modifiers.modified() => this.edit_shown(cx),
                    _ => return,
                }
                cx.stop_propagation();
            }))
            .child(body)
    }
}
