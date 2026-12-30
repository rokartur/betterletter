//! The components of the Agent app (rokartur/agent, `ade/src/ui`): @rokartur/ui rebuilt on gpui-kit at Linear's density,
//! `TEXT` 13 px, `CONTROL` 32 px, `CONTROL_SMALL` 28 px, radii 8 and 12 px. Colors are its `styles.css` tokens in
//! `assets/theme.json`; only the tone under the pointer in menus is a little stronger, so that it can be seen.

pub mod icons;
pub mod theme;

pub mod accounts;
pub mod activity;
pub mod choice;
pub mod composer;
pub mod conditions;
pub mod doctor;
pub mod field;
pub mod find;
pub mod mail_list;
pub mod motion;
pub mod original;
pub mod outbox;
pub mod page;
pub mod palette;
pub mod picture;
pub mod reader;
pub mod recipients;
pub mod rules;
pub mod settings;
pub mod shortcuts;
pub mod sidebar;
pub mod source;
pub mod toast;
pub mod when;

mod alert;
mod badge;
mod button;
mod dialog;
mod empty_state;
mod ghost;
mod proof;
pub mod rich;
mod switch;

pub use alert::Alert;
pub use badge::Badge;
pub use button::{Variant, button, danger_button, icon_button};
pub use dialog::{alert, ask, ask_name, buttons, dialog, form};
pub use empty_state::EmptyState;
pub use field::{editor, input, textarea};
pub use ghost::Ghost;
pub use proof::Proof;
pub use switch::switch;

use std::time::Duration;

use gpui_kit::base::{Transition, transition};
use gpui_kit::component::avatar::Avatar;
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::component::skeleton::Skeleton;
use gpui_kit::component::{ActiveTheme as _, Colorize as _, Icon, IconName, Sizable as _, Theme, h_flex, v_flex, window_paddings};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::contacts::Contacts;
use crate::tr;

/// A person as the address book pictures them, else by their initials.
pub fn face(name: impl Into<SharedString>, email: &str, size: Pixels, cx: &App) -> Avatar {
    let face = Avatar::new().name(name).with_size(size).flex_none();
    match Contacts::of(cx).read(cx).face(email) {
        Some(picture) => face.src(picture),
        None => face,
    }
}

/// Sidebar rows, menu rows, the title.
pub const TEXT: Pixels = px(13.);
/// Message and composer text.
pub const BODY: Pixels = px(14.);
/// Buttons with a label, inputs and sidebar rows.
pub const CONTROL: Pixels = px(32.);
/// Icon-only buttons.
pub const CONTROL_SMALL: Pixels = px(28.);
/// `font-display`: empty state titles and headings.
pub const DISPLAY_FONT: &str = "Geist";
/// The sidebar's and the panes' top bars.
pub const BAR: Pixels = px(44.);

/// A menu inside a menu. By itself the kit gives the keyboard back only from the outer one: after a choice in the inner
/// one it would be nowhere.
pub trait Submenu: Sized {
    fn inner(
        self,
        icon: impl Into<Icon>,
        label: SharedString,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
        build: impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static,
    ) -> Self;
}

impl Submenu for PopupMenu {
    fn inner(
        self,
        icon: impl Into<Icon>,
        label: SharedString,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
        build: impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static,
    ) -> PopupMenu {
        let before = window.focused(cx);
        self.submenu_with_icon(Some(in_menu(icon)), label, window, cx, move |menu, window, cx| {
            let menu = match &before {
                Some(before) => menu.action_context(before.clone()),
                None => menu,
            };
            build(menu, window, cx)
        })
    }
}

/// Calls `closed` once the menu that is being built is gone, whatever was chosen in it.
pub fn once_closed(window: &mut Window, cx: &mut Context<PopupMenu>, closed: impl Fn(&mut App) + Clone + 'static) {
    let (menu, released) = (cx.entity(), closed.clone());
    window.subscribe(&menu, cx, move |_, _: &DismissEvent, _, cx| closed(cx)).detach();
    cx.on_release(move |_, cx| released(cx)).detach();
}

