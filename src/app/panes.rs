//! What the window looks like: the panes and their edges, the bottom row of the sidebar, the panel over them.

use std::ops::Range;
use std::rc::Rc;
use std::time::Duration;

use betterletter_core::engine::Status;
use gpui_kit::base::actions::Cancel;
use gpui_kit::base::{InteractiveElementExt as _, ResizeHandleRenderer, ResizeHandleState, Transition, resize_handle, transition};
use gpui_kit::component::menu::DropdownMenu as _;
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, StyledExt as _, TitleBar, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::BetterLetter;
use crate::settings::{self, Layout, Settings};
use crate::ui::accounts::AccountForm;
use crate::ui::icons::AppIcon;
use crate::ui::{self, BAR, Variant, motion};
use crate::{keys, tr};

/// How far the edges between the panes go.
const SIDEBAR: Range<f32> = 180.0..360.0;
const LIST: Range<f32> = 280.0..560.0;
const COMPACT: Range<f32> = 280.0..1400.0;
const STACK: Range<f32> = 160.0..900.0;
/// What a conversation needs to be read, beside the list and under it.
const READER: Pixels = px(360.);
const UNDER: Pixels = px(200.);
/// Where the buttons over the sidebar end, with a little room after them.
const NAV: Pixels = px(146.);

/// The sizes of the panes in this window.
#[derive(Clone, Copy, PartialEq)]
pub struct Panes {
    sidebar: f32,
    /// How wide the list is, of blocks and in columns.
    list: f32,
    compact: f32,
    /// How high the list is when the conversation stands under it.
    height: f32,
}

impl Panes {
    pub fn of(settings: &Settings) -> Panes {
        let limited = |to: f32, range: Range<f32>| to.clamp(range.start, range.end);
        Panes {
            sidebar: limited(settings.sidebar_width, SIDEBAR),
            list: limited(settings.list_width, LIST),
            compact: limited(settings.compact_width, COMPACT),
            height: limited(settings.list_height, STACK),
        }
    }
}

/// An edge between two panes that is dragged.
#[derive(Clone, Copy, PartialEq)]
enum Edge {
    Sidebar,
    List,
    Stack,
}

impl Edge {
    fn id(self) -> &'static str {
        match self {
            Edge::Sidebar => "sidebar-edge",
            Edge::List => "list-edge",
            Edge::Stack => "stack-edge",
        }
    }
}

/// Nothing hangs on the pointer: the edge itself follows it.
impl Render for Edge {
    fn render(&mut self, _: &mut Window, _: &mut Context<Edge>) -> impl IntoElement {
        Empty
    }
}

impl BetterLetter {
    fn render_nav(&self, cx: &mut Context<BetterLetter>) -> Div {
        let toggle = ui::icon_button("toggle-sidebar", Variant::Ghost, IconName::PanelLeft, tr!("command.sidebar"))
            .tooltip_with_action(tr!("command.sidebar"), &keys::ToggleSidebar, None)
            .on_click(|_, window, cx| window.dispatch_action(Box::new(keys::ToggleSidebar), cx));
        let write = ui::icon_button("new-message", Variant::Ghost, IconName::Plus, tr!("command.new_message"))
            .icon(AppIcon::SquarePen)
            .tooltip_with_action(tr!("command.new_message"), &keys::NewMessage, None)
            .on_click(cx.listener(|this, _, window, cx| this.new_message(window, cx)));
        let menu = (!cfg!(target_os = "macos")).then(|| {
            let (this, list) = (cx.entity(), self.list.focus_handle(cx));
            let button = ui::icon_button("menu", Variant::Ghost, IconName::Menu, tr!("menu.all")).dropdown_menu(move |menu, window, cx| {
                let before = this.read(cx).before_menu.clone().filter(|before| before.is_rendered(window));
                crate::menus::all(menu, &before.unwrap_or_else(|| list.clone()), window, cx)
            });
            // By the time it opens the keyboard is in the menu.
            div()
                .capture_any_mouse_down(cx.listener(|this, _, window, cx| this.before_menu = window.focused(cx)))
                .capture_key_down(cx.listener(|this, _, window, cx| this.before_menu = window.focused(cx)))
                .child(button)
        });
        h_flex().flex_none().gap_0p5().children(menu).child(toggle).child(write)
    }

