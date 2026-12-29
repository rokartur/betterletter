//! The bar that finds words in a text: a field, how many places there are, the way from one to the next, and in a text
//! being written what to put there instead. What is searched is up to whoever holds the bar.

use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::button::Button;
use gpui_kit::component::input::{Escape, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, Colorize as _, Disableable as _, Icon, IconName, Selectable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::icons::AppIcon;
use super::{BAR, CONTROL_SMALL, Variant, motion};
use crate::{keys, tr};

actions!(betterletter, [ReplaceAll]);

pub enum FindEvent {
    /// The bar is open, maybe with words in it already.
    Opened,
    /// Other words to look for, or none.
    Words,
    /// So many places on.
    Step(isize),
    /// The words at hand give way to the other ones, or all of them do.
    Replace {
        all: bool,
    },
    Closed,
}

pub struct Find {
    field: Entity<InputState>,
    /// What stands there instead; None where nothing can be written.
    other: Option<Entity<InputState>>,
    replacing: bool,
    open: bool,
    /// Which place is at hand, from 0, and how many there are.
    found: (usize, usize),
    /// What had the keyboard before.
    before: Option<FocusHandle>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<FindEvent> for Find {}

impl Focusable for Find {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.field.focus_handle(cx)
    }
}

impl Find {
    pub fn new(writes: bool, window: &mut Window, cx: &mut Context<Find>) -> Find {
        let field = cx.new(|cx| InputState::new(window, cx).placeholder(tr!("find.words")));
        let other = writes.then(|| cx.new(|cx| InputState::new(window, cx).placeholder(tr!("find.instead"))));
        let mut subscriptions = vec![cx.subscribe(&field, |this, _, event: &InputEvent, cx| match event {
            InputEvent::Change => cx.emit(FindEvent::Words),
            InputEvent::PressEnter { shift, .. } => this.go(if *shift { -1 } else { 1 }, cx),
            _ => {}
        })];
        subscriptions.extend(other.as_ref().map(|other| {
            cx.subscribe(other, |_, _, event: &InputEvent, cx| {
                if let InputEvent::PressEnter { .. } = event {
                    cx.emit(FindEvent::Replace { all: false });
                }
            })
        }));
        Find { field, other, replacing: false, open: false, found: (0, 0), before: None, _subscriptions: subscriptions }
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    /// The words to look for; none while the bar is shut.
    pub fn words(&self, cx: &App) -> SharedString {
        if self.open { self.field.read(cx).value() } else { SharedString::default() }
    }

    pub fn instead(&self, cx: &App) -> SharedString {
        self.other.as_ref().map(|other| other.read(cx).value()).unwrap_or_default()
    }

    /// Opens the bar with `words`, or with those looked for last, here or in another app.
    pub fn open(&mut self, words: Option<String>, window: &mut Window, cx: &mut Context<Find>) {
        if !self.open {
            self.open = true;
            self.before = window.focused(cx);
        }
        let last = || if self.field.read(cx).value().is_empty() { shared(cx) } else { None };
        let words = words.filter(|words| !words.trim().is_empty() && !words.trim().contains('\n')).map(|words| words.trim().to_string()).or_else(last);
        self.field.update(cx, |field, cx| {
            if let Some(words) = words {
                field.set_value(words, window, cx);
            }
            field.focus(window, cx);
            field.select_all(window, cx);
        });
        cx.emit(FindEvent::Opened);
        cx.notify();
    }

    pub fn close(&mut self, window: &mut Window, cx: &mut Context<Find>) {
        if !std::mem::take(&mut self.open) {
            return;
        }
        share(self.field.read(cx).value(), cx);
        // The keyboard goes back where it was, if it is still here.
        if self.focus_handle(cx).is_focused(window) || self.other.as_ref().is_some_and(|other| other.focus_handle(cx).is_focused(window)) {
            window.blur(cx);
            if let Some(before) = self.before.take() {
                before.focus(window, cx);
            }
        }
        cx.emit(FindEvent::Closed);
        cx.notify();
    }

    pub fn go(&mut self, by: isize, cx: &mut Context<Find>) {
        share(self.field.read(cx).value(), cx);
        cx.emit(FindEvent::Step(by));
    }

    /// Which place is at hand, from 0, and how many there are.
    pub fn set_found(&mut self, at: usize, count: usize, cx: &mut Context<Find>) {
        if self.found != (at, count) {
            self.found = (at, count);
            cx.notify();
        }
    }
}

impl Render for Find {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Find>) -> impl IntoElement {
        let shown = motion::folding("find-opens", self.open, window, cx);
        if !self.open && shown == 0. {
            return div();
        }
        let theme = cx.theme().clone();
        let (at, count) = self.found;
        let none = count == 0;
        let typed = !self.field.read(cx).value().is_empty();
        let label = if none { tr!("find.none") } else { tr!("find.count", at = at + 1, count = count) };
        let count = typed.then(|| div().flex_none().text_xs().text_color(if none { theme.danger } else { theme.muted_foreground }).child(label));
        let step = |id: &'static str, icon: IconName, name: SharedString, action: Box<dyn Action>, by: isize, cx: &mut Context<Find>| {
            super::icon_button(id, Variant::Ghost, icon, name.clone()).disabled(none).tooltip_with_action(name, &*action, keys::IN_MAIL).on_click(cx.listener(move |this, _, _, cx| this.go(by, cx)))
        };
        let field = super::input(&self.field)
            .h(CONTROL_SMALL)
            .aria_label(tr!("command.find"))
            .prefix(Icon::new(IconName::Search).size_4().text_color(theme.muted_foreground))
            .when_some(count, |field, count| field.suffix(count));
        // Both rows share their room alike, so that the fields are as wide as each other.
        let place = || {
            let mut place = div().flex_1().min_w_0().max_w(px(360.));
            place.style().flex_grow = Some(8.);
            place
        };
        let side = || h_flex().flex_1().flex_basis(px(216.)).gap_1();
        let buttons = side()
            .child(step("find-previous", IconName::ChevronUp, tr!("command.find_previous"), Box::new(keys::FindPrevious), -1, cx))
            .child(step("find-next", IconName::ChevronDown, tr!("command.find_next"), Box::new(keys::FindNext), 1, cx))
            .when(self.other.is_some(), |row| {
                row.child(super::icon_button("find-replace", Variant::Ghost, AppIcon::ArrowRightLeft, tr!("find.replace_mode")).selected(self.replacing).toggled(self.replacing).on_click(cx.listener(
                    |this, _, window, cx| {
                        this.replacing = !this.replacing;
                        let next = if this.replacing { this.other.clone().unwrap_or(this.field.clone()) } else { this.field.clone() };
                        next.update(cx, |field, cx| field.focus(window, cx));
                        cx.notify();
                    },
                )))
            })
            .child(div().ml_auto().child(super::icon_button("find-close", Variant::Ghost, IconName::Close, tr!("find.close")).on_click(cx.listener(|this, _, window, cx| this.close(window, cx)))));
        let row = h_flex().w_full().h(BAR).gap_2().child(place().child(field)).child(buttons);
        let other = self.other.clone().and_then(|other| {
            let replace = |id: &'static str, name: SharedString, all: bool, cx: &mut Context<Find>| {
                Button::new(id).small().outline().label(name).disabled(none).on_click(cx.listener(move |_, _, _, cx| cx.emit(FindEvent::Replace { all })))
            };
            let field = super::input(&other).h(CONTROL_SMALL).aria_label(tr!("find.instead")).prefix(Icon::new(AppIcon::ArrowRightLeft).size_4().text_color(theme.muted_foreground));
            let buttons = side().child(replace("replace-one", tr!("find.replace"), false, cx)).child(replace("replace-all", tr!("find.replace_all"), true, cx));
            let row = h_flex().w_full().pb_2().gap_2().child(place().child(field)).child(buttons);
            motion::folded("replace-opens", self.replacing, row, window, cx)
        });
        let bar = v_flex()
            .id("find")
            .test_support()
            .key_context("Find")
            .w_full()
            .px_4()
            .border_b_1()
            .border_color(theme.border)
            .bg(theme.background)
            .on_action(cx.listener(|this, _: &Escape, window, cx| this.close(window, cx)))
            .on_action(cx.listener(|this, _: &ReplaceAll, _, cx| {
                if this.replacing {
                    cx.emit(FindEvent::Replace { all: true })
                }
            }))
            .child(row)
            .children(other);
        div().flex_none().w_full().child(motion::Reveal::fading("find-fold", shown, bar))
    }
}