/// An icon in a menu, larger than the kit's own and with more room before the words. It takes the same place as the kit's,
/// so that lines without an icon stay in line.
pub fn in_menu(icon: impl Into<Icon>) -> Icon {
    icon.into().size_3p5().ml(px(-3.)).mr(px(1.))
}

/// An order in which `moved` was dropped on `on`: dragged down, it takes the place of the row it ends on; dragged up, it
/// stands before it. Without `on` it goes to the end.
pub fn reordered<T: Copy + PartialEq>(mut order: Vec<T>, moved: T, on: Option<T>) -> Vec<T> {
    let to = on.and_then(|on| order.iter().position(|own| *own == on));
    order.retain(|own| *own != moved);
    order.insert(to.unwrap_or(order.len()).min(order.len()), moved);
    order
}

/// The name of a colour. Flags have names of their own: `Settings::flag_name`.
pub fn color_name(color: betterletter_core::Color) -> SharedString {
    use betterletter_core::Color;
    match color {
        Color::Red => tr!("color.red"),
        Color::Orange => tr!("color.orange"),
        Color::Yellow => tr!("color.yellow"),
        Color::Green => tr!("color.green"),
        Color::Blue => tr!("color.blue"),
        Color::Purple => tr!("color.purple"),
        Color::Gray => tr!("color.gray"),
    }
}

/// The colours of flags, as bright as the theme's own.
pub fn flag_color(color: betterletter_core::Color, cx: &App) -> Hsla {
    use betterletter_core::Color;
    let theme = cx.theme();
    match color {
        Color::Red => theme.red,
        Color::Orange => theme.red.mix_oklab(theme.yellow, 0.5),
        Color::Yellow => theme.yellow,
        Color::Green => theme.green,
        Color::Blue => theme.blue,
        Color::Purple => theme.magenta,
        Color::Gray => theme.muted_foreground,
    }
}

/// The status colors of badges, alerts and tags.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tone {
    Neutral,
    Info,
    Warning,
    Danger,
}

impl Tone {
    /// Info is the neutral accent, as in @rokartur/ui: the foreground, not a hue.
    fn color(self, theme: &Theme) -> Hsla {
        match self {
            Tone::Neutral => theme.secondary_foreground,
            Tone::Info => theme.foreground,
            Tone::Warning => theme.warning,
            Tone::Danger => theme.danger,
        }
    }
}

/// A panel: cards and the composer field.
pub fn card(cx: &App) -> Div {
    let theme = cx.theme();
    v_flex().rounded(theme.radius_lg).border_1().border_color(theme.border).bg(theme.background).shadow(resting_shadow(cx))
}

/// The room a bar leaves at its right end: none beside the window's own buttons, which reach into the corner.
pub fn bar_end(cx: &App) -> Pixels {
    let buttons = cfg!(target_os = "linux") && cx.button_layout().is_none_or(|layout| layout.right.iter().any(Option::is_some));
    if buttons { px(0.) } else { px(8.) }
}

/// How big the window looks. On Linux its viewport also holds the shadow around it.
pub fn inside(window: &Window) -> Size<Pixels> {
    let (whole, shadow) = (window.viewport_size(), window_paddings(window));
    size(whole.width - shadow.left - shadow.right, whole.height - shadow.top - shadow.bottom)
}

/// Whether a text field has the keyboard, whose keys are letters then and no commands.
pub fn types(window: &Window) -> bool {
    window.context_stack().iter().any(|context| context.contains("Input"))
}

/// What messages are read and written in; `plain` is a text without formatting.
pub fn text_font(plain: bool, cx: &App) -> SharedString {
    let (settings, theme) = (cx.global::<crate::settings::Settings>(), cx.theme());
    if plain && settings.fixed_plain {
        theme.mono_font_family.clone()
    } else if settings.text_font.is_empty() {
        theme.font_family.clone()
    } else {
        settings.text_font.clone().into()
    }
}

/// Over a pane a key moved focus into; `focused` is the pane's own check, so the ring shows only for keyboard focus.
pub fn focus_ring(focused: bool, window: &Window, cx: &App) -> Option<Div> {
    let theme = cx.theme();
    (focused && window.last_input_was_keyboard()).then(|| div().absolute().inset_0().rounded(theme.radius_lg).border_2().border_color(theme.ring))
}

