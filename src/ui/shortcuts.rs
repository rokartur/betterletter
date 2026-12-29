//! Every shortcut at a glance, in a dialog over the window.

use betterletter_core::store::fold;
use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::{ActiveTheme as _, IconName, StyledExt as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::*;

use crate::keys::{COMMANDS, Command, Group, Overrides};
use crate::post::Post;
use crate::ui::{self, CONTROL, TEXT, Variant};
use crate::{keys, tr};

struct Sheet {
    typed: Entity<InputState>,
    overrides: Overrides,
    _typing: Subscription,
}

impl Sheet {
    fn new(window: &mut Window, cx: &mut Context<Sheet>) -> Sheet {
        let typed = cx.new(|cx| InputState::new(window, cx).placeholder(tr!("shortcuts.search")).clean_on_escape());
        let typing = cx.subscribe(&typed, |_, _, event: &InputEvent, cx| {
            if let InputEvent::Change = event {
                cx.notify();
            }
        });
        Sheet { overrides: keys::read(&Post::of(cx).read(cx).home), typed, _typing: typing }
    }

    fn render_command(&self, command: &Command, cx: &App) -> impl IntoElement + use<> {
        let os = cx.platform_info().os;
        let strokes: Vec<Kbd> = keys::keys(command, &self.overrides).into_iter().filter_map(|key| Keystroke::parse_with_os(key, os).ok()).map(Kbd::new).collect();
        h_flex().min_h(px(28.)).gap_3().child(div().flex_1().min_w_0().truncate().child(command.name())).child(h_flex().flex_none().gap_1().children(strokes))
    }

    fn render_group(&self, group: Group, wanted: &str, cx: &App) -> Option<Div> {
        let fits = |command: &&Command| {
            let keys = keys::keys(command, &self.overrides);
            let shown = keys.iter().map(|key| keys::shown(key, cx).to_lowercase()).collect::<Vec<_>>().join(" ");
            // Without a search only what has a key belongs on the sheet.
            if wanted.is_empty() { !keys.is_empty() } else { fold(&command.name()).contains(wanted) || shown.contains(wanted) }
        };
        let rows: Vec<_> = COMMANDS.iter().filter(|command| command.group == group).filter(fits).map(|command| self.render_command(command, cx)).collect();
        (!rows.is_empty()).then(|| v_flex().gap_1().child(div().pb_1().text_xs().font_medium().text_color(cx.theme().muted_foreground).child(group.name())).children(rows))
    }
}

impl Render for Sheet {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Sheet>) -> impl IntoElement {
        let wanted = fold(self.typed.read(cx).value().trim());
        let column = |groups: &[Group], cx: &App| v_flex().flex_1().min_w_0().gap_5().children(groups.iter().filter_map(|group| self.render_group(*group, &wanted, cx)).collect::<Vec<_>>());
        let (left, right) = (column(&[Group::Messages, Group::Reading], cx), column(&[Group::Mailboxes, Group::Writing, Group::View, Group::General], cx));
        v_flex()
            .id("shortcuts")
            .test_support()
            .gap_4()
            .text_size(TEXT)
            .child(ui::input(&self.typed).h(CONTROL).prefix(IconName::Search).cleanable(true).aria_label(tr!("shortcuts.search")))
            .child(div().id("shortcut-lines").h(px(440.)).overflow_y_scroll().pr_2().child(h_flex().items_start().gap_8().child(left).child(right)))
    }
}

pub fn show(window: &mut Window, cx: &mut App) {
    let sheet = cx.new(|cx| Sheet::new(window, cx));
    let first = std::cell::Cell::new(true);
    window.open_dialog(cx, move |dialog, window, cx| {
        if first.replace(false) {
            let typed = sheet.read(cx).typed.clone();
            typed.update(cx, |typed, cx| typed.focus(window, cx));
        }
        let change = ui::button("change-shortcuts", Variant::Secondary, tr!("shortcuts.change")).on_click(|_, window, cx| {
            window.close_dialog(cx);
            ui::settings::open(ui::settings::Page::Shortcuts, cx);
        });
        ui::dialog(dialog, &tr!("command.shortcuts"), px(780.), cx)
            .child(sheet.clone())
            .footer(DialogFooter::new().child(change).child(ui::button("ok", Variant::Primary, tr!("dialog.done")).on_click(|_, window, cx| window.close_dialog(cx))))
    });
}