    /// The sidebar under the bar whose buttons stay when it goes.
    fn render_sidebar(&self, window: &mut Window, cx: &mut Context<BetterLetter>) -> Div {
        let footer = self.render_footer(window, cx);
        let theme = cx.theme();
        v_flex()
            .size_full()
            .bg(theme.sidebar)
            .border_r_1()
            .border_color(theme.sidebar_border)
            .child(TitleBar::new().window_controls(false).h(BAR).border_0().bg(theme.sidebar))
            .child(div().flex_1().min_h_0().child(self.sidebar.clone()))
            .child(footer)
    }

    fn render_footer(&self, window: &mut Window, cx: &mut Context<BetterLetter>) -> Div {
        let post = self.post.read(cx);
        let offline: Vec<&str> = post.accounts.iter().filter(|account| matches!(post.status(account.id), Status::Offline(_))).map(|account| account.title()).collect();
        let working = post.working();
        let text = if !offline.is_empty() && offline.len() == post.accounts.len() {
            Some(tr!("status.offline"))
        } else if !offline.is_empty() {
            Some(tr!("status.offline_some", names = offline.join(", ")))
        } else if working {
            Some(tr!("status.working"))
        } else {
            None
        };
        let offline = !offline.is_empty();
        let brings = !post.accounts.is_empty();
        // It turns at once when the user asks, however fast the servers answer.
        let turn = motion::turning("checking", working || self.checked.elapsed() < Duration::from_millis(300), window, cx);
        let muted = cx.theme().muted_foreground;
        let state = text.map(|text| {
            h_flex()
                .id("status")
                .flex_1()
                .min_w_0()
                .gap_1p5()
                .pl_1()
                .text_xs()
                .text_color(muted)
                .cursor_pointer()
                .on_click(|_, _, cx| ui::activity::open(cx))
                .when(offline, |this| this.child(Icon::new(AppIcon::WifiOff).size_3p5().flex_none()))
                .child(div().min_w_0().truncate().child(text))
        });
        h_flex()
            .flex_none()
            .h(BAR)
            .px_1p5()
            .gap_0p5()
            .child(
                ui::icon_button("settings", Variant::Ghost, IconName::Settings, tr!("command.settings"))
                    .tooltip_with_action(tr!("command.settings"), &keys::OpenSettings, None)
                    .on_click(|_, window, cx| window.dispatch_action(Box::new(keys::OpenSettings), cx)),
            )
            .when(brings, |this| {
                this.child(
                    ui::icon_button("check-mail", Variant::Ghost, Icon::new(IconName::RefreshCw).rotate(percentage(turn)), tr!("command.check_mail"))
                        .tooltip_with_action(tr!("command.check_mail"), &keys::CheckMail, None)
                        .on_click(cx.listener(|this, _, _, cx| this.check_mail(cx))),
                )
            })
            .children(state)
    }

