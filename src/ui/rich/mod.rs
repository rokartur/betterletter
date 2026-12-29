//! The field a letter is written in. Bold words are bold in it, items have bullets, quotes a bar, and pictures stand where
//! they will be read. What says so are the marks of `betterletter_core::marks`, which take no room among the letters; this
//! keeps them right while the kit's field only sees a text that changes.

mod bar;
mod clipboard;
mod draw;
mod field;
mod history;
mod link;

use std::cell::RefCell;
use std::collections::HashMap;
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;

use betterletter_core::marks::{self, Dress, Edit, Frame, Look, OBJECT, Text, Touch, Turn};
use gpui_kit::component::Theme;
use gpui_kit::component::input::{EditorState, Enter, InputEvent, Spacer, SpacerProvider, TextDecoration, TextDecorationCollection};
use gpui_kit::*;

use super::Proof;
use crate::spelling::{self, Writing};

pub use bar::round;
pub use draw::Palette;
pub use field::RichField;
use history::{History, Kind, Span, difference};

pub enum RichEvent {
    /// The text is another one now.
    Change,
    /// The keys that send a message were pressed in it.
    Send,
    Focus,
    Blur,
}

/// The files of the pictures by their Content-IDs, each with how large it is by itself.
type Pictures = HashMap<String, (PathBuf, Size<f32>)>;

/// The text as the kit's field holds it, for all that draws around it.
pub(super) struct Sheet {
    /// The text with the spaces that put lines in the middle or at the right.
    raw: String,
    read: Text,
    pictures: Pictures,
    font: SharedString,
    size: Pixels,
    line: Pixels,
    /// How wide a row can be; nothing before the first drawing.
    room: Pixels,
}

pub struct Rich {
    field: Entity<EditorState>,
    writing: Writing,
    proof: Entity<Proof>,
    /// What is kept and sent.
    text: SharedString,
    sheet: Rc<RefCell<Sheet>>,
    /// The words the find bar found. Of two marks on a word the kit draws the one it knew first, so this one comes first.
    hits: TextDecorationCollection,
    looks: TextDecorationCollection,
    /// What was chosen before the change that is about to be read.
    chosen: Span,
    /// How the next letters look, when that is not the way of those before them.
    typing: Option<Dress>,
    history: History,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<RichEvent> for Rich {}

impl Focusable for Rich {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.field.read(cx).focus_handle(cx)
    }
}

/// Makes room under the lines with pictures.
struct Rooms(Rc<RefCell<Sheet>>);

impl SpacerProvider for Rooms {
    fn spacers(&self, lines: Range<usize>, _: &App) -> Vec<Spacer> {
        let sheet = self.0.borrow();
        lines.filter_map(|line| Some(Spacer::below(line, draw::rows_under(&sheet, line).filter(|rows| *rows > 0)?))).collect()
    }
}

