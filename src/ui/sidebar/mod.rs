//! The places mail can be in: those of every account together, the user's favourites and smart mailboxes, then each
//! account with its folders. A conversation dropped on one goes there.

mod drag;
mod menus;
mod new_folder;
mod rows;

pub use menus::toggle_favourite;
pub use new_folder::{Location, open as new_folder};
pub use rows::{icon_of, nested, spot};

use std::collections::{HashMap, HashSet};
use std::time::Instant;

use betterletter_core::engine::{Status, TaskKind};
use betterletter_core::{AccountId, Conversation, Error, FolderId, Place, SmartId};
use gpui_kit::base::actions::{Confirm, SelectDown, SelectFirst, SelectLast, SelectUp};
use gpui_kit::base::{ElementExt as _, ObservedElement, TestSupportExt as _};
use gpui_kit::component::button::Button;
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenu};
use gpui_kit::component::progress::Progress;
use gpui_kit::component::scroll::Scrollbar;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::acts::Act;
use crate::crash::{self, Crash};
use crate::errors::explain;
use crate::post::{Post, set_offline};
use crate::settings::{self, Settings};
use crate::tr;
use crate::ui::icons::AppIcon;
use crate::ui::mail_list::Dragging;
use crate::ui::motion::{self, Reveal};
use crate::ui::{self, CONTROL, Ghost, Variant};
use crate::update::{self, Stage, Updates};

use drag::Drag;
use rows::{Fold, Heading, Key, Row, Spot, taken_in};

/// How far the folders inside a folder move right.
const INDENT: f32 = 14.;

pub enum SidebarEvent {
    Open(Place),
    Outbox,
    /// Conversations were dropped on a place.
    Drop(Act, Vec<Conversation>),
    /// The user wants to look after an account that cannot sign in.
    Fix(AccountId),
    /// The settings of an account.
    Account(AccountId),
    /// How much room its mailbox has, and what is in it.
    Info(AccountId),
    /// A smart mailbox to look at, or a new one.
    Smart(Option<SmartId>),
    /// The user picks where the mail of a folder is saved.
    Export(FolderId),
    /// Everything there counts as read.
    ReadAll(Place),
    /// Something the user asked for did not work.
    Failed(Error),
}

pub struct Sidebar {
    post: Entity<Post>,
    rows: Vec<Row>,
    /// Those that are no longer among them, for as long as they are seen leaving.
    gone: Vec<Row>,
    /// What the list shows; None while it shows the outbox.
    current: Option<Place>,
    focus: FocusHandle,
    scroll: ScrollHandle,
    seek: Option<Seek>,
    drag: Option<Drag>,
    /// The row a menu is open for.
    pointed: Option<Key>,
    _subscriptions: Vec<Subscription>,
}

/// A place whose row should be seen, and from where the list set out to it. The row may still be on its way here.
struct Seek {
    place: Place,
    from: Pixels,
    since: Option<Instant>,
}

/// A mailbox, an account or a smart mailbox on its way to another place in the sidebar.
pub struct Moved {
    row: Row,
}

impl EventEmitter<SidebarEvent> for Sidebar {}

impl Focusable for Sidebar {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Sidebar {
    pub fn new(cx: &mut Context<Sidebar>) -> Sidebar {
        let post = Post::of(cx);
        let subscriptions = vec![
            cx.observe(&post, |this, _, cx| this.rebuild(cx)),
            // Folding, favourites and the language are settings.
            cx.observe_global::<Settings>(|this, cx| this.rebuild(cx)),
            cx.observe(&Updates::of(cx), |_, _, cx| cx.notify()),
            cx.observe_global::<Crash>(|_, cx| cx.notify()),
        ];
        let mut sidebar = Sidebar {
            post,
            rows: Vec::new(),
            gone: Vec::new(),
            current: None,
            focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            seek: None,
            drag: None,
            pointed: None,
            _subscriptions: subscriptions,
        };
        sidebar.rebuild(cx);
        sidebar
    }

