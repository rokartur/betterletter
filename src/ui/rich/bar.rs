//! The bar for the looks of a text: under a letter, and under a signature in the settings.

use std::rc::Rc;

use betterletter_core::Color as Hue;
use betterletter_core::marks::{Side, Touch, Turn};
use gpui_kit::component::button::Button;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Selectable as _, Side as Edge, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::Rich;
use crate::ui::icons::{AppIcon, filled};
use crate::ui::{self, Variant, flag_color};
use crate::{keys, tr};

type Run = Rc<dyn Fn(&mut Rich, &mut Window, &mut Context<Rich>)>;

pub fn round(id: &'static str, icon: impl Into<Icon>, name: SharedString, action: Option<&dyn Action>) -> Button {
    let button = ui::icon_button(id, Variant::Ghost, IconName::Plus, name.clone()).icon(icon.into()).rounded_full();
    match action {
        Some(action) => button.tooltip_with_action(name, action, keys::IN_COMPOSER),
        None => button.tooltip(name),
    }
}

impl Rich {
    /// `more` stands behind the button for links.
    pub fn render_bar(&self, more: impl IntoIterator<Item = AnyElement>, cx: &mut Context<Rich>) -> Stateful<Div> {
        let (look, frame) = (self.look(cx), self.frame(cx));
        let rich = cx.weak_entity();
        let item = move |label: SharedString, icon: Option<Icon>, on: bool, run: Run| {
            let rich = rich.clone();
            let item = PopupMenuItem::new(label).checked(on);
            let item = if let Some(icon) = icon { item.icon(ui::in_menu(icon)) } else { item };
            item.on_click(move |_, window, cx| drop(rich.update(cx, |rich, cx| run(rich, window, cx))))
        };
        let touch = |touch: Touch| -> Run { Rc::new(move |rich, window, cx| rich.touch(touch, window, cx)) };
        let colors = {
            let item = item.clone();
            let own = look.color.map(|hue| flag_color(hue, cx));
            let icon = Icon::new(IconName::Palette).when_some(own, |icon, color| icon.text_color(color));
            round("text-color", icon, tr!("compose.color"), None).dropdown_menu_with_anchor(Anchor::BottomLeft, move |mut menu, _, cx| {
                menu = menu.check_side(Edge::Right);
                for hue in Hue::ALL {
                    menu = menu.item(item(ui::color_name(hue), Some(filled(AppIcon::Circle).text_color(flag_color(hue, cx))), look.color == Some(hue), touch(Touch::Color(Some(hue)))));
                }
                menu.separator().item(item(tr!("compose.no_color"), None, look.color.is_none(), touch(Touch::Color(None))))
            })
        };
        let sizes = {
            let item = item.clone();
            round("text-size", IconName::ALargeSmall, tr!("compose.size"), None).selected(look.size != 0).dropdown_menu_with_anchor(Anchor::BottomLeft, move |mut menu, _, _| {
                for (name, size) in [("compose.small", -1), ("compose.usual", 0), ("compose.big", 1), ("compose.huge", 2)] {
                    menu = menu.item(item(tr!(name), None, look.size == size, touch(Touch::Size(size))));
                }
                menu
            })
        };
        let sides = [("compose.left", AppIcon::TextAlignStart, None), ("compose.center", AppIcon::TextAlignCenter, Some(Side::Center)), ("compose.right", AppIcon::TextAlignEnd, Some(Side::Right))];
        let now = sides.iter().find(|(.., own)| *own == frame.side).map_or(AppIcon::TextAlignStart, |(_, icon, _)| *icon);
        let sides = round("text-align", now, tr!("compose.align"), None).dropdown_menu_with_anchor(Anchor::BottomLeft, move |mut menu, _, _| {
            menu = menu.check_side(Edge::Right);
            for (name, icon, own) in sides {
                menu = menu.item(item(tr!(name), Some(icon.into()), own == frame.side, Rc::new(move |rich, window, cx| rich.turn(Turn::Side(own), window, cx))));
            }
            menu
        });
        let mark = |id: &'static str, icon: AppIcon, name: SharedString, action: Option<&dyn Action>, touch: Touch, cx: &mut Context<Rich>| {
            round(id, icon, name, action).selected(touch.is_on(&look)).on_click(cx.listener(move |this, _, window, cx| this.touch(touch, window, cx)))
        };
        let lines = |id: &'static str, icon: AppIcon, name: SharedString, action: &dyn Action, on: bool, how: Turn, cx: &mut Context<Rich>| {
            round(id, icon, name, Some(action)).selected(on).on_click(cx.listener(move |this, _, window, cx| this.turn(how, window, cx)))
        };
        let (bullets, numbers) = (frame.list.is_some_and(|list| list.number.is_none()), frame.list.is_some_and(|list| list.number.is_some()));
        let line = || div().flex_none().w_px().h_4().mx_1().bg(cx.theme().border);
        let (first, second) = (line(), line());
        h_flex()
            .id("looks")
            .flex_none()
            .flex_wrap()
            .gap_0p5()
            .child(mark("bold", AppIcon::Bold, tr!("command.bold"), Some(&keys::MarkBold), Touch::Bold, cx))
            .child(mark("italic", AppIcon::Italic, tr!("command.italic"), Some(&keys::MarkItalic), Touch::Italic, cx))
            .child(mark("underline", AppIcon::Underline, tr!("command.underline"), Some(&keys::MarkUnderline), Touch::Underline, cx))
            .child(mark("strike", AppIcon::Strikethrough, tr!("compose.strike"), None, Touch::Strike, cx))
            .child(mark("highlight", AppIcon::Highlighter, tr!("compose.highlight"), None, Touch::Highlight, cx))
            .child(colors)
            .child(sizes)
            .child(first)
            .child(sides)
            .child(lines("list", AppIcon::List, tr!("command.list"), &keys::MarkList, bullets, Turn::List { numbers: false }, cx))
            .child(lines("numbers", AppIcon::ListOrdered, tr!("command.numbers"), &keys::MarkNumbers, numbers, Turn::List { numbers: true }, cx))
            .child(lines("quote-more", AppIcon::ListIndentIncrease, tr!("command.quote_more"), &keys::QuoteMore, false, Turn::Quote(1), cx))
            .child(lines("quote-less", AppIcon::ListIndentDecrease, tr!("command.quote_less"), &keys::QuoteLess, false, Turn::Quote(-1), cx))
            .child(second)
            .child(
                round("link", AppIcon::Link, tr!("command.link"), Some(&keys::MarkLink))
                    .selected(self.dress_here(cx).link.is_some())
                    .on_click(cx.listener(|this, _, window, cx| this.ask_link(window, cx))),
            )
            .children(more)
    }
}
