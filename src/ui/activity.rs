//! What the app is at: each account and how it is doing, mail on its way in and out of files, and the outbox.

use betterletter_core::engine::{Status, Task as Work, TaskKind, TaskState};
use betterletter_core::{Account, DraftState};
use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::progress::Progress;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _, StyledExt as _, TitleBar, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use rust_i18n::t;

use crate::errors::{explain, in_short, words};
use crate::post::{Post, check_mail, set_offline};
use crate::ui::icons::AppIcon;
use crate::ui::{self, BAR, TEXT, Variant};
use crate::{keys, tr, windows};

/// How an account is doing, in words.
pub fn status_text(status: &Status) -> String {
    match status {
        Status::Connecting => t!("status.connecting").to_string(),
        Status::Busy => t!("status.working").to_string(),
        Status::Online => t!("status.online").to_string(),
        Status::Offline(said) => t!("status.offline_said", said = words(said)).to_string(),
        Status::Paused => t!("status.paused").to_string(),
        Status::Blocked(error) => explain(error),
    }
}

/// The same with an icon before it.
pub fn render_status(status: &Status, cx: &App) -> impl IntoElement + use<> {
    let theme = cx.theme();
    let icon = match status {
        Status::Connecting | Status::Busy => Spinner::new().xsmall().into_any_element(),
        Status::Online => Icon::new(IconName::CircleCheck).size_3p5().text_color(theme.success).into_any_element(),
        Status::Offline(_) | Status::Paused => Icon::new(AppIcon::WifiOff).size_3p5().text_color(theme.muted_foreground).into_any_element(),
        Status::Blocked(_) => Icon::new(IconName::TriangleAlert).size_3p5().text_color(theme.warning).into_any_element(),
    };
    h_flex().items_start().gap_1p5().child(div().flex_none().pt(px(2.)).child(icon)).child(div().min_w_0().child(status_text(status)))
}

/// A line with its name, what else there is to say, and something to do at the end.
pub fn row(id: impl Into<ElementId>, icon: impl Into<Icon>, name: impl Into<SharedString>, about: impl IntoElement, cx: &App) -> Stateful<Div> {
    let theme = cx.theme();
    h_flex()
        .id(id)
        .items_start()
        .w_full()
        .gap_3()
        .py_2p5()
        .child(icon.into().size_4().flex_none().mt(px(2.)).text_color(theme.muted_foreground))
        .child(v_flex().flex_1().min_w_0().gap_0p5().child(div().truncate().text_size(TEXT).font_medium().child(name.into())).child(div().text_xs().text_color(theme.muted_foreground).child(about)))
}

pub fn section(title: SharedString, rows: Vec<AnyElement>, cx: &App) -> Div {
    let theme = cx.theme();
    let border = theme.border;
    let count = rows.len();
    v_flex()
        .gap_1p5()
        .child(div().text_xs().font_medium().text_color(theme.muted_foreground).child(title))
        .child(ui::card(cx).px_3().children(rows.into_iter().enumerate().map(move |(at, row)| div().when(at + 1 < count, |this| this.border_b_1().border_color(border)).child(row))))
}

/// The page of a small window: its bar with the title and what stands beside it, and a body that scrolls.
pub fn page(title: SharedString, buttons: Vec<AnyElement>, body: impl IntoElement, cx: &App) -> Div {
    let theme = cx.theme();
    v_flex()
        .size_full()
        .bg(theme.background)
        .on_action(|_: &keys::CloseWindow, window, _| window.remove_window())
        .child(
            TitleBar::new()
                .h(BAR)
                .pr(ui::bar_end(cx))
                .border_0()
                .bg(theme.background)
                .child(h_flex().flex_1().min_w_0().gap_1().child(div().flex_1().min_w_0().truncate().text_size(TEXT).font_semibold().child(title)).children(buttons)),
        )
        .child(div().id("page").flex_1().min_h_0().overflow_y_scroll().child(div().px_4().pt_1().pb_5().child(body)))
}

struct Activity {
    post: Entity<Post>,
    _news: Subscription,
}