impl Rich {
    pub fn new(text: &str, writing: Writing, placeholder: SharedString, window: &mut Window, cx: &mut Context<Rich>) -> Rich {
        let sheet = Rc::new(RefCell::new(Sheet { raw: String::new(), read: Text::default(), pictures: HashMap::new(), font: SharedString::default(), size: px(14.), line: px(21.), room: px(0.) }));
        let field = cx.new(|cx| {
            let state = EditorState::new(window, cx)
                .line_number(false)
                .indent_guides(false)
                .folding(false)
                .soft_wrap(true)
                .auto_close(false)
                .smart_indent(false)
                .match_brackets(false)
                .searchable(false)
                .placeholder(placeholder);
            let mut state = spelling::checked(state, &writing, cx);
            state.set_spacer_provider(Some(Rc::new(Rooms(sheet.clone()))), cx);
            state
        });
        let marks = |cx: &mut Context<Rich>| field.update(cx, |field, cx| field.create_decorations_collection(Vec::new(), cx));
        let hits = marks(cx);
        let proof = Proof::new(&field, writing.clone(), cx);
        let looks = marks(cx);
        let subscriptions = vec![
            cx.subscribe_in(&field, window, |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::Change => this.follow(window, cx),
                InputEvent::PressEnter { secondary: true, .. } => cx.emit(RichEvent::Send),
                InputEvent::PressEnter { .. } => {}
                InputEvent::Focus => cx.emit(RichEvent::Focus),
                InputEvent::Blur => cx.emit(RichEvent::Blur),
            }),
            cx.observe(&field, |this, _, cx| this.seen(cx)),
            cx.observe_global::<Theme>(|this, cx| this.dress(cx)),
            cx.observe_global::<spelling::Words>(|this, cx| spelling::check_again(&this.field, &this.writing, cx)),
        ];
        let mut rich =
            Rich { field, writing, proof, text: SharedString::default(), sheet, hits, looks, chosen: Span::default(), typing: None, history: History::default(), _subscriptions: subscriptions };
        rich.set(text, window, cx);
        rich
    }

    /// The text with its marks, each only where something changes.
    pub fn text(&self) -> SharedString {
        self.text.clone()
    }

    pub fn is_plain(&self) -> bool {
        self.writing.is_plain()
    }

    /// The same as the field holds it, which is what every range here is about.
    pub fn raw(&self) -> String {
        self.sheet.borrow().raw.clone()
    }

    pub fn selected(&self, cx: &App) -> Range<usize> {
        self.field.read(cx).selected_range()
    }

    /// The words that are chosen, without their marks.
    pub fn selected_words(&self, cx: &App) -> String {
        marks::strip(&self.field.read(cx).selected_text().to_string()).replace(OBJECT, "")
    }

    pub fn is_focused(&self, window: &Window, cx: &App) -> bool {
        self.field.read(cx).focus_handle(cx).contains_focused(window, cx)
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Rich>) {
        self.field.update(cx, |field, cx| field.focus(window, cx));
    }

    /// The caret goes before the first word.
    pub fn focus_start(&mut self, window: &mut Window, cx: &mut Context<Rich>) {
        let start = self.sheet.borrow().read.ahead(marks::At::default());
        self.choose(start..start, cx);
        self.focus(window, cx);
    }

    pub fn choose(&mut self, range: Range<usize>, cx: &mut Context<Rich>) {
        self.field.update(cx, |field, cx| field.set_selected_range(range, cx));
    }

    /// Where the menu was called up, or the caret is.
    pub fn menu_place(&self, cx: &App) -> usize {
        let field = self.field.read(cx);
        field.context_menu_offset().unwrap_or(field.cursor())
    }

    /// How many rows it takes, the room for its pictures included.
    pub fn rows(&self, cx: &App) -> usize {
        self.field.read(cx).display_map().display_row_count()
    }

    /// Another text altogether, with nothing to take back in it.
    pub fn set(&mut self, text: &str, window: &mut Window, cx: &mut Context<Rich>) {
        let read = self.taken(text);
        self.history = History::default();
        self.typing = None;
        let chosen = self.chosen;
        self.show(read, chosen, false, window, cx);
    }

    /// Reads a text and keeps it in its own form.
    fn taken(&mut self, text: &str) -> Text {
        let mut read = if self.is_plain() { Text::plain(text) } else { Text::read(text) };
        self.text = read.write().into();
        read
    }

    /// Changes the text as one step to take back, with `select` of it chosen.
    pub fn put(&mut self, new: &str, select: Range<usize>, window: &mut Window, cx: &mut Context<Rich>) {
        self.adopt(new, select, Kind::Other, false, window, cx);
    }

    /// Changes what stands around the caret, which stays where it is.
    pub fn put_beside(&mut self, new: &str, window: &mut Window, cx: &mut Context<Rich>) {
        let read = Text::read(new);
        let at = read.ahead(self.chosen.0.min(read.end()));
        self.put(new, at..at, window, cx);
    }

    fn adopt(&mut self, new: &str, select: Range<usize>, kind: Kind, reversed: bool, window: &mut Window, cx: &mut Context<Rich>) {
        let was = self.text.clone();
        let after = Text::read(new).span(&select);
        let read = self.taken(new);
        if was != self.text {
            self.history.note(&was, &self.text, (self.chosen, after), kind, cx.background_executor().now());
            cx.emit(RichEvent::Change);
        }
        self.typing = None;
        self.show(read, after, reversed, window, cx);
    }

    /// Has the field show a text, touching only what differs from what it holds.
    fn show(&mut self, mut read: Text, (from, to): Span, reversed: bool, window: &mut Window, cx: &mut Context<Rich>) {
        let raw = {
            let sheet = self.sheet.borrow();
            read.write_padded(|line| draw::pad(line, &sheet, window))
        };
        let end = read.end();
        let (from, to) = (from.min(end), to.min(end));
        let select = if from == to { read.ahead(from)..read.ahead(from) } else { read.ahead(from)..read.ahead(to) };
        let has_pictures = raw.contains(OBJECT) || self.sheet.borrow().raw.contains(OBJECT);
        {
            let mut sheet = self.sheet.borrow_mut();
            (sheet.raw, sheet.read) = (raw, read);
        }
        self.chosen = (from, to);
        let sheet = self.sheet.clone();
        self.field.update(cx, |field, cx| {
            let old = field.value();
            let (place, new) = {
                let sheet = sheet.borrow();
                let (place, new) = difference(&old, &sheet.raw);
                (place, new.to_string())
            };
            if !place.is_empty() || !new.is_empty() {
                field.replace_ranges([(place, new)], window, cx);
            }
            if field.selected_range() != select || field.selections().len() > 1 {
                field.set_selected_range_with_direction(select, reversed, cx);
            }
            if has_pictures {
                field.refresh_spacers(cx);
            }
        });
        self.dress(cx);
        cx.notify();
    }

    /// The field has another text than the one it was given: something was typed.
    fn follow(&mut self, window: &mut Window, cx: &mut Context<Rich>) {
        let field = self.field.read(cx);
        if field.is_composing() {
            return;
        }
        let (now, caret, raw) = (field.value(), field.cursor(), self.raw());
        let Some(edit) = Edit::between(&raw, &now, caret) else { return };
        let kind = if edit.new == 0 { Kind::Erasing } else { Kind::Typing };
        if self.is_plain() {
            let caret = marks::strip(&now[..caret]).len();
            return self.adopt(&marks::strip(&now), caret..caret, kind, false, window, cx);
        }
        let erased = (edit.new == 0).then(|| self.sheet.borrow().read.first_in(edit.old.clone()).map(|run| run.dress.look)).flatten();
        let typed = now.get(caret.saturating_sub(edit.new)..caret).is_some_and(|new| new.chars().count() == 1) && edit.old.is_empty();
        let (text, at) = marks::settle(&raw, &[edit], &now, self.typing.as_ref(), caret);
        self.adopt(&text, at..at, kind, false, window, cx);
        // What is typed in place of erased words looks like them.
        if let Some(look) = erased {
            self.go_on_as(look, cx);
        }
        if typed && let Some((text, at, dress)) = marks::formed(&text, at) {
            self.adopt(&text, at..at, Kind::Other, false, window, cx);
            self.typing = Some(dress);
        }
    }

    /// The next letters look like this, unless they would anyway.
    fn go_on_as(&mut self, look: Look, cx: &App) {
        if look != self.look(cx) {
            self.typing = Some(Dress { look, link: None });
        }
    }

    /// The field was drawn, scrolled, or its caret moved.
    fn seen(&mut self, cx: &mut Context<Rich>) {
        cx.notify();
        let sheet = self.sheet.clone();
        let sheet = sheet.borrow();
        let field = self.field.read(cx);
        if field.is_composing() || *field.text() != *sheet.raw.as_str() {
            return;
        }
        let range = field.selected_range();
        let chosen = sheet.read.span(&range);
        if chosen != self.chosen {
            self.history.close();
            (self.chosen, self.typing) = (chosen, None);
        }
        // Between a bullet and the words before it there is no place for a caret.
        let home = sheet.read.ahead(chosen.0);
        if range.is_empty() && range.start != home {
            drop(sheet);
            self.choose(home..home, cx);
        }
    }

    /// Gives the letters of the field their looks.
    fn dress(&mut self, cx: &mut Context<Rich>) {
        let palette = Palette::of(cx);
        let looks: Vec<TextDecoration> = if self.is_plain() { Vec::new() } else { draw::looks(&self.sheet.borrow().read, &palette) };
        self.looks.set(looks, cx);
    }

    /// The field has another width or font: what stands in the middle or holds a picture goes where it belongs now.
    fn refit(&mut self, window: &mut Window, cx: &mut Context<Rich>) {
        let field = self.field.read(cx);
        if field.is_composing() || *field.text() != *self.sheet.borrow().raw.as_str() {
            return;
        }
        let (scroll, reversed, read) = (field.scroll_offset(), field.is_selection_reversed(), self.sheet.borrow().read.clone());
        self.show(read, self.chosen, reversed, window, cx);
        self.field.update(cx, |field, cx| field.set_scroll_offset(scroll, cx));
    }

    pub fn set_pictures(&mut self, files: Vec<(String, PathBuf)>, window: &mut Window, cx: &mut Context<Rich>) {
        let mut sheet = self.sheet.borrow_mut();
        if files.len() == sheet.pictures.len() && files.iter().all(|(cid, path)| sheet.pictures.get(cid).is_some_and(|(own, _)| own == path)) {
            return;
        }
        let known = std::mem::take(&mut sheet.pictures);
        sheet.pictures = files
            .into_iter()
            .map(|(cid, path)| {
                let size = known.get(&cid).filter(|(own, _)| *own == path).map_or_else(|| draw::size_of(&path), |(_, size)| *size);
                (cid, (path, size))
            })
            .collect();
        drop(sheet);
        let rich = cx.weak_entity();
        window.defer(cx, move |window, cx| drop(rich.update(cx, |rich, cx| rich.refit(window, cx))));
    }

    /// Paints the places the find bar found.
    pub fn mark_hits(&mut self, marks: Vec<TextDecoration>, cx: &mut Context<Rich>) {
        self.hits.set(marks, cx);
    }

    // What the text looks like, and changing it.

    /// How the chosen words look, or those typed next.
    pub fn look(&self, cx: &App) -> Look {
        if self.is_plain() { Look::default() } else { self.dress_here(cx).look }
    }

    fn dress_here(&self, cx: &App) -> Dress {
        let read = &self.sheet.borrow().read;
        let (from, to) = read.span(&self.selected(cx));
        self.typing.clone().unwrap_or_else(|| read.dress(from, to))
    }

    /// What the chosen lines have in common.
    pub fn frame(&self, cx: &App) -> Frame {
        let read = &self.sheet.borrow().read;
        let (from, to) = read.span(&self.selected(cx));
        read.frame(from, to)
    }

    pub fn touch(&mut self, touch: Touch, window: &mut Window, cx: &mut Context<Rich>) {
        self.focus(window, cx);
        if self.is_plain() || self.frame(cx).code {
            return;
        }
        let range = self.selected(cx);
        if range.is_empty() {
            let mut dress = self.dress_here(cx);
            let on = !touch.is_switch() || !touch.is_on(&dress.look);
            dress.look = touch.change(dress.look, on);
            self.typing = Some(dress);
            return cx.notify();
        }
        let reversed = self.field.read(cx).is_selection_reversed();
        let (new, select) = marks::toggle(&self.raw(), range, touch);
        self.adopt(&new, select, Kind::Other, reversed, window, cx);
    }

    pub fn turn(&mut self, how: Turn, window: &mut Window, cx: &mut Context<Rich>) {
        self.focus(window, cx);
        let (raw, range) = (self.raw(), self.selected(cx));
        if !self.is_plain() {
            let reversed = self.field.read(cx).is_selection_reversed();
            let (new, select) = marks::turn(&raw, range, how);
            return self.adopt(&new, select, Kind::Other, reversed, window, cx);
        }
        // In a plain text the signs are words of it.
        let lines = raw[..range.start].rfind('\n').map_or(0, |at| at + 1)..raw[range.end..].find('\n').map_or(raw.len(), |at| range.end + at);
        let dressed = marks::from_plain(&raw[lines.clone()]);
        let turned = marks::bare(&marks::turn(&dressed, 0..dressed.len(), how).0);
        let end = lines.start + turned.len();
        let select = if range.is_empty() { end..end } else { lines.start..end };
        self.put(&format!("{}{turned}{}", &raw[..lines.start], &raw[lines.end..]), select, window, cx);
    }

    /// Puts a text in the place of what is chosen.
    pub fn insert(&mut self, piece: &str, window: &mut Window, cx: &mut Context<Rich>) {
        let (new, caret) = self.with(self.selected(cx), piece);
        self.put(&new, caret..caret, window, cx);
    }

    fn with(&self, range: Range<usize>, piece: &str) -> (String, usize) {
        let raw = self.raw();
        if self.is_plain() { (format!("{}{piece}{}", &raw[..range.start], &raw[range.end..]), range.start + piece.len()) } else { marks::insert(&raw, range, piece) }
    }

    /// Puts a picture where the caret is, on a line of its own, and the caret under it.
    pub fn insert_picture(&mut self, cid: &str, name: &str, window: &mut Window, cx: &mut Context<Rich>) {
        let range = self.selected(cx);
        let begun = self.sheet.borrow().read.place(range.start).word > 0;
        self.insert(&format!("{}{}\n", if begun { "\n" } else { "" }, marks::picture(cid, name)), window, cx);
    }

    /// Takes a picture out of the text.
    pub fn drop_picture(&mut self, cid: &str, window: &mut Window, cx: &mut Context<Rich>) {
        let places: Vec<_> = marks::pictures(&self.raw()).into_iter().filter(|(_, picture)| picture.cid == cid).map(|(place, _)| (place, String::new())).collect();
        if !places.is_empty() {
            self.replace(places, window, cx);
        }
    }

    /// Puts words in the places of others, all as one step.
    pub fn replace(&mut self, places: Vec<(Range<usize>, String)>, window: &mut Window, cx: &mut Context<Rich>) {
        let raw = self.raw();
        let last = places.iter().map(|(place, _)| place.start).max().unwrap_or(0);
        let (from, _) = self.sheet.borrow().read.span(&(last..last));
        let new = if self.is_plain() {
            let mut new = raw;
            let mut places = places;
            places.sort_by_key(|(place, _)| std::cmp::Reverse(place.start));
            for (place, words) in places {
                new.replace_range(place, &words);
            }
            new
        } else {
            marks::replace(&raw, places)
        };
        let at = Text::read(&new).raw(from);
        self.put(&new, at..at, window, cx);
    }

    // What the keys do that the field alone would do otherwise. True when nothing is left for the field.

    fn is_composing(&self, cx: &App) -> bool {
        self.field.read(cx).is_composing()
    }

    /// Enter goes on with a list or a quote, and ends either on an empty line.
    fn enter(&mut self, enter: &Enter, window: &mut Window, cx: &mut Context<Rich>) -> bool {
        if enter.secondary || self.is_composing(cx) {
            return false;
        }
        let (raw, range, look) = (self.raw(), self.selected(cx), self.look(cx));
        if self.is_plain() {
            let Some((new, caret)) = marks::enter_plain(&raw, range) else { return false };
            self.put(&new, caret..caret, window, cx);
            return true;
        }
        let (new, caret) = marks::enter(&raw, range, enter.shift);
        self.adopt(&new, caret..caret, Kind::Typing, false, window, cx);
        self.go_on_as(look, cx);
        true
    }

    /// Where the caret is when it stands before the first word of its line, and nothing is chosen.
    fn at_start(&self, cx: &App) -> Option<(usize, Range<usize>)> {
        let range = self.selected(cx);
        let read = &self.sheet.borrow().read;
        let at = read.place(range.start);
        (range.is_empty() && at.word == 0 && !self.is_plain() && !self.is_composing(cx)).then(|| (at.line, read.lines[at.line].raw.start..range.start))
    }

    /// Backspace before the first word: an item or a quote is that no longer, any other line joins the one above.
    fn back(&mut self, window: &mut Window, cx: &mut Context<Rich>) -> bool {
        let Some((line, room)) = self.at_start(cx) else { return false };
        let raw = self.raw();
        if let Some((new, caret)) = marks::back(&raw, room.end) {
            self.put(&new, caret..caret, window, cx);
        } else if line > 0 {
            let (new, caret) = marks::insert(&raw, room.start - 1..room.start, "");
            self.adopt(&new, caret..caret, Kind::Erasing, false, window, cx);
        }
        true
    }

    /// Before the first word lie the spaces and the marks of the line: the caret goes over them in one step.
    fn leave_left(&mut self, cx: &mut Context<Rich>) -> bool {
        if let Some((_, room)) = self.at_start(cx) {
            self.choose(room.start..room.start, cx);
        }
        false
    }

    /// The same with the end of the selection that moves.
    fn choose_over(&mut self, left: bool, cx: &mut Context<Rich>) -> bool {
        if self.is_plain() || self.is_composing(cx) {
            return false;
        }
        let field = self.field.read(cx);
        let (range, reversed) = (field.selected_range(), field.is_selection_reversed());
        let moves_start = reversed || range.is_empty() && left;
        let end = if moves_start { range.start } else { range.end };
        let to = {
            let read = &self.sheet.borrow().read;
            let at = read.place(end);
            if at.word > 0 {
                return false;
            }
            if left && at.line == 0 {
                return true;
            }
            if left { read.lines[at.line].raw.start } else { read.ahead(at) }
        };
        if to != end {
            let anchor = if moves_start { range.end } else { range.start };
            self.field.update(cx, |field, cx| field.set_selected_range_with_direction(anchor.min(to)..anchor.max(to), to < anchor, cx));
        }
        false
    }

    /// Tab moves an item in, and Shift-Tab out.
    fn level(&mut self, by: i8, window: &mut Window, cx: &mut Context<Rich>) -> bool {
        let is_item = !self.is_plain() && self.frame(cx).list.is_some();
        if is_item {
            self.turn(Turn::Level(by), window, cx);
        }
        is_item
    }

    fn step_back(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Rich>) {
        if self.is_composing(cx) {
            return;
        }
        let step = if forward { self.history.redo(&self.text) } else { self.history.undo(&self.text) };
        let Some((text, chosen)) = step else { return };
        let read = self.taken(&text);
        self.typing = None;
        self.show(read, chosen, false, window, cx);
        cx.emit(RichEvent::Change);
    }
}
