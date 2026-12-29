//! Dialogs as ade draws them: on the raised surface, rounder than the panels under them, with a larger title.

use std::cell::Cell;
use std::rc::Rc;

use betterletter_core::Error;
use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::button::ButtonVariant;
use gpui_kit::component::dialog::{AlertDialog, Dialog, DialogFooter};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, StyledExt as _, WindowExt as _, v_flex};
use gpui_kit::*;

use super::motion::{self, Reveal};
use super::{CONTROL, Variant, button, input};
use crate::errors::explain;
use crate::tr;

fn raised<T: Styled>(dialog: T, cx: &App) -> T {
    let theme = cx.theme();
    dialog.bg(theme.popover).rounded(theme.radius_lg + px(6.))
}

fn heading(title: &SharedString) -> Div {
    div().text_lg().font_medium().child(title.clone())
}

/// A dialog with a title and a width.
pub fn dialog(dialog: Dialog, title: &SharedString, width: Pixels, cx: &App) -> Dialog {
    raised(dialog, cx).title(heading(title)).w(width)
}

/// The buttons under a form: the one that keeps it closes the dialog when `accept` says that all is well.
pub fn buttons(ok: SharedString, accept: impl Fn(&mut Window, &mut App) -> bool + 'static) -> DialogFooter {
    DialogFooter::new().child(button("cancel", Variant::Secondary, tr!("dialog.cancel")).on_click(|_, window, cx| window.close_dialog(cx))).child(button("ok", Variant::Primary, ok).on_click(
        move |_, window, cx| {
            if accept(window, cx) {
                window.close_dialog(cx);
            }
        },
    ))
}

/// An alert dialog with the looks of the others.
pub fn alert(alert: AlertDialog, title: &SharedString, cx: &App) -> AlertDialog {
    raised(alert, cx).title(heading(title))
}

/// Asks before `run`. With `danger` it is something that cannot be taken back, and the keyboard starts on the way out.
pub fn ask(title: impl Into<SharedString>, text: impl Into<SharedString>, ok: impl Into<SharedString>, danger: bool, window: &mut Window, cx: &mut App, run: impl Fn(&mut Window, &mut App) + 'static) {
    let (title, text, ok, run) = (title.into(), text.into(), ok.into(), Rc::new(run));
    window.open_alert_dialog(cx, move |alert, _, cx| {
        let run = run.clone();
        let variant = if danger { ButtonVariant::Danger } else { ButtonVariant::Primary };
        self::alert(alert, &title, cx).description(text.clone()).confirm().ok_text(ok.clone()).cancel_text(tr!("dialog.cancel")).ok_variant(variant).on_ok(move |_, window, cx| {
            run(window, cx);
            true
        })
    });
}

/// A dialog around a form: `save` says whether it may close, `first` puts the keyboard where the typing starts.
#[allow(clippy::too_many_arguments)]
pub fn form<V: Render + 'static>(
    title: SharedString,
    ok: SharedString,
    width: Pixels,
    body: Entity<V>,
    first: impl Fn(&mut Window, &mut App) + 'static,
    save: impl Fn(&mut Window, &mut App) -> bool + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let (fresh, save) = (Cell::new(true), Rc::new(save));
    window.open_dialog(cx, move |bare, window, cx| {
        // The builder runs again whenever the dialog is drawn anew; only the first time may take the focus.
        if fresh.replace(false) {
            first(window, cx);
        }
        let (pressed, clicked) = (save.clone(), save.clone());
        // The ring of a field stands around it, and what scrolls cuts off all that is outside.
        let body = div().id("form-body").max_h(px(526.)).overflow_y_scroll().p(px(3.)).m(px(-3.)).child(body.clone());
        dialog(bare, &title, width, cx).child(body).on_ok(move |_, window, cx| pressed(window, cx)).footer(buttons(ok.clone(), move |window, cx| clicked(window, cx)))
    });
}

/// Why a form was not taken, under all else in it. Its place opens and closes by itself.
pub fn failure(text: Option<SharedString>, window: &mut Window, cx: &mut App) -> Option<Reveal> {
    let color = cx.theme().danger;
    let line = text.map(|text| div().id("failure").test_support().role(Role::Alert).aria_label(text.clone()).pt_3().text_xs().text_color(color).child(text));
    motion::at_times("failure-fold", line, window, cx)
}

/// One line of text to fill in, and what was wrong with it.
struct Naming {
    field: Entity<InputState>,
    label: SharedString,
    failure: Option<SharedString>,
    _typed: Subscription,
}

impl Render for Naming {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Naming>) -> impl IntoElement {
        v_flex().child(input(&self.field).h(CONTROL).aria_label(self.label.clone())).children(failure(self.failure.clone(), window, cx))
    }
}

/// Asks for one line of text, such as a folder's name; `done` gets it trimmed, and never empty. The dialog stays open
/// while `done` cannot take it, and says why.
pub fn ask_name(title: SharedString, label: SharedString, value: &str, ok: SharedString, window: &mut Window, cx: &mut App, done: impl Fn(String, &mut App) -> Result<(), Error> + 'static) {
    let naming = cx.new(|cx| {
        let field = cx.new(|cx| InputState::new(window, cx).default_value(value.to_string()));
        let typed = cx.subscribe(&field, |this: &mut Naming, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) && this.failure.take().is_some() {
                cx.notify();
            }
        });
        Naming { field, label, failure: None, _typed: typed }
    });
    let (own, field) = (naming.clone(), naming.read(cx).field.clone());
    let first = move |window: &mut Window, cx: &mut App| {
        field.update(cx, |field, cx| {
            field.focus(window, cx);
            field.select_all(window, cx);
        });
    };
    let save = move |_: &mut Window, cx: &mut App| {
        let name = own.read(cx).field.read(cx).value().trim().to_string();
        if name.is_empty() {
            return false;
        }
        let taken = done(name, cx);
        own.update(cx, |naming, cx| {
            naming.failure = taken.as_ref().err().map(|error| explain(error).into());
            cx.notify();
        });
        taken.is_ok()
    };
    form(title, ok, px(400.), naming, first, save, window, cx);
}