impl Activity {
    fn render_account(&self, account: &Account, cx: &mut Context<Activity>) -> AnyElement {
        let status = self.post.read(cx).status(account.id);
        let id = account.id;
        let action = match &status {
            Status::Blocked(_) => ui::button(("fix", id as u64), Variant::Secondary, tr!("sidebar.fix")).on_click(move |_, _, cx| ui::accounts::fix(id, cx)),
            Status::Paused => ui::button(("online", id as u64), Variant::Secondary, tr!("status.go_online")).on_click(|_, _, cx| set_offline(false, cx)),
            _ => ui::button(("check", id as u64), Variant::Secondary, tr!("activity.check")).on_click(move |_, _, cx| check_mail(Some(id), cx)),
        };
        row(("account", id as u64), AppIcon::Mail, account.title().to_string(), render_status(&status, cx), cx).test_support().child(div().flex_none().child(action.h(px(28.)))).into_any_element()
    }

    fn render_task(&self, task: &Work, cx: &mut Context<Activity>) -> AnyElement {
        let id = task.id;
        let (icon, name) = match task.kind {
            TaskKind::Import => (AppIcon::Import, tr!("task.import", name = task.name)),
            TaskKind::Export => (AppIcon::FileDown, tr!("task.export", name = task.name)),
        };
        let running = task.state == TaskState::Running;
        let share = if task.total > 0 { task.done as f32 / task.total as f32 * 100. } else { 0. };
        let about = match &task.state {
            TaskState::Running if task.total > 0 => t!("activity.of", done = task.done, total = task.total).to_string(),
            TaskState::Running => t!("activity.running").to_string(),
            TaskState::Done => t!("activity.done", count = task.done).to_string(),
            TaskState::Failed(error) => t!("activity.failed", said = in_short(error)).to_string(),
            TaskState::Cancelled => t!("activity.stopped").to_string(),
        };
        let about = v_flex().gap_1().child(about).when(running, |this| this.child(Progress::new(("task", id as usize)).value(share).loading(task.total == 0)));
        let stop = running.then(|| {
            div()
                .flex_none()
                .child(ui::icon_button(("stop", id as usize), Variant::Ghost, IconName::Close, tr!("task.stop")).on_click(cx.listener(move |this, _, _, cx| this.post.read(cx).engine.cancel_task(id))))
        });
        row(("work", id as usize), icon, name, about, cx).children(stop).into_any_element()
    }

    fn render_outbox(&self, cx: &mut Context<Activity>) -> Option<AnyElement> {
        let waiting = self.post.read(cx).outbox.iter().filter(|outgoing| outgoing.state != DraftState::Editing).count();
        let show = ui::button("show-outbox", Variant::Secondary, tr!("toast.open_outbox"))
            .h(px(28.))
            .on_click(|_, _, cx| windows::with_main(cx, |betterletter, window, cx| betterletter.show_outbox(window, cx)));
        (waiting > 0).then(|| row("outbox", AppIcon::MailClock, tr!("place.outbox"), tr!("activity.waiting", count = waiting), cx).child(div().flex_none().child(show)).into_any_element())
    }
}

impl Render for Activity {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Activity>) -> impl IntoElement {
        let post = self.post.read(cx);
        let (accounts, tasks) = (post.accounts.clone(), post.tasks.clone());
        let accounts: Vec<AnyElement> = accounts.iter().map(|account| self.render_account(account, cx)).collect();
        // The newest first.
        let tasks: Vec<AnyElement> = tasks.iter().rev().map(|task| self.render_task(task, cx)).collect();
        let outbox: Vec<AnyElement> = self.render_outbox(cx).into_iter().collect();
        let sections = [(tr!("activity.accounts"), accounts), (tr!("activity.tasks"), tasks), (tr!("activity.sending"), outbox)];
        let body = v_flex().id("activity").test_support().gap_5().children(sections.into_iter().filter(|(_, rows)| !rows.is_empty()).map(|(title, rows)| section(title, rows, cx)));
        let doctor = ui::icon_button("doctor", Variant::Ghost, IconName::Info, tr!("command.connection")).icon(AppIcon::Stethoscope).on_click(|_, _, cx| ui::doctor::open(cx));
        let check = ui::icon_button("check-all", Variant::Ghost, IconName::RefreshCw, tr!("command.check_mail")).on_click(|_, _, cx| check_mail(None, cx));
        page(tr!("command.activity"), vec![doctor.into_any_element(), check.into_any_element()], body, cx)
    }
}

pub fn open(cx: &mut App) {
    let build = |_: &mut Window, cx: &mut App| {
        cx.new(|cx| {
            let post = Post::of(cx);
            let news = cx.observe(&post, |_, _, cx| cx.notify());
            Activity { post, _news: news }
        })
    };
    windows::open_one("activity", tr!("command.activity"), size(px(520.), px(520.)), cx, build, |_, _, _| {});
}