    /// The list or the outbox under its bar, which leaves `left` free at its start. `more` stands at the end of the bar.
    fn render_list(&self, left: Pixels, more: Option<TitleBar>, window: &mut Window, cx: &mut Context<BetterLetter>) -> Div {
        let bar = if self.sending { self.outbox.update(cx, |outbox, cx| outbox.render_bar(left, cx)) } else { self.list.update(cx, |list, cx| list.render_bar(left, window, cx)) };
        let bar = match more {
            // A title bar keeps its width to itself, so what shares the row stands around it.
            Some(more) => h_flex().child(div().flex_1().min_w_0().child(bar)).child(div().flex_none().child(more)).into_any_element(),
            None => bar.into_any_element(),
        };
        v_flex().size_full().child(bar).child(
            div()
                .id("list-pane")
                .flex_1()
                .min_h_0()
                // Space reads on in the conversation while the keyboard stays with the list.
                .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| this.page_reader(event, window, cx)))
                // Escape shuts the bar that finds words before it clears what is chosen.
                .capture_action(cx.listener(|this, _: &Cancel, window, cx| {
                    if this.reader.update(cx, |reader, cx| reader.stop_finding(window, cx)) {
                        cx.stop_propagation();
                    }
                }))
                .map(|pane| if self.sending { pane.child(self.outbox.clone()) } else { pane.child(self.list.clone()) }),
        )
    }

    /// The conversation under its bar, or the message of the outbox. While something is written it stands here, whatever
    /// the list shows.
    fn render_reader(&self, cx: &mut Context<BetterLetter>) -> Div {
        if self.sending && !self.reader.read(cx).is_writing() {
            let bar = self.outbox.update(cx, |outbox, cx| outbox.render_letter_bar(cx));
            let letter = self.outbox.read(cx).render_letter(cx);
            return v_flex().size_full().child(bar).child(div().flex_1().min_h_0().child(letter));
        }
        let bar = self.reader.update(cx, |reader, cx| reader.render_bar(false, cx));
        v_flex().size_full().child(bar).child(div().flex_1().min_h_0().child(self.reader.clone()))
    }

    /// Whether the window is too narrow for the sidebar beside the list and a conversation. It slides over them then.
    pub(super) fn is_narrow(&self, window: &Window, cx: &App) -> bool {
        self.layout(cx) == Layout::Side && ui::inside(window).width < px(self.panes.sidebar + LIST.start) + READER
    }

    pub(super) fn toggle_sidebar(&mut self, window: &mut Window, cx: &mut Context<BetterLetter>) {
        if !self.is_narrow(window, cx) {
            return settings::change(cx, |settings| settings.sidebar ^= true);
        }
        if self.drawer {
            return self.shut_drawer(window, cx);
        }
        self.drawer = true;
        self.sidebar.focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    pub(super) fn shut_drawer(&mut self, window: &mut Window, cx: &mut Context<BetterLetter>) {
        if std::mem::take(&mut self.drawer) {
            self.focus_list(window, cx);
            cx.notify();
        }
    }

    /// The panes beside each other, or the conversation under the list. The sidebar slides out and in at the side, and
    /// the buttons over it stay where they are.
    fn render_panes(&mut self, window: &mut Window, cx: &mut Context<BetterLetter>) -> AnyElement {
        let layout = self.layout(cx);
        let narrow = self.is_narrow(window, cx);
        self.drawer &= narrow;
        let (shown, compact) = (cx.global::<Settings>().sidebar && !narrow, cx.global::<Settings>().compact);
        let whole = ui::inside(window);
        let open = ui::motion::sliding("sidebar-slides", shown, window, cx);
        let sidebar = px(self.panes.sidebar);
        let side = sidebar * open;
        // The conversation gives way first, then the list.
        let own = px(if compact { self.panes.compact } else { self.panes.list });
        let wide = |side: Pixels| if layout == Layout::Side { own.min(whole.width - side - READER).max(px(LIST.start)) } else { whole.width - side };
        let list = wide(side);
        // The columns are laid out for where the sidebar is going to be, and not anew on each step of its way.
        let beside = if shown { sidebar } else { px(0.) };
        self.list.update(cx, |list, cx| list.fit(wide(beside), cx));
        // Where only the list is, the buttons for the message share its bar.
        let room = match layout {
            Layout::Side => whole.width - beside - wide(beside),
            Layout::Below => whole.width - beside,
            Layout::Hidden => whole.width - beside - px(260.),
        };
        self.reader.update(cx, |reader, cx| reader.fit(room, cx));
        let height = px(self.panes.height).min(whole.height - UNDER).max(px(STACK.start));

        let nav = div().absolute().top_0().left_0().child(TitleBar::new().window_controls(false).h(BAR).pr_0().border_0().bg(transparent_black()).child(self.render_nav(cx)));
        // Where the sidebar does not reach, the bar beside it makes room for the buttons.
        let full = if window.is_fullscreen() { px(12.) } else { px(0.) };
        let left = (NAV + full - side).max(px(16.));
        let border = cx.theme().border;
        let mut edges = Vec::new();
        if side > px(0.) {
            edges.push(self.edge(Edge::Sidebar, side, px(0.), cx));
        }
        let rest = match layout {
            Layout::Side => {
                edges.push(self.edge(Edge::List, side + list, px(0.), cx));
                let mails = div().flex_none().h_full().w(list).border_r_1().border_color(border).child(self.render_list(left, None, window, cx));
                h_flex().child(mails).child(div().flex_1().min_w_0().h_full().child(self.render_reader(cx)))
            }
            Layout::Below => {
                edges.push(self.edge(Edge::Stack, height, side, cx));
                let mails = div().flex_none().w_full().h(height).border_b_1().border_color(border).child(self.render_list(left, None, window, cx));
                v_flex().child(mails).child(div().flex_1().min_h_0().w_full().child(self.render_reader(cx)))
            }
            Layout::Hidden => {
                let bar = if self.sending { self.outbox.update(cx, |outbox, cx| outbox.render_letter_bar(cx)) } else { self.reader.update(cx, |reader, cx| reader.render_bar(false, cx)) };
                h_flex().child(self.render_list(left, Some(bar), window, cx))
            }
        };
        let out = ui::motion::sliding("drawer-slides", self.drawer, window, cx);
        // It is there from the first frame on, or it could not take the keyboard.
        let drawer = (self.drawer || out > 0.).then(|| {
            let shade = div()
                .id("drawer-shade")
                .absolute()
                .inset_0()
                .occlude()
                .bg(cx.theme().overlay.opacity(out))
                .on_mouse_down(MouseButton::Left, cx.listener(|this, _, window, cx| this.shut_drawer(window, cx)));
            let pane = div().id("drawer").occlude().absolute().top_0().bottom_0().left(sidebar * (out - 1.)).w(sidebar).shadow(ui::floating_shadow(cx));
            div()
                .absolute()
                .inset_0()
                .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                    if event.keystroke.key == "escape" {
                        cx.stop_propagation();
                        this.shut_drawer(window, cx);
                    }
                }))
                .child(shade)
                .child(pane.child(self.render_sidebar(window, cx)))
        });
        let slot = (side > px(0.))
            .then(|| div().relative().flex_none().h_full().w(side).overflow_hidden().child(div().absolute().top_0().right_0().h_full().w(sidebar).child(self.render_sidebar(window, cx))));
        div()
            .id("panes")
            .relative()
            .flex()
            .size_full()
            .on_drag_move(cx.listener(|this, event: &DragMoveEvent<Edge>, window, cx| this.drag_edge(*event.drag(cx), event.event.position - event.bounds.origin, window, cx)))
            .children(slot)
            .child(rest.flex_1().min_w_0().h_full())
            .children(edges)
            .children(drawer)
            .child(nav)
            .into_any_element()
    }

    /// The handle over the edge `along` the panes' axis from their start and `across` from it.
    fn edge(&self, edge: Edge, along: Pixels, across: Pixels, cx: &mut Context<BetterLetter>) -> Div {
        let axis = if edge == Edge::Stack { Axis::Vertical } else { Axis::Horizontal };
        let handle = resize_handle(edge.id(), axis).with_appearance(divider(axis)).on_drag(edge, |edge: &Edge, _, _, cx| cx.new(|_| *edge)).on_double_click(cx.listener(move |this, _, _, cx| {
            let usual = Settings::default();
            this.panes = match edge {
                Edge::Sidebar => Panes { sidebar: usual.sidebar_width, ..this.panes },
                Edge::List if cx.global::<Settings>().compact => Panes { compact: usual.compact_width, ..this.panes },
                Edge::List => Panes { list: usual.list_width, ..this.panes },
                Edge::Stack => Panes { height: usual.list_height, ..this.panes },
            };
            this.save_panes(cx);
        }));
        let line = div().absolute().child(handle);
        match axis {
            Axis::Horizontal => line.top(across).bottom_0().left(along - px(1.)).w(px(1.)),
            Axis::Vertical => line.left(across).right_0().top(along - px(1.)).h(px(1.)),
        }
    }

    /// Follows the pointer with an edge. The sidebar's goes away when it is pushed into the side of the window.
    fn drag_edge(&mut self, edge: Edge, to: Point<Pixels>, window: &Window, cx: &mut Context<BetterLetter>) {
        let narrow = self.is_narrow(window, cx);
        let (shown, compact) = (cx.global::<Settings>().sidebar && !narrow, cx.global::<Settings>().compact);
        let limited = |to: f32, range: Range<f32>| to.clamp(range.start, range.end);
        match edge {
            Edge::Sidebar => {
                let to = f32::from(to.x);
                if (to < SIDEBAR.start / 2.) == shown {
                    settings::change(cx, |settings| settings.sidebar = !shown);
                }
                self.panes.sidebar = limited(to, SIDEBAR);
            }
            Edge::List => {
                let to = f32::from(to.x) - if shown { self.panes.sidebar } else { 0. };
                if compact { self.panes.compact = limited(to, COMPACT) } else { self.panes.list = limited(to, LIST) }
            }
            Edge::Stack => self.panes.height = limited(to.y.into(), STACK),
        }
        self.save_panes(cx);
    }

    /// Remembers the sizes once the edges rest.
    fn save_panes(&mut self, cx: &mut Context<BetterLetter>) {
        self.saving_panes = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(400)).await;
            let _ = this.update(cx, |this, cx| {
                this.saving_panes = None;
                let Panes { sidebar, list, compact, height } = this.panes;
                settings::change(cx, |settings| (settings.sidebar_width, settings.list_width, settings.compact_width, settings.list_height) = (sidebar, list, compact, height));
            });
        }));
        cx.notify();
    }

    /// A window without an account: who we are, and the form for the first address.
    fn render_welcome(&self, form: Entity<AccountForm>, cx: &mut Context<BetterLetter>) -> Div {
        let theme = cx.theme();
        let tile = div().size_12().flex().items_center().justify_center().rounded(theme.radius_lg).border_1().border_color(theme.border).bg(theme.muted).child(Icon::new(AppIcon::Mail).size_6());
        let without = ui::button("without-account", Variant::Ghost, tr!("account.without")).text_color(theme.muted_foreground).on_click(cx.listener(|this, _, window, cx| {
            settings::change(cx, |settings| settings.without_account = true);
            this.welcome(window, cx);
            cx.notify();
        }));
        v_flex().size_full().child(TitleBar::new().h(BAR).border_0().bg(cx.theme().background)).child(
            div().id("welcome").flex_1().min_h_0().overflow_y_scroll().track_scroll(form.read(cx).scroll()).child(
                v_flex()
                    .min_h_full()
                    .items_center()
                    .justify_center()
                    .pb(BAR)
                    .child(tile)
                    .child(div().mt_4().font_family(ui::DISPLAY_FONT).text_xl().font_medium().child(tr!("account.welcome")))
                    .child(div().mt_1p5().mb_6().max_w(px(380.)).text_center().text_sm().text_color(cx.theme().secondary_foreground).child(tr!("account.welcome_text")))
                    .child(div().w(px(400.)).child(form))
                    .child(div().mt_4().child(without)),
            ),
        )
    }

    fn page_reader(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<BetterLetter>) {
        if event.keystroke.key == "space" && self.list.read(cx).is_focused(window, cx) && self.reader.update(cx, |reader, cx| reader.page(event.keystroke.modifiers.shift, cx)) {
            cx.stop_propagation();
        }
    }
}

