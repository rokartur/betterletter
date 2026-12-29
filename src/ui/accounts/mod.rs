//! Accounts: adding one, putting one right, and what there is to know of one.

mod form;
mod help;
mod info;
mod servers;

use betterletter_core::{Account, AccountId};
use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::{ActiveTheme as _, StyledExt as _, TitleBar, v_flex};
use gpui_kit::*;

pub use form::{AccountForm, Done};
pub use info::{open as info, server_text};

use crate::post::{Post, account_name};
use crate::ui::{BAR, TEXT};
use crate::{keys, tr, windows};

/// The form in a window of its own, which closes when it is done.
struct AccountWindow {
    form: Entity<AccountForm>,
    title: SharedString,
    _events: Subscription,
}

impl AccountWindow {
    fn new(account: Option<Account>, title: SharedString, window: &mut Window, cx: &mut Context<AccountWindow>) -> AccountWindow {
        let form = cx.new(|cx| AccountForm::new(account, window, cx));
        let events = cx.subscribe_in(&form, window, |_, _, _: &Done, window, _| window.remove_window());
        AccountWindow { form, title, _events: events }
    }
}

impl Render for AccountWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<AccountWindow>) -> impl IntoElement {
        let theme = cx.theme();
        v_flex()
            .size_full()
            .bg(theme.background)
            .on_action(|_: &keys::CloseWindow, window, _| window.remove_window())
            .child(
                TitleBar::new().h(BAR).pr(crate::ui::bar_end(cx)).border_0().bg(theme.background).child(div().flex_1().min_w_0().truncate().text_size(TEXT).font_semibold().child(self.title.clone())),
            )
            .child(div().id("account-page").flex_1().min_h_0().overflow_y_scroll().track_scroll(self.form.read(cx).scroll()).child(div().px_6().pt_2().pb_6().child(self.form.clone())))
    }
}

fn open(of: Option<AccountId>, cx: &mut App) {
    let key = of.map_or_else(|| "add-account".to_string(), |id| format!("account-{id}"));
    let account = of.and_then(|id| Post::of(cx).read(cx).account(id).cloned());
    let title = account.as_ref().map_or_else(|| tr!("account.add_title"), |account| account_name(account).into());
    let name = title.clone();
    windows::open_one(key, name, size(px(480.), px(620.)), cx, move |window, cx| cx.new(|cx| AccountWindow::new(account, title, window, cx)), |_, _, _| {});
}

/// Adds an account; while there is none, the main window itself asks for the first.
pub fn add(cx: &mut App) {
    if Post::of(cx).read(cx).is_new(cx) {
        return windows::with_main(cx, |betterletter, window, cx| betterletter.focus_list(window, cx));
    }
    open(None, cx);
}

/// Shows how an account signs in and where, to put right what does not work.
pub fn fix(id: AccountId, cx: &mut App) {
    open(Some(id), cx);
}

/// A name over a field.
fn field(name: SharedString, input: impl IntoElement) -> Div {
    v_flex().gap_1p5().child(div().text_xs().font_medium().child(name)).child(input)
}

/// What is said under a field.
fn note(text: SharedString, cx: &App) -> Div {
    div().text_xs().text_color(cx.theme().muted_foreground).child(text)
}

/// The steps of something the user does elsewhere, and the way there.
fn steps(id: &'static str, steps: impl IntoIterator<Item = SharedString>, cx: &App) -> impl ParentElement + IntoElement {
    let theme = cx.theme();
    let muted = theme.muted_foreground;
    let border = theme.border;
    let lines = steps.into_iter().enumerate().map(move |(at, step)| {
        let number = div()
            .flex_none()
            .size(px(18.))
            .mt_px()
            .rounded_full()
            .border_1()
            .border_color(border)
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(10.))
            .text_color(muted)
            .child((at + 1).to_string());
        div().flex().items_start().gap_2().child(number).child(div().flex_1().min_w_0().child(step))
    });
    v_flex().id(id).test_support().p_3().gap_2().rounded(theme.radius).border_1().border_color(theme.border).bg(theme.muted.opacity(0.4)).text_size(TEXT).children(lines)
}