/// A disclosure's chevron: right when closed, down when open, turning between the two over `duration_fast`.
#[derive(IntoElement)]
pub struct Chevron {
    id: ElementId,
    open: bool,
    small: bool,
}

pub fn chevron(id: impl Into<ElementId>, open: bool) -> Chevron {
    Chevron { id: id.into(), open, small: false }
}

impl Chevron {
    /// 14 px, beside 12 px text.
    pub fn small(mut self) -> Chevron {
        self.small = true;
        self
    }
}

impl RenderOnce for Chevron {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let motion = cx.theme().motion_tokens();
        let policy = Transition::new(motion.duration_fast).easing(motion.easing_move.clone());
        let turn = transition(self.id, if self.open { 0.25 } else { 0. }, policy, window, cx);
        let icon = Icon::new(IconName::ChevronRight).flex_none().rotate(percentage(turn));
        if self.small { icon.size_3p5() } else { icon.size_4() }
    }
}

/// A file that goes along with a message, as a pill: a small picture or an icon, and the name. The caller adds the rest.
pub fn chip(file: &betterletter_core::Attached, cx: &App) -> Div {
    let picture = file.mime.starts_with("image/");
    let media = if picture {
        img(file.path.clone()).size(px(22.)).rounded(px(11.)).object_fit(ObjectFit::Cover).into_any_element()
    } else {
        crate::files::icon(&file.mime).size_4().flex_none().text_color(cx.theme().muted_foreground).into_any_element()
    };
    pill(media, file.name.clone(), cx).when(picture, |this| this.pl(px(4.)))
}

/// The pill of a file: `media` before its name.
pub fn pill(media: AnyElement, name: String, cx: &App) -> Div {
    let theme = cx.theme();
    h_flex()
        .h(CONTROL)
        .gap_1p5()
        .max_w(px(280.))
        .pl(px(10.))
        .pr_1()
        .rounded(CONTROL / 2.)
        .border_1()
        .border_color(theme.border)
        .bg(theme.background)
        .text_xs()
        .child(media)
        .child(div().min_w_0().truncate().child(name))
}

/// A row of a menu that says when: the name of one of the times in `dates`, and beside it the time itself.
pub fn timed(name: &'static str, time: SharedString) -> PopupMenuItem {
    let icon: Icon = match name {
        "remind.hour" => icons::AppIcon::Clock.into(),
        "remind.tonight" | "later.evening" => IconName::Moon.into(),
        "remind.monday" | "later.monday" => IconName::Calendar.into(),
        _ => IconName::Sun.into(),
    };
    let name = crate::tr!(name);
    let spoken = format!("{name}, {time}");
    PopupMenuItem::element(move |_, cx| h_flex().w_full().gap_6().justify_between().child(name.clone()).child(div().text_xs().text_color(cx.theme().muted_foreground).child(time.clone())))
        .icon(icon)
        .accessibility_label(spoken)
}

/// Fades `element` in as it first draws, rising `distance_short` into place over `duration_normal`. It sets the
/// element's `top`, so an absolute element goes in a wrapper that carries its place.
pub fn appear<E: Styled + IntoElement + 'static>(id: impl Into<ElementId>, element: E, cx: &App) -> AnyElement {
    if cx.reduce_motion() {
        return element.into_any_element();
    }
    let motion = cx.theme().motion_tokens();
    let (easing, rise) = (motion.easing_enter.clone(), motion.distance_short.0);
    let animation = Animation::new(motion.duration_normal).with_easing(move |progress| easing.sample(progress));
    element.relative().with_animation(id, animation, move |element, shown| element.top(rems(rise * (1. - shown))).opacity(shown)).into_any_element()
}

/// Stands in for what is on its way, once that takes longer than a moment: what is here soon should not flicker.
pub fn patiently(id: impl Into<ElementId>, element: Div) -> AnyElement {
    let late = |progress: f32| ((progress - 0.4) / 0.6).max(0.);
    element.with_animation(id, Animation::new(Duration::from_millis(500)).with_easing(late), |element, shown| element.opacity(shown)).into_any_element()
}