    pub fn set_current(&mut self, current: Option<Place>, cx: &mut Context<Sidebar>) {
        if self.current != current {
            if let Some(place) = &current {
                self.reveal(place.clone(), cx);
            }
            self.current = current;
            cx.notify();
        }
    }

    /// Scrolls to the row of a place unless it is seen already.
    pub fn reveal(&mut self, place: Place, cx: &mut Context<Sidebar>) {
        self.seek = Some(Seek { place, from: self.scroll.offset().y, since: None });
        cx.notify();
    }

    /// Takes the list as far on its way to a row as it is by now.
    fn go_on(&mut self, window: &mut Window, cx: &mut Context<Sidebar>) {
        let Some(seek) = &mut self.seek else { return };
        let Some(at) = self.rows.iter().position(|row| row.place() == Some(&seek.place)) else { return };
        let (from, since) = (seek.from, *seek.since.get_or_insert_with(|| cx.background_executor().now()));
        let part = motion::come(since, cx.theme().motion_tokens().duration_slow, window, cx);
        self.scroll.set_offset(point(self.scroll.offset().x, from + (self.offset_for(at, from) - from) * part));
        if part >= 1. {
            self.seek = None;
        }
    }

    fn rebuild(&mut self, cx: &mut Context<Sidebar>) {
        let rows = rows::rows(self.post.read(cx), cx);
        let here: HashSet<Key> = rows.iter().map(Row::key).collect();
        self.gone.extend(std::mem::replace(&mut self.rows, rows));
        self.gone.retain(|row| !here.contains(&row.key()));
        // A deleted folder leaves nothing to show.
        if self.current.as_ref().is_some_and(|place| !matches!(place, Place::Search { .. }) && !self.post.read(cx).has(place)) {
            cx.emit(SidebarEvent::Open(Place::Role(betterletter_core::Role::Inbox)));
        }
        cx.notify();
    }

    /// Opens the place `by` rows further, skipping what cannot be opened; from the ends it does not go on.
    fn step(&mut self, by: isize, cx: &mut Context<Sidebar>) {
        let places: Vec<(usize, &Place)> = self.rows.iter().enumerate().filter_map(|(at, row)| Some((at, row.place()?))).collect();
        let now = places.iter().position(|(_, place)| Some(*place) == self.current.as_ref()).unwrap_or(0);
        let next = now.saturating_add_signed(by).min(places.len().saturating_sub(1));
        if let Some((at, place)) = places.get(next) {
            self.bring_into_view(*at);
            cx.emit(SidebarEvent::Open((*place).clone()));
        }
    }

    /// The nearest place to `from` the list can be scrolled to so that a row shows.
    fn offset_for(&self, at: usize, from: Pixels) -> Pixels {
        let top = CONTROL * at as f32;
        from.min(self.scroll.bounds().size.height - top - CONTROL).max(-top)
    }

    fn bring_into_view(&self, at: usize) {
        let offset = self.scroll.offset();
        self.scroll.set_offset(point(offset.x, self.offset_for(at, offset.y)));
    }

    /// Folds or unfolds the row of the open place, as the arrow keys do in a tree.
    fn fold_current(&mut self, folded: bool, cx: &mut Context<Sidebar>) {
        let fold = self.rows.iter().find_map(|row| match row {
            Row::Spot(spot) if Some(&spot.place) == self.current.as_ref() => spot.fold.clone(),
            _ => None,
        });
        if let Some(fold) = fold.filter(|fold| fold.folded != folded) {
            settings::change(cx, |settings| settings.fold(&fold.key, fold.starts));
        }
    }

    fn report(&self, done: Result<(), Error>, cx: &mut Context<Sidebar>) {
        if let Err(error) = done {
            cx.emit(SidebarEvent::Failed(error));
        }
    }

