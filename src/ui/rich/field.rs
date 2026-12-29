//! The field as it is put into a window: its menu, and the keys it understands better than the kit does.

use std::rc::Rc;

use betterletter_core::marks::{Touch, Turn};
use gpui_kit::base::actions::{SelectLeft, SelectRight};
use gpui_kit::component::input::{
    Backspace, Copy, Cut, DeleteToBeginningOfLine, DeleteToPreviousWordStart, Indent, IndentInline, MoveLeft, MoveToPreviousWord, Outdent, OutdentInline, Paste, Redo, SelectToNextWordEnd,
    SelectToPreviousWordStart, Undo,
};
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::Rich;
use super::draw::{Layer, Look, Menu};
use crate::ui;
use crate::ui::icons::AppIcon;
use crate::{keys, tr};

type More = Rc<dyn Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu>;

#[derive(IntoElement)]
pub struct RichField {
    rich: Entity<Rich>,
    name: SharedString,
    font: SharedString,
    size: Pixels,
    line: Pixels,
    more: Option<More>,
    open: Option<Look>,
    menu: Option<Menu>,
}

impl RichField {
    pub fn new(rich: &Entity<Rich>, name: SharedString, font: SharedString, size: Pixels, line: Pixels) -> RichField {
        RichField { rich: rich.clone(), name, font, size, line, more: None, open: None, menu: None }
    }

    /// What the menu of the words offers besides.
    pub fn more(mut self, more: impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static) -> Self {
        self.more = Some(Rc::new(more));
        self
    }

    /// What a double click on a picture does, and its menu.
    pub fn pictures(mut self, open: impl Fn(&str, &mut Window, &mut App) + 'static, menu: impl Fn(&str, PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static) -> Self {
        self.open = Some(Rc::new(open));
        self.menu = Some(Rc::new(menu));
        self
    }
}

/// Gives a key to the text before the kit's field gets it; what `run` does not take goes on to that.
fn take<A: Action>(field: Div, rich: &Entity<Rich>, run: impl Fn(&mut Rich, &A, &mut Window, &mut Context<Rich>) -> bool + 'static) -> Div {
    let rich = rich.clone();
    field.capture_action(move |action: &A, window, cx| {
        if rich.update(cx, |rich, cx| run(rich, action, window, cx)) {
            cx.stop_propagation();
        }
    })
}

fn keys(field: Div, rich: &Entity<Rich>) -> Div {
    let field = take(field, rich, Rich::enter);
    let field = take(field, rich, |rich, _: &Backspace, window, cx| rich.back(window, cx));
    let field = take(field, rich, |rich, _: &DeleteToBeginningOfLine, window, cx| rich.back(window, cx));
    let field = take(field, rich, |rich, _: &DeleteToPreviousWordStart, window, cx| rich.back(window, cx));
    let field = take(field, rich, |rich, _: &MoveLeft, _, cx| rich.leave_left(cx));
    let field = take(field, rich, |rich, _: &MoveToPreviousWord, _, cx| rich.leave_left(cx));
    let field = take(field, rich, |rich, _: &SelectLeft, _, cx| rich.choose_over(true, cx));
    let field = take(field, rich, |rich, _: &SelectToPreviousWordStart, _, cx| rich.choose_over(true, cx));
    let field = take(field, rich, |rich, _: &SelectRight, _, cx| rich.choose_over(false, cx));
    let field = take(field, rich, |rich, _: &SelectToNextWordEnd, _, cx| rich.choose_over(false, cx));
    let field = take(field, rich, |rich, _: &IndentInline, window, cx| rich.level(1, window, cx));
    let field = take(field, rich, |rich, _: &OutdentInline, window, cx| rich.level(-1, window, cx));
    let field = take(field, rich, |rich, _: &Indent, window, cx| rich.level(1, window, cx));
    let field = take(field, rich, |rich, _: &Outdent, window, cx| rich.level(-1, window, cx));
    let field = take(field, rich, |rich, _: &Copy, _, cx| rich.copy(cx));
    let field = take(field, rich, |rich, _: &Cut, window, cx| rich.cut(window, cx));
    let field = take(field, rich, |rich, _: &Paste, window, cx| rich.paste(window, cx));
    let field = take(field, rich, |rich, _: &Undo, window, cx| {
        rich.step_back(false, window, cx);
        true
    });
    take(field, rich, |rich, _: &Redo, window, cx| {
        rich.step_back(true, window, cx);
        true
    })
}

/// The commands for the looks, which the menus and the keys of a letter have.
fn commands(field: Div, rich: &Entity<Rich>) -> Div {
    fn on<A: Action>(field: Div, rich: &Entity<Rich>, run: impl Fn(&mut Rich, &mut Window, &mut Context<Rich>) + 'static) -> Div {
        let rich = rich.clone();
        field.on_action(move |_: &A, window, cx| rich.update(cx, |rich, cx| run(rich, window, cx)))
    }
    let field = on::<keys::MarkBold>(field, rich, |rich, window, cx| rich.touch(Touch::Bold, window, cx));
    let field = on::<keys::MarkItalic>(field, rich, |rich, window, cx| rich.touch(Touch::Italic, window, cx));
    let field = on::<keys::MarkUnderline>(field, rich, |rich, window, cx| rich.touch(Touch::Underline, window, cx));
    let field = on::<keys::MarkLink>(field, rich, Rich::ask_link);
    let field = on::<keys::MarkList>(field, rich, |rich, window, cx| rich.turn(Turn::List { numbers: false }, window, cx));
    let field = on::<keys::MarkNumbers>(field, rich, |rich, window, cx| rich.turn(Turn::List { numbers: true }, window, cx));
    let field = on::<keys::QuoteMore>(field, rich, |rich, window, cx| rich.turn(Turn::Quote(1), window, cx));
    let field = on::<keys::QuoteLess>(field, rich, |rich, window, cx| rich.turn(Turn::Quote(-1), window, cx));
    let field = on::<keys::PasteQuoted>(field, rich, Rich::paste_quoted);
    on::<keys::PasteBare>(field, rich, Rich::paste_bare)
}

impl RenderOnce for RichField {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let RichField { rich, name, font, size, line, more, open, menu } = self;
        let (field, writing, proof, plain) = {
            let own = rich.read(cx);
            (own.field.clone(), own.writing.clone(), own.proof.clone(), own.is_plain())
        };
        let field = ui::editor(&field)
            .look(|text| text.aria_label(name))
            .writing(writing)
            .proof(&proof)
            .more(move |menu, window, cx| {
                let menu = menu
                    .when(!plain, |menu| menu.item(PopupMenuItem::new(tr!("command.paste_bare")).icon(ui::in_menu(AppIcon::ClipboardType)).action(Box::new(keys::PasteBare))))
                    .item(PopupMenuItem::new(tr!("command.paste_quoted")).icon(ui::in_menu(AppIcon::Quote)).action(Box::new(keys::PasteQuoted)))
                    .when(!plain, |menu| menu.separator().item(PopupMenuItem::new(tr!("command.link")).icon(ui::in_menu(AppIcon::Link)).action(Box::new(keys::MarkLink))));
                if let Some(more) = &more { more(menu, window, cx) } else { menu }
            })
            .px_0()
            .py_0()
            .font_family(font.clone())
            .text_size(size)
            .line_height(line)
            .h_full();
        let layer = Layer { rich: rich.clone(), field: field.into_any_element(), font, size, line, open, menu };
        commands(keys(div(), &rich), &rich).size_full().child(layer)
    }
}