impl Render for BetterLetter {
    fn render(&mut self, window: &mut Window, cx: &mut Context<BetterLetter>) -> impl IntoElement {
        let body = if let Some(form) = self.welcome.clone() {
            self.render_welcome(form, cx).into_any_element()
        } else if self.only.is_some() {
            let room = ui::inside(window).width;
            let bar = self.reader.update(cx, |reader, cx| {
                reader.fit(room, cx);
                reader.render_bar(true, cx)
            });
            v_flex().size_full().child(bar).child(div().flex_1().min_h_0().child(self.reader.clone())).into_any_element()
        } else {
            self.render_panes(window, cx)
        };
        let laid = self.laid.map_or(1., |laid| ui::motion::come(laid, cx.theme().motion_tokens().duration_normal, window, cx));
        let here = ui::motion::presence("palette-comes", self.palette.is_some(), window, cx);
        if here == 0. && self.palette.is_none() {
            self.leaving = None;
        }
        let palette = self.palette.as_ref().map(|(palette, _)| palette).or(self.leaving.as_ref()).map(|palette| {
            let rise = cx.theme().motion_tokens().distance_medium * (here - 1.);
            deferred(div().absolute().top(px(56.)).left_0().right_0().flex().justify_center().child(div().relative().top(rise).opacity(here).child(palette.clone()))).with_priority(1)
        });
        let root = div().id("mail").relative().flex().flex_col().size_full().bg(cx.theme().background).key_context("Mail");
        self.listen(root, cx).child(div().flex_1().min_h_0().opacity(laid).child(body)).children(palette)
    }
}