    /// A click opens a place; with ⌘ held a folder joins or leaves those already open.
    fn click(&mut self, place: Place, together: bool, window: &mut Window, cx: &mut Context<Sidebar>) {
        self.focus.focus(window, cx);
        let post = self.post.read(cx);
        let folders = |place: &Place| post.folders_in(place).into_iter().map(|folder| folder.id).collect::<Vec<_>>();
        if let Some(open) = self.current.as_ref().filter(|open| together && **open != place) {
            let (mut open, clicked) = (folders(open), folders(&place));
            if !open.is_empty() && !clicked.is_empty() {
                if clicked.iter().all(|folder| open.contains(folder)) {
                    open.retain(|folder| !clicked.contains(folder));
                } else {
                    open.extend(clicked.into_iter().filter(|folder| !open.contains(folder)).collect::<Vec<_>>());
                }
                let place = match open.as_slice() {
                    [one] => Place::Folder(*one),
                    _ => Place::Several(open),
                };
                return cx.emit(SidebarEvent::Open(place));
            }
        }
        cx.emit(SidebarEvent::Open(place));
    }

    // What it looks like.

    /// The rows in view, each where it is by now while some of them come or go.
    fn render_rows(&mut self, window: &mut Window, cx: &mut Context<Sidebar>) -> impl IntoElement + use<> {
        self.pull(window, cx);
        let places = motion::places("rows", self.rows.iter().map(Row::key).collect(), window, cx);
        let leaving: HashSet<&Key> = places.iter().filter(|place| !place.here).map(|place| &place.key).collect();
        self.gone.retain(|row| leaving.contains(&row.key()));
        let (strips, whole) = motion::strips(&places, CONTROL);
        let line = self.line().map(|(over, depth)| {
            let top = over.and_then(|key| places.iter().position(|place| place.key == *key)).map_or(whole, |at| strips[at].0);
            div().absolute().top(top - px(1.)).left(px(18. + INDENT * depth as f32)).right(px(12.)).h(px(2.)).rounded_full().bg(cx.theme().drag_border)
        });
        let known: HashMap<Key, &Row> = self.gone.iter().chain(&self.rows).map(|row| (row.key(), row)).collect();
        // The window of the list as the last frame had it, and a few rows more for what changed since.
        let view = Some(self.scroll.bounds().size.height).filter(|view| *view > px(0.)).unwrap_or(window.viewport_size().height);
        let seen = (-self.scroll.offset().y - CONTROL * 4., -self.scroll.offset().y + view + CONTROL * 4.);
        let marked = self.focus.is_focused(window) && window.last_input_was_keyboard();
        let mut rows = Vec::new();
        for (place, (top, height)) in places.iter().zip(strips) {
            let Some(row) = known.get(&place.key).filter(|_| height > px(0.) && top < seen.1 && top + height > seen.0) else { continue };
            let row = self.render_row(row, &place.key, marked, cx);
            let row = div().id(&place.key).absolute().left_0().w_full().px_2().top(top).h(height).overflow_hidden().opacity(place.shown).child(row);
            // What leaves is a picture of what was there.
            rows.push(row.when(!place.here, |row| row.child(div().absolute().inset_0().occlude())));
        }
        self.follow_drags(div().id("places"), cx)
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .on_prepaint(move |bounds, window, _| {
                if bounds.size.height > view {
                    window.request_animation_frame();
                }
            })
            .child(div().relative().w_full().h(whole).children(rows).children(line))
    }