/// The colours of a place that was found, as a marker pen leaves it, and of the words there: of the one at hand, or of
/// another.
pub fn marker(at_hand: bool, cx: &App) -> (Hsla, Hsla) {
    let theme = cx.theme();
    let yellow = theme.yellow;
    match (theme.is_dark(), at_hand) {
        (true, true) => (yellow, theme.background),
        // Dim enough for the text to stay white on it.
        (true, false) => (theme.background.mix_oklab(yellow, 0.62), theme.foreground),
        // The yellow of a light theme is made for text and is dark.
        (false, true) => (Hsla { l: 0.56, ..yellow }, theme.foreground),
        (false, false) => (Hsla { l: 0.84, ..yellow }, theme.foreground),
    }
}

/// What another app looked for last: macOS keeps that apart from what was copied.
fn shared(cx: &App) -> Option<String> {
    #[cfg(all(target_os = "macos", not(feature = "driver")))]
    return cx.read_from_find_pasteboard().and_then(|item| item.text()).filter(|text| text.len() < 200 && !text.contains('\n'));
    #[cfg(not(all(target_os = "macos", not(feature = "driver"))))]
    {
        let _ = cx;
        None
    }
}

fn share(words: SharedString, cx: &App) {
    #[cfg(all(target_os = "macos", not(feature = "driver")))]
    if !words.is_empty() {
        cx.write_to_find_pasteboard(ClipboardItem::new_string(words.to_string()));
    }
    #[cfg(not(all(target_os = "macos", not(feature = "driver"))))]
    let _ = (words, cx);
}