/// The bars that stand where the lines of a text will be, each as wide as its share of the room.
pub fn text_bars(shares: &[f32]) -> Div {
    v_flex().w_full().gap_2().children(shares.iter().map(|share| Skeleton::new().h(px(10.)).w(relative(*share)).rounded_sm()))
}

/// A small icon that tells something about a line: it grows into its place when it comes, and shrinks out of it.
pub fn mark(id: impl Into<ElementId>, icon: Option<Icon>, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
    let id = id.into();
    let shown = motion::folding(id.clone(), icon.is_some(), window, cx);
    let icon = motion::last(id, icon, window, cx).filter(|_| shown > 0.)?;
    Some(h_flex().flex_none().size(px(14.) * shown).justify_center().opacity(shown).child(icon.size(px(14.) * shown)).into_any_element())
}

/// `shadow-resting`: a card at rest.
pub fn resting_shadow(cx: &App) -> Vec<BoxShadow> {
    if cx.theme().is_dark() { vec![shadow(0.18, 0.5, 1.)] } else { vec![shadow(0.035, 0.5, 1.)] }
}

/// `shadow-floating`: menus and popovers.
pub fn floating_shadow(cx: &App) -> Vec<BoxShadow> {
    if cx.theme().is_dark() { vec![shadow(0.34, 11., 28.)] } else { vec![shadow(0.105, 10., 24.), shadow(0.045, 1.5, 5.)] }
}

/// `color-mix(in oklab, color share, base)`, the form @rokartur/ui tints every tone with.
fn tint(color: Hsla, share: f32, base: Hsla) -> Hsla {
    color.mix_oklab(base, share)
}

/// `blur` is the CSS one; GPUI's shader takes the gaussian's deviation, half of it.
fn shadow(alpha: f32, y: f32, blur: f32) -> BoxShadow {
    BoxShadow { color: hsla(0., 0., 0., alpha), offset: point(px(0.), px(y)), blur_radius: px(blur / 2.), spread_radius: px(0.), inset: false }
}

#[cfg(test)]
mod tests {
    use gpui_kit::component::{IconName, v_flex};
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{AppContext as _, Context, IntoElement, ParentElement as _, Render, Role, TestAppContext, Window, px, size};

    use super::{Alert, CONTROL, CONTROL_SMALL, EmptyState, Tone, Variant, button, icon_button, reordered};

    struct Gallery;

    impl Render for Gallery {
        fn render(&mut self, _: &mut Window, _: &mut Context<Gallery>) -> impl IntoElement {
            v_flex()
                .child(button("save", Variant::Primary, "Save"))
                .child(icon_button("close", Variant::Ghost, IconName::Close, "Close"))
                .child(Alert::new("failed", Tone::Danger, "The message was not sent."))
                .child(Alert::new("rate", Tone::Warning, "Offline."))
                .child(EmptyState::new("empty", IconName::Inbox, "No mail yet").description("Write one."))
        }
    }

    #[test]
    fn a_dragged_row_ends_where_it_is_dropped() {
        assert_eq!(reordered(vec![1, 2, 3, 4], 1, Some(3)), [2, 3, 1, 4]);
        assert_eq!(reordered(vec![1, 2, 3, 4], 4, Some(2)), [1, 4, 2, 3]);
        assert_eq!(reordered(vec![1, 2, 3], 1, None), [2, 3, 1]);
        assert_eq!(reordered(vec![1, 2], 9, Some(1)), [9, 1, 2]);
    }

    #[gpui_kit::test]
    fn the_items_keep_their_sizes_names_and_roles(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let window = cx.open_window(size(px(400.), px(600.)), |window, cx| {
            let gallery = cx.new(|_| Gallery);
            gpui_kit::base::Root::new(gallery, window, cx)
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(window.find("save").bounds().size.height, CONTROL);
            let close = window.find("close");
            assert_eq!((close.bounds().size, close.label()), (size(CONTROL_SMALL, CONTROL_SMALL), Some("Close")));
            assert_eq!(window.find("failed").role(), Some(Role::Alert));
            assert_eq!(window.find("rate").role(), Some(Role::Status));
            let (title, description) = (window.find("empty-title").bounds(), window.find("empty-description").bounds());
            assert!(description.top() >= title.bottom());
        })
        .unwrap();
    }
}