    fn render_row(&self, row: &Row, key: &Key, marked: bool, cx: &mut Context<Sidebar>) -> AnyElement {
        match row {
            Row::Spot(spot) => self.render_spot(row, spot, key, marked, cx),
            Row::Outbox { count, stuck } => {
                let current = self.current.is_none();
                let theme = cx.theme();
                self.shape(key, current, marked, 0, cx)
                    .pl(px(10.))
                    .child(Icon::new(AppIcon::MailClock).size_4())
                    .child(div().flex_1().min_w_0().truncate().child(tr!("place.outbox")))
                    .when(*stuck, |this| this.child(Icon::new(IconName::TriangleAlert).size_3p5().text_color(theme.warning)))
                    .child(div().flex_none().text_xs().child(count.to_string()))
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(SidebarEvent::Outbox)))
                    .into_any_element()
            }
            Row::Heading(heading) => self.render_heading(row, heading, key, cx),
        }
    }

    /// A row's frame: @rokartur/ui's chat sidebar, the foreground at 7% when current and 4.5% on hover (8% and 5% in dark).
    /// With the keyboard in the sidebar the current one stands out more.
    fn shape(&self, key: &Key, current: bool, marked: bool, depth: usize, cx: &App) -> ObservedElement<Stateful<Div>> {
        let theme = cx.theme();
        let dark = theme.is_dark();
        let tone = match (marked, dark) {
            (true, true) => 0.16,
            (true, false) => 0.13,
            (false, true) => 0.08,
            (false, false) => 0.07,
        };
        h_flex()
            .id(key)
            .test_support()
            .role(gpui_kit::Role::TreeItem)
            .aria_selected(current)
            .group("row")
            .relative()
            .w_full()
            .h(CONTROL)
            .gap_2()
            .pl(px(10. + INDENT * depth as f32))
            .pr_2p5()
            .rounded(theme.radius)
            .text_size(ui::TEXT)
            .text_color(if current { theme.foreground } else { theme.secondary_foreground })
            .when(current, |this| this.bg(theme.foreground.opacity(tone)).font_medium())
            .when(!current, |this| this.hover(|this| this.bg(theme.foreground.opacity(if dark { 0.05 } else { 0.045 }))))
            .when(self.aims_into(key), |this| this.bg(theme.foreground.opacity(0.12)))
            .children((!current).then(|| self.ring(key, cx)).flatten())
    }

    /// The outline of the row a menu is open for.
    fn ring(&self, key: &Key, cx: &App) -> Option<Div> {
        (self.pointed.as_ref() == Some(key)).then(|| div().absolute().inset_0().rounded(cx.theme().radius).border_1().border_color(cx.theme().ring))
    }

    /// Outlines the row for as long as the menu that is being built is open.
    fn point_at(sidebar: &Entity<Sidebar>, key: &Key, window: &mut Window, cx: &mut Context<PopupMenu>) {
        let point = |sidebar: &mut Sidebar, key: Option<Key>, cx: &mut Context<Sidebar>| {
            sidebar.pointed = key;
            cx.notify();
        };
        let (sidebar, key) = (sidebar.clone(), key.clone());
        sidebar.update(cx, |sidebar, cx| point(sidebar, Some(key.clone()), cx));
        ui::once_closed(window, cx, move |cx| {
            sidebar.update(cx, |sidebar, cx| {
                if sidebar.pointed.as_ref() == Some(&key) {
                    point(sidebar, None, cx);
                }
            });
        });
    }

    fn render_spot(&self, own: &Row, spot: &Spot, key: &Key, marked: bool, cx: &mut Context<Sidebar>) -> AnyElement {
        let current = match &self.current {
            Some(Place::Several(folders)) => matches!(&spot.place, Place::Folder(id) if folders.contains(id)),
            current => current.as_ref() == Some(&spot.place),
        };
        let theme = cx.theme();
        let count = (spot.count > 0).then(|| {
            let shown = if spot.count > 9999 { "9999+".to_string() } else { spot.count.to_string() };
            div()
                .flex_none()
                .text_xs()
                .when(spot.loud, |this| this.font_medium().text_color(theme.foreground))
                .when(!spot.loud, |this| this.font_normal().text_color(theme.muted_foreground))
                .child(shown)
        });
        let icon = spot.icon.clone().size_4().flex_none();
        let icon = match spot.tint {
            Some(color) => icon.text_color(ui::flag_color(color, cx)),
            None => icon,
        };
        let row = self
            .shape(key, current, marked, spot.depth, cx)
            .aria_label(spot.name.clone())
            .child(icon)
            .child(div().min_w_0().truncate().child(spot.name.clone()))
            .children(spot.fold.as_ref().map(|fold| self.render_fold(fold, cx)))
            .child(div().flex_1())
            .children(count);
        let row = if spot.open {
            let (to, act) = (spot.place.clone(), taken_in(&spot.place, self.post.read(cx)));
            row.on_click(cx.listener(move |this, event: &ClickEvent, window, cx| this.click(to.clone(), event.modifiers().secondary(cx), window, cx))).when_some(act, |row, act| {
                row.drag_over::<Dragging>(|style, _, _, cx| style.bg(cx.theme().foreground.opacity(0.12))).on_drop(cx.listener(move |_, dragging: &Dragging, window, cx| {
                    // With ⌥ held the mail is copied, as in the Finder.
                    let act = match act {
                        Act::Move(folder) if window.modifiers().alt => Act::Copy(folder),
                        act => act,
                    };
                    cx.emit(SidebarEvent::Drop(act, dragging.conversations(cx)));
                }))
            })
        } else {
            row.opacity(0.7)
        };
        let row = self.movable(row, own, spot.icon.clone(), spot.name.clone());
        let (sidebar, own, place, key) = (cx.weak_entity(), own.clone(), spot.place.clone(), key.clone());
        let folder = spot.folder.or_else(|| self.only_folder(&spot.place, cx));
        row.context_menu(move |menu, window, cx| match sidebar.upgrade() {
            Some(this) => {
                Sidebar::point_at(&this, &key, window, cx);
                menus::place(&this, menu, &own, &place, folder, window, cx)
            }
            None => menu,
        })
        .into_any_element()
    }

    fn render_fold(&self, fold: &Fold, cx: &mut Context<Sidebar>) -> impl IntoElement + use<> {
        let own = fold.clone();
        div()
            .id("fold-row")
            .flex_none()
            .p_0p5()
            .rounded_sm()
            .text_color(cx.theme().muted_foreground)
            .hover(|this| this.bg(cx.theme().foreground.opacity(0.08)))
            .child(ui::chevron(SharedString::from(format!("chevron-{}", fold.key)), !fold.folded).small())
            .on_click(cx.listener(move |_, _, _, cx| {
                cx.stop_propagation();
                settings::change(cx, |settings| settings.fold(&own.key, own.starts));
            }))
    }

    /// Lets a row be dragged to another place in the sidebar.
    fn movable(&self, row: ObservedElement<Stateful<Div>>, own: &Row, icon: Icon, name: SharedString) -> ObservedElement<Stateful<Div>> {
        if own.moves() { row.on_drag(Moved { row: own.clone() }, move |_, grip, _, cx| Ghost::new(Some(icon.clone()), name.clone(), grip, cx)) } else { row }
    }

    /// The one folder a place of a role stands for when there is a single account.
    fn only_folder(&self, place: &Place, cx: &App) -> Option<FolderId> {
        let Place::Role(_) = place else { return None };
        match self.post.read(cx).folders_in(place).as_slice() {
            [one] => Some(one.id),
            _ => None,
        }
    }

    fn render_heading(&self, own: &Row, heading: &Heading, key: &Key, cx: &mut Context<Sidebar>) -> AnyElement {
        let (muted, warning) = (cx.theme().muted_foreground, cx.theme().warning);
        let (radius, tint) = (cx.theme().radius, cx.theme().foreground.opacity(0.12));
        let row = h_flex().id(key).test_support().group("heading").relative().w_full().h(CONTROL).gap_1().pl(px(10.)).pr_1().pt_2().rounded(radius).text_xs().font_medium().text_color(muted);
        let row = row.when(self.aims_into(key), |this| this.bg(tint)).children(self.ring(key, cx));
        let (name, fold) = heading.name_and_fold(cx);
        let row = row
            .role(gpui_kit::Role::TreeItem)
            .aria_label(name.clone())
            .child(div().min_w_0().truncate().child(name.clone()))
            .when_some(fold.clone(), |this, fold| {
                this.aria_expanded(!fold.folded).child(ui::chevron(SharedString::from(format!("chevron-{}", fold.key)), !fold.folded).small()).on_click(cx.listener(move |_, _, _, cx| {
                    settings::change(cx, |settings| settings.fold(&fold.key, fold.starts));
                }))
            })
            .child(div().flex_1());
        let row = self.movable(row, own, AppIcon::AtSign.into(), name);
        let add = |id: &'static str, name: SharedString, run: fn(&mut Sidebar, &mut Window, &mut Context<Sidebar>)| {
            ui::icon_button(id, Variant::Ghost, IconName::Plus, name).size(px(22.)).on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                run(this, window, cx);
            }))
        };
        match heading {
            Heading::Favourites => row.into_any_element(),
            Heading::Smart => row.child(add("new-smart", tr!("command.new_smart"), |_, _, cx| cx.emit(SidebarEvent::Smart(None)))).into_any_element(),
            Heading::Folders => row
                .child(add("new-folder", tr!("sidebar.new_folder"), |this, window, cx| {
                    let post = this.post.read(cx);
                    new_folder::open(post.accounts.first().map_or(Location::HERE, |account| Location::new(account.id, None, post)), window, cx);
                }))
                .into_any_element(),
            Heading::Local => row.child(add("new-local-folder", tr!("sidebar.new_folder"), |_, window, cx| new_folder::open(Location::HERE, window, cx))).into_any_element(),
            Heading::Account { id, .. } => {
                let (post, id) = (self.post.read(cx), *id);
                let state = match post.status(id) {
                    Status::Offline(_) => Some(Icon::new(AppIcon::WifiOff).size_3p5().into_any_element()),
                    Status::Blocked(_) => Some(Icon::new(IconName::TriangleAlert).size_3p5().text_color(warning).into_any_element()),
                    Status::Busy if post.working() => Some(Spinner::new().xsmall().into_any_element()),
                    _ => None,
                };
                let (sidebar, own, key) = (cx.weak_entity(), own.clone(), key.clone());
                // Under the plus of the headings above and over the counts of the rows below.
                row.children(state.map(|state| div().flex_none().mr(px(6.)).child(state)))
                    .context_menu(move |menu, window, cx| match sidebar.upgrade() {
                        Some(this) => {
                            Sidebar::point_at(&this, &key, window, cx);
                            menus::account(&this, menu, &own, id, cx)
                        }
                        None => menu,
                    })
                    .into_any_element()
            }
        }
    }

    /// A line over the footer while the user wants no traffic, with the way back.
    fn render_offline(&self, window: &mut Window, cx: &mut Context<Sidebar>) -> Vec<Reveal> {
        let offline = self.post.read(cx).is_offline().then(|| ("offline".into(), ()));
        let kept = motion::kept("offline-line", offline.into_iter().collect(), window, cx);
        let theme = cx.theme();
        let line = || {
            h_flex()
                .id("offline")
                .test_support()
                .role(gpui_kit::Role::Status)
                .flex_wrap()
                .mx_2()
                .mt_1()
                .mb_2()
                .pl_2p5()
                .pr_1p5()
                .py_1p5()
                .gap_x_2()
                .gap_y_1()
                .rounded(theme.radius)
                .bg(theme.foreground.opacity(0.06))
                .text_xs()
                .child(
                    h_flex()
                        .flex_1()
                        .min_w(px(104.))
                        .gap_1p5()
                        .child(Icon::new(AppIcon::WifiOff).size_3p5().flex_none().text_color(theme.muted_foreground))
                        .child(div().min_w_0().truncate().font_medium().child(tr!("status.paused"))),
                )
                .child(ui::button("go-online", Variant::Secondary, tr!("status.go_online")).h(px(26.)).on_click(|_, _, cx| set_offline(false, cx)))
        };
        kept.into_iter().map(|kept| kept.show(Axis::Vertical, line())).collect()
    }

    /// One callout over the footer for each account that only the user can help.
    fn render_callouts(&self, window: &mut Window, cx: &mut Context<Sidebar>) -> Vec<Reveal> {
        let post = self.post.read(cx);
        let blocked: Vec<(ElementId, (AccountId, SharedString, SharedString))> = post
            .accounts
            .iter()
            .filter_map(|account| match post.status(account.id) {
                Status::Blocked(error) => Some((("callout", account.id as u64).into(), (account.id, account.title().to_string().into(), explain(&error).into()))),
                _ => None,
            })
            .collect();
        let blocked = motion::kept("callouts", blocked, window, cx);
        let theme = cx.theme();
        blocked
            .into_iter()
            .map(|callout| {
                let (id, name, text) = callout.thing.clone();
                let fix = ui::button(("fix", id as u64), Variant::Secondary, tr!("sidebar.fix")).h(px(26.)).on_click(cx.listener(move |_, _, _, cx| cx.emit(SidebarEvent::Fix(id))));
                let icon = Icon::new(IconName::TriangleAlert).text_color(theme.warning);
                let look = note(("blocked", id as u64), icon, theme.warning, name, cx)
                    .role(gpui_kit::Role::Alert)
                    .child(div().text_color(theme.secondary_foreground).child(text))
                    .child(h_flex().pt_1().child(fix));
                callout.show(Axis::Vertical, look)
            })
            .collect()
    }

    /// A new version that waits for a restart, and what went wrong the last time.
    fn render_notes(&self, window: &mut Window, cx: &mut Context<Sidebar>) -> Vec<Reveal> {
        let update = Updates::of(cx).read(cx).title().map(|title| ("update".into(), title));
        let update = motion::kept("update-note", update.into_iter().collect(), window, cx);
        let crash = cx.global::<Crash>().0.is_some().then(|| ("crash".into(), ()));
        let crash = motion::kept("crash-note", crash.into_iter().collect(), window, cx);
        let theme = cx.theme();
        let crash = crash.into_iter().map(|kept| {
            let send = ui::button("report", Variant::Secondary, tr!("report.write")).h(px(26.)).on_click(|_, _, cx| crash::report(cx));
            let dismiss = ui::button("dismiss-report", Variant::Ghost, tr!("report.dismiss")).h(px(26.)).on_click(|_, _, cx| crash::dismiss(cx));
            let look = note("crash", Icon::new(IconName::TriangleAlert).text_color(theme.warning), theme.warning, tr!("report.title"), cx)
                .role(gpui_kit::Role::Status)
                .child(div().text_color(theme.secondary_foreground).child(tr!("report.text")))
                .child(h_flex().pt_1().gap_1().flex_wrap().child(send).child(dismiss));
            kept.show(Axis::Vertical, look)
        });
        let update = update.into_iter().map(|kept| {
            let show = ui::button("show-update", Variant::Primary, tr!("update.show")).h(px(26.)).on_click(|_, window, cx| update::show(window, cx));
            let look = note("update", Icon::new(IconName::ArrowUp).text_color(theme.primary), theme.primary, kept.thing.clone(), cx).role(gpui_kit::Role::Status).child(h_flex().pt_1().child(show));
            kept.show(Axis::Vertical, look)
        });
        crash.chain(update).collect()
    }

    /// What is being imported or exported, and how far it is.
    fn render_tasks(&self, window: &mut Window, cx: &mut Context<Sidebar>) -> Vec<Reveal> {
        let running = self.post.read(cx).running().map(|task| (("running", task.id).into(), task.clone())).collect();
        motion::kept("tasks", running, window, cx)
            .into_iter()
            .map(|line| {
                let task = &line.thing;
                let id = task.id;
                let name = match task.kind {
                    TaskKind::Import => tr!("task.import", name = task.name),
                    TaskKind::Export => tr!("task.export", name = task.name),
                };
                let share = if task.total > 0 { task.done as f32 / task.total as f32 * 100. } else { 0. };
                let stop = ui::icon_button(("stop", id as usize), Variant::Ghost, IconName::Close, tr!("task.stop"))
                    .size(px(20.))
                    .on_click(cx.listener(move |this, _, _, cx| this.post.read(cx).engine.cancel_task(id)));
                let bar = Progress::new(("task", id as usize)).value(share).loading(task.total == 0);
                line.show(Axis::Vertical, task_line(name, Some(stop), bar, cx))
            })
            .collect()
    }

    /// How far a new version is that the user asked for; one that comes by itself does so quietly.
    fn render_download(&self, window: &mut Window, cx: &mut Context<Sidebar>) -> Vec<Reveal> {
        let updates = Updates::of(cx).read(cx);
        let line = updates.asked.then(|| match &updates.stage {
            Stage::Loading { version, share } => (tr!("update.loading", version = version), Some(share * 100.)),
            _ => (tr!("update.looking"), None),
        });
        motion::kept("update-task", line.map(|line| ("update-task".into(), line)).into_iter().collect(), window, cx)
            .into_iter()
            .map(|line| {
                let (name, share) = line.thing.clone();
                let bar = Progress::new("update-progress").value(share.unwrap_or_default()).loading(share.is_none());
                line.show(Axis::Vertical, task_line(name, None, bar, cx).id("update-task").test_support().role(gpui_kit::Role::Status))
            })
            .collect()
    }
}