/// The edge between two panes: a line that grows a grip under the pointer.
fn divider(axis: Axis) -> ResizeHandleRenderer {
    Rc::new(move |handle, window, cx| {
        let (length, opacity) = match handle.state() {
            ResizeHandleState::Idle => (px(0.), 0.),
            ResizeHandleState::Hovered => (px(20.), 0.35),
            ResizeHandleState::Pressed => (px(28.), 0.6),
            ResizeHandleState::Dragging => (px(44.), 0.9),
        };
        let motion = cx.theme().motion_tokens();
        let policy = Transition::new(motion.duration_fast).easing(motion.easing_move.clone());
        let length = transition("divider-length", length, policy.clone(), window, cx);
        let opacity = transition("divider-opacity", opacity, policy, window, cx).clamp(0., 1.);
        // The pill is 3 px across the 1 px line, centred on it by hand as in the kit.
        let pill = div().flex_none().rounded_full().bg(cx.theme().muted_foreground).opacity(opacity);
        let (line, pill) = match axis {
            Axis::Horizontal => (div().w(px(1.)).h_full().items_center(), pill.w(px(3.)).h(length).ml(px(-1.))),
            Axis::Vertical => (div().h(px(1.)).w_full().flex_row().justify_center(), pill.h(px(3.)).w(length).mt(px(-1.))),
        };
        Some(line.flex_none().flex().when(length > px(0.5), |line| line.child(pill)).into_any_element())
    })
}