/// Something that goes on by itself: what it is, a way to stop it, and how far it is.
fn task_line(name: SharedString, stop: Option<Button>, bar: Progress, cx: &App) -> Div {
    let line = h_flex().gap_1().child(div().flex_1().min_w_0().truncate().child(name)).children(stop);
    v_flex().mx_3().mb_2().gap_1().text_xs().text_color(cx.theme().muted_foreground).child(line).child(bar)
}

/// The box of a callout over the footer, with its first line.
fn note(id: impl Into<ElementId>, icon: Icon, color: Hsla, name: SharedString, cx: &App) -> ObservedElement<Stateful<Div>> {
    let line = h_flex().gap_1p5().font_medium().child(icon.size_3p5().flex_none()).child(div().min_w_0().truncate().child(name));
    v_flex().id(id).test_support().mx_2().mb_2().p_2p5().gap_1().rounded(cx.theme().radius).bg(color.opacity(0.12)).text_xs().child(line)
}

impl Render for Sidebar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Sidebar>) -> impl IntoElement {
        self.go_on(window, cx);
        let offline = self.render_offline(window, cx);
        let callouts = self.render_callouts(window, cx);
        let notes = self.render_notes(window, cx);
        let tasks = self.render_tasks(window, cx);
        let download = self.render_download(window, cx);
        let rows = self.render_rows(window, cx);
        // Without a row that could show where the keyboard is, the whole list does.
        let none = self.current.as_ref().is_some_and(|current| !matches!(current, Place::Several(_)) && !self.rows.iter().any(|row| row.place() == Some(current)));
        let ring = ui::focus_ring(none && self.focus.is_focused(window), window, cx);
        v_flex()
            .id("sidebar")
            .size_full()
            .key_context("List")
            .track_focus(&self.focus)
            .role(gpui_kit::Role::Tree)
            .aria_label(tr!("sidebar.name"))
            .on_action(cx.listener(|this, _: &SelectUp, _, cx| this.step(-1, cx)))
            .on_action(cx.listener(|this, _: &SelectDown, _, cx| this.step(1, cx)))
            .on_action(cx.listener(|this, _: &SelectFirst, _, cx| this.step(isize::MIN / 2, cx)))
            .on_action(cx.listener(|this, _: &SelectLast, _, cx| this.step(isize::MAX / 2, cx)))
            .on_action(|_: &Confirm, window, cx| window.dispatch_action(Box::new(crate::keys::FocusNextPane), cx))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| match event.keystroke.key.as_str() {
                "left" if !event.keystroke.modifiers.modified() => this.fold_current(true, cx),
                "right" if !event.keystroke.modifiers.modified() => this.fold_current(false, cx),
                _ => {}
            }))
            .child(div().relative().flex_1().min_h_0().child(rows).child(Scrollbar::vertical(&self.scroll)).children(ring))
            .children(tasks)
            .children(download)
            .children(callouts)
            .children(notes)
            .children(offline)
    }
}
