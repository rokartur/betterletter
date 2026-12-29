//! The text of a message while it is written: marks that show their looks at once, lists and quotes that go on by
//! themselves, the signature, and the message as it will arrive.

use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::rc::Rc;

use betterletter_core::marks::{self, Look, Touch};
use betterletter_core::{Color as Hue, html, readable};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{EditorState, FoldRange, HighlightStyleResolver, InputEdit, InputHighlighter, Rope};
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::text::TextView;
use gpui_kit::component::{ActiveTheme as _, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use rust_i18n::t;

use super::Composer;
use super::files::{is_in_quote, is_in_text};
use crate::post::sign_of;
use crate::settings::Settings;
use crate::spelling::Writing;
use crate::ui::icons::AppIcon;
use crate::ui::motion::{self, Reveal};
use crate::ui::{self, BODY, TEXT, flag_color};
use crate::{keys, pictures, spelling, tr};

/// How many lines an answer under a conversation shows before it scrolls.
const LINES: Range<usize> = 4..14;
pub(super) const LEADING: f32 = 1.5;
/// Around the text, so that it stands under the labels of the head.
const ROOM: Edges<Pixels> = Edges { top: px(16.), right: px(14.), bottom: px(4.), left: px(14.) };
/// The part of it the kit's field has by itself.
const OWN: Edges<Pixels> = Edges { top: px(8.), right: px(10.), bottom: px(8.), left: px(6.) };

/// The colours of the marks, kept where the field can reach them as it draws.
#[derive(Clone, PartialEq)]
pub(super) struct Palette {
    faint: Hsla,
    link: Hsla,
    pub(super) code: Hsla,
    marker: Hsla,
    hues: [Hsla; 7],
    pub(super) quote: Hsla,
}

impl Palette {
    pub(super) fn of(cx: &App) -> Palette {
        let theme = cx.theme();
        Palette {
            faint: theme.muted_foreground.opacity(0.55),
            link: theme.link,
            code: theme.muted,
            marker: theme.yellow.opacity(0.35),
            hues: Hue::ALL.map(|hue| flag_color(hue, cx)),
            quote: theme.muted_foreground,
        }
    }

    pub(super) fn style(&self, look: &Look) -> HighlightStyle {
        let line = UnderlineStyle { thickness: px(1.), color: None, wavy: false };
        let color = if look.mark {
            Some(self.faint)
        } else if look.link {
            Some(self.link)
        } else if let Some(hue) = look.color {
            Hue::ALL.iter().position(|own| *own == hue).map(|at| self.hues[at])
        } else {
            (look.quote > 0).then_some(self.quote)
        };
        HighlightStyle {
            color,
            // The field has one size, so large words are bold in it.
            font_weight: (!look.mark && (look.bold || look.size > 0)).then_some(FontWeight::BOLD),
            font_style: (look.italic && !look.mark).then_some(FontStyle::Italic),
            background_color: if look.highlight && !look.mark { Some(self.marker) } else { look.code.then_some(self.code) },
            underline: ((look.underline || look.link) && !look.mark).then_some(line),
            strikethrough: (look.strike && !look.mark).then_some(StrikethroughStyle { thickness: px(1.), color: None }),
            fade_out: None,
        }
    }
}

/// Reads the looks off the text after each change.
struct Marks {
    found: Vec<(Range<usize>, Look)>,
    palette: Rc<RefCell<Palette>>,
    plain: Rc<Cell<bool>>,
}

impl InputHighlighter for Marks {
    fn language(&self) -> SharedString {
        "mail".into()
    }

    fn update(&mut self, _: Option<InputEdit>, text: &Rope, _: bool, _: &mut Window, _: &mut Context<EditorState>) {
        self.found = if self.plain.get() { Vec::new() } else { marks::looks(&text.to_string()) };
    }

    fn update_batch(&mut self, edits: &[(InputEdit, Rope)], folding: bool, window: &mut Window, cx: &mut Context<EditorState>) {
        if let Some((edit, text)) = edits.last() {
            self.update(Some(*edit), text, folding, window, cx);
        }
    }

    fn styles(&self, range: &Range<usize>, _: &dyn HighlightStyleResolver) -> Vec<(Range<usize>, HighlightStyle)> {
        let palette = self.palette.borrow();
        let mut styles = Vec::new();
        let mut at = range.start;
        let first = self.found.partition_point(|(own, _)| own.end <= range.start);
        for (own, look) in &self.found[first..] {
            if own.start >= range.end {
                break;
            }
            let part = own.start.max(at)..own.end.min(range.end);
            if part.start > at {
                styles.push((at..part.start, HighlightStyle::default()));
            }
            at = part.end;
            styles.push((part, palette.style(look)));
        }
        if at < range.end {
            styles.push((at..range.end, HighlightStyle::default()));
        }
        styles
    }

    fn fold_ranges(&self, _: &Rope) -> Vec<FoldRange> {
        Vec::new()
    }
}

/// The field for the text, with its looks and the spelling.
pub(super) fn field(text: &str, palette: &Rc<RefCell<Palette>>, plain: &Rc<Cell<bool>>, writing: &Writing, window: &mut Window, cx: &mut App) -> Entity<EditorState> {
    let (palette, plain) = (palette.clone(), plain.clone());
    cx.new(|cx| {
        let state = EditorState::new(window, cx).language("mail").line_number(false).folding(false).soft_wrap(true).auto_close(false).smart_indent(false).placeholder(tr!("compose.placeholder"));
        let mut state = spelling::checked(state, writing, cx);
        state.set_highlighter_factory(Rc::new(move |_| Some(Box::new(Marks { found: Vec::new(), palette: palette.clone(), plain: plain.clone() }) as Box<dyn InputHighlighter>)), cx);
        state.set_value(text.to_string(), window, cx);
        state
    })
}

/// What a button does to every line of the selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Lines {
    List,
    Numbers,
    /// One quote level more.
    Deeper,
    Shallower,
}

/// Where a line can stand, other than at the left.
const SIDES: [&str; 2] = ["center", "right"];

/// A text as it was before its looks were taken off, and what was left of it.
pub(super) struct Dressed {
    bare: String,
    text: String,
    signature: String,
    begun: String,
}

impl Composer {
    /// Puts `new` in the text's place as one step to undo, touching only what differs.
    fn put(&mut self, new: &str, select: Range<usize>, window: &mut Window, cx: &mut Context<Composer>) {
        self.preview = false;
        self.text.update(cx, |text, cx| {
            let old = text.value();
            let (range, middle) = difference(&old, new);
            if !range.is_empty() || !middle.is_empty() {
                text.replace_ranges([(range, middle)], window, cx);
            }
            text.set_selected_range(select, cx);
            text.focus(window, cx);
        });
    }

    fn selected(&self, cx: &App) -> (SharedString, Range<usize>) {
        let text = self.text.read(cx);
        (text.value(), text.selected_range())
    }

    /// Gives the selected words a look, or takes it off them.
    pub(super) fn touch_up(&mut self, touch: Touch, window: &mut Window, cx: &mut Context<Composer>) {
        if self.plain.get() {
            return;
        }
        let (text, range) = self.selected(cx);
        let (new, select) = marks::toggle(&text, range, touch);
        self.put(&new, select, window, cx);
    }

    /// How the selected words look, or those typed next.
    pub(super) fn look_here(&self, cx: &App) -> Look {
        let (text, range) = self.selected(cx);
        if self.plain.get() { Look::default() } else { marks::look_at(&text, range) }
    }

    /// Where the lines of the selection stand; None at the left.
    pub(super) fn side_here(&self, cx: &App) -> Option<&'static str> {
        let (text, range) = self.selected(cx);
        side_of(&text, range)
    }

    /// The kind of list the selected lines are.
    pub(super) fn list_here(&self, cx: &App) -> Option<Lines> {
        let (text, range) = self.selected(cx);
        list_of(&text, range)
    }

    pub(super) fn mark_lines(&mut self, lines: Lines, window: &mut Window, cx: &mut Context<Composer>) {
        let (text, range) = self.selected(cx);
        let (new, select) = started(&text, range, lines);
        self.put(&new, select, window, cx);
    }

    pub(super) fn align(&mut self, side: Option<&'static str>, window: &mut Window, cx: &mut Context<Composer>) {
        if self.plain.get() {
            return;
        }
        let (text, range) = self.selected(cx);
        let (new, select) = aligned(&text, range, side);
        self.put(&new, select, window, cx);
    }

    pub(super) fn mark_link(&mut self, window: &mut Window, cx: &mut Context<Composer>) {
        if self.plain.get() {
            return;
        }
        let copied = cx.read_from_clipboard().and_then(|item| item.text()).map(|text| text.trim().to_string()).filter(|text| text.starts_with("http") && !text.contains(char::is_whitespace));
        let (text, range) = self.selected(cx);
        let (new, select) = linked(&text, range, copied.as_deref(), &t!("compose.link_text"));
        self.put(&new, select, window, cx);
    }

    /// Enter goes on with a list or a quote and lets torn words keep their looks; in a link it only leaves the link.
    /// False leaves the key to the field.
    pub(super) fn go_on(&mut self, window: &mut Window, cx: &mut Context<Composer>) -> bool {
        let state = self.text.read(cx);
        if !state.focus_handle(cx).contains_focused(window, cx) || state.is_composing() {
            return false;
        }
        let (text, range) = self.selected(cx);
        if !self.plain.get()
            && !text[range.clone()].contains('\n')
            && let Some(end) = behind_link(&text, range.end)
        {
            self.text.update(cx, |text, cx| text.set_selected_range(end..end, cx));
            return true;
        }
        let Some((new, caret)) = marks::enter(&text, range, self.plain.get()) else { return false };
        self.put(&new, caret..caret, window, cx);
        true
    }

    pub(super) fn paste_quoted(&mut self, window: &mut Window, cx: &mut Context<Composer>) {
        let Some(copied) = cx.read_from_clipboard().and_then(|item| item.text()).filter(|text| !text.trim().is_empty()) else { return };
        let (text, range) = self.selected(cx);
        let before = &text[..range.start];
        let gap = if before.is_empty() || before.ends_with('\n') { "" } else { "\n" };
        let new = format!("{before}{gap}{}\n", quoted(copied.trim_end()));
        let caret = new.len();
        self.put(&(new + &text[range.end..]), caret..caret, window, cx);
    }

    pub(super) fn pick_emoji(&mut self, window: &mut Window, cx: &mut Context<Composer>) {
        self.text.update(cx, |text, cx| text.focus(window, cx));
        window.show_character_palette();
    }

    /// Turns the message into one without looks: what only stood for them leaves the text. It comes back with them as
    /// long as nothing else was written meanwhile.
    pub(super) fn toggle_plain(&mut self, window: &mut Window, cx: &mut Context<Composer>) {
        let mut text = self.text.read(cx).value().to_string();
        self.plain.set(!self.plain.get());
        self.preview = false;
        let had = self.dressed.take();
        if self.plain.get() {
            let bare = marks::bare(&text);
            if bare != text {
                let signature = marks::bare(&self.signature);
                self.dressed = Some(Dressed { bare: bare.clone(), text: std::mem::replace(&mut text, bare), signature: std::mem::replace(&mut self.signature, signature), begun: self.begun.clone() });
                self.begun = marks::bare(&self.begun);
            }
        } else if let Some(had) = had.filter(|had| had.bare == text) {
            (text, self.signature, self.begun) = (had.text, had.signature, had.begun);
        }
        self.look_again(text, window, cx);
        self.touch(cx);
    }

    /// Puts `new` there with its looks read again, for a change of those.
    fn look_again(&mut self, new: String, window: &mut Window, cx: &mut Context<Composer>) {
        let (palette, plain) = (self.palette.clone(), self.plain.clone());
        self.text.update(cx, |text, cx| {
            let mut caret = text.selected_range().end.min(new.len());
            while !new.is_char_boundary(caret) {
                caret -= 1;
            }
            text.set_highlighter_factory(Rc::new(move |_| Some(Box::new(Marks { found: Vec::new(), palette: palette.clone(), plain: plain.clone() }) as Box<dyn InputHighlighter>)), cx);
            text.set_value(new, window, cx);
            text.set_selected_range(caret..caret, cx);
        });
    }

    /// Changes the signature to another one of the account, or takes it away.
    pub(super) fn sign(&mut self, with: &str, window: &mut Window, cx: &mut Context<Composer>) {
        let new = sign_of(with);
        let (text, range) = self.selected(cx);
        if !self.draft.below.is_empty() && self.draft.below == self.signature {
            self.draft.below = new.clone();
        } else {
            let kept = if self.signature.is_empty() { None } else { text.rfind(self.signature.as_str()).map(|at| (&text[..at], &text[at + self.signature.len()..])) };
            let text = match kept {
                Some((before, after)) if new.is_empty() => format!("{}{after}", before.trim_end_matches('\n')),
                Some((before, after)) => format!("{before}{new}{after}"),
                None if new.is_empty() => return,
                None => format!("{}\n\n{new}", text.trim_end()),
            };
            let at = range.start.min(text.len());
            let at = (0..=at).rev().find(|at| text.is_char_boundary(*at)).unwrap_or(0);
            self.put(&text, at..at, window, cx);
        }
        if self.begun.ends_with(&self.signature) {
            self.begun = self.text.read(cx).value().to_string();
        }
        self.signature = new;
        self.touch(cx);
    }

    /// Takes the quoted message into the text, to be shortened or answered line by line.
    pub(super) fn edit_quote(&mut self, window: &mut Window, cx: &mut Context<Composer>) {
        let Some(quote) = self.draft.quote.take() else { return };
        (self.quoted, self.quote_html) = (false, None);
        let text = self.text.read(cx).value();
        let words = if quote.text.trim().is_empty() { html::to_text(&quote.html) } else { quote.text };
        let start = text.trim_end().len();
        let caret = 0..0;
        self.put(&format!("{}\n\n{}\n{}\n", &text[..start], quote.intro, quoted(words.trim())), caret, window, cx);
        self.touch(cx);
    }

    pub(super) fn drop_quote(&mut self, cx: &mut Context<Composer>) {
        self.collect(cx);
        (self.quoted, self.quote_html) = (false, None);
        if let Some(quote) = self.draft.quote.take() {
            // The pictures of the quoted text go with it.
            let text = self.draft.text.clone();
            self.draft.files.retain(|file| file.cid.as_ref().is_none_or(|cid| !is_in_quote(&quote.html, cid) || is_in_text(&text, cid)));
        }
        self.touch(cx);
    }

    // What it looks like.

    pub(super) fn render_text(&self, window: &mut Window, cx: &mut Context<Composer>) -> Div {
        let (whole, zoom) = (self.whole, cx.global::<Settings>().zoom);
        let size = BODY * zoom;
        if self.preview {
            let page = div().id("preview").track_focus(&self.page).size_full().overflow_y_scroll().px(ROOM.left).pt(ROOM.top).child(self.render_preview(cx));
            return if whole { div().flex_1().min_h_0().child(page) } else { div().max_h(px(340.)).child(page) };
        }
        let frame = div().pt(ROOM.top - OWN.top).pr(ROOM.right - OWN.right).pb(ROOM.bottom).pl(ROOM.left - OWN.left);
        // The field scrolls over its own padding, and the text of an answer starts under its first row.
        let line = window.pixel_snap(size * LEADING);
        let rows = self.text.read(cx).display_map().wrap_row_count().clamp(LINES.start, LINES.end);
        let composer = cx.weak_entity();
        let field = ui::editor(&self.text)
            .look(|text| text.aria_label(tr!("compose.text")))
            .writing(self.writing.clone())
            .proof(&self.proof)
            .more(move |menu, _, cx| {
                let menu = menu
                    .item(PopupMenuItem::new(tr!("command.paste_quoted")).icon(ui::in_menu(AppIcon::Quote)).action(Box::new(keys::PasteQuoted)))
                    .separator()
                    .item(PopupMenuItem::new(tr!("command.link")).icon(ui::in_menu(AppIcon::Link)).action(Box::new(keys::MarkLink)));
                Composer::link_menu(&composer, menu, cx)
            })
            .px_0()
            .py_0()
            .font_family(ui::text_font(self.plain.get(), cx))
            .text_size(size)
            .line_height(line);
        // Where the pane has no room for all of it, the field gives way and scrolls.
        let tall = |rows: usize| line * rows as f32 + ROOM.top + OWN.bottom + ROOM.bottom;
        if whole { frame.flex_1().min_h(tall(LINES.start)) } else { frame.h(tall(rows)).min_h(tall(LINES.start - 1)) }.child(field.h_full())
    }

    /// The quoted message, folded up under the text.
    pub(super) fn render_quote(&mut self, window: &mut Window, cx: &mut Context<Composer>) -> Option<Reveal> {
        let open = self.quoted;
        let block = self.draft.quote.is_some() && !self.preview;
        let block = block.then(|| self.render_quoted(window, cx));
        let place = motion::at_times("quoted-fold", block, window, cx)?;
        // Open, it makes room before the text being written does.
        Some(if open { place.giving(12., px(96.)) } else { place })
    }

    fn render_quoted(&mut self, window: &mut Window, cx: &mut Context<Composer>) -> Div {
        let open = self.quoted;
        let words = self
            .draft
            .quote
            .as_ref()
            .filter(|_| open && self.quote_html.is_none())
            .map(|quote| format!("<p>{}</p>{}", html::linked(&quote.intro).replace('\n', "<br>"), readable::readable(&quote.html, false).html));
        if let Some(words) = words {
            self.quote_html = Some(words.into());
        }
        let theme = cx.theme();
        let action = |id: &'static str, label: SharedString| Button::new(id).xsmall().ghost().label(label);
        let row = h_flex()
            .gap_1()
            .child(
                Button::new("quoted")
                    .xsmall()
                    .ghost()
                    .bg(theme.muted)
                    .icon(IconName::Ellipsis)
                    .tooltip(if open { tr!("reader.hide_quoted") } else { tr!("reader.quoted") })
                    .aria_expanded(open)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.quoted = !this.quoted;
                        cx.notify();
                    })),
            )
            .when(open, |this| {
                this.child(action("edit-quote", tr!("compose.edit_quote")).on_click(cx.listener(|this, _, window, cx| this.edit_quote(window, cx))))
                    .child(action("drop-quote", tr!("compose.drop_quote")).on_click(cx.listener(|this, _, _, cx| this.drop_quote(cx))))
            });
        let text = v_flex().pt_2().min_h_0().child(
            div()
                .id("quote")
                .max_h(px(260.))
                .overflow_y_scroll()
                .pl_3()
                .border_l_2()
                .border_color(theme.border)
                .text_size(TEXT)
                .text_color(theme.muted_foreground)
                .child(TextView::html("quote-text", self.quote_html.clone().unwrap_or_default()).image_source(|_| pictures::nothing())),
        );
        let below = (!self.draft.below.is_empty()).then(|| div().flex_none().pt_2().text_size(TEXT).text_color(theme.muted_foreground).child(self.draft.below.clone()));
        let text = motion::folded("quote-opens", open, text, window, cx).map(|text| text.giving(1., px(0.)));
        v_flex().min_h_0().px(px(14.)).pb_2().child(row.flex_none()).children(text).children(below)
    }

    /// What a redirect sends on: nothing here can be changed.
    pub(super) fn render_original(&self, cx: &mut Context<Composer>) -> Div {
        let theme = cx.theme();
        let subject: SharedString = if self.draft.subject.is_empty() { tr!("list.no_subject") } else { self.draft.subject.clone().into() };
        v_flex()
            .px(px(14.))
            .py_3()
            .gap_1()
            .when(self.whole, |this| this.flex_1().min_h_0())
            .child(div().text_size(TEXT).font_weight(FontWeight::MEDIUM).child(subject))
            .child(div().text_xs().text_color(theme.muted_foreground).child(tr!("compose.redirect_note")))
    }
}

/// Every line one quote level deeper.
fn quoted(text: &str) -> String {
    text.lines().map(|line| if line.starts_with('>') { format!(">{line}") } else { format!("> {line}").trim_end().to_string() }).collect::<Vec<_>>().join("\n")
}

/// Where `new` differs from `old`, and what stands there instead.
fn difference<'a>(old: &str, new: &'a str) -> (Range<usize>, &'a str) {
    let mut start = old.bytes().zip(new.bytes()).take_while(|(one, other)| one == other).count();
    while !old.is_char_boundary(start) || !new.is_char_boundary(start) {
        start -= 1;
    }
    let most = old.len().min(new.len()) - start;
    let mut end = old.bytes().rev().zip(new.bytes().rev()).take(most).take_while(|(one, other)| one == other).count();
    while !old.is_char_boundary(old.len() - end) || !new.is_char_boundary(new.len() - end) {
        end -= 1;
    }
    (start..old.len() - end, &new[start..new.len() - end])
}

/// `text` with the words of `range` leading to `address`, or to one still to be typed. What is to be typed next is
/// selected: the words when there are none, else the address, also that of a link which is one already.
fn linked(text: &str, range: Range<usize>, address: Option<&str>, words: &str) -> (String, Range<usize>) {
    let (mut from, mut to) = (range.start, range.end);
    // A link ends with its line, so of several only the first with words becomes one.
    if let Some(first) = text[from..to].split_inclusive('\n').find(|line| !line.trim().is_empty()) {
        let line = first.trim();
        from = line.as_ptr() as usize - text.as_ptr() as usize;
        to = from + line.len();
    } else {
        to = from;
    }
    // What puts the line in the middle stays around it.
    while let Some((name, inner)) = undressed(&text[from..to]).filter(|(name, _)| SIDES.contains(name)) {
        from += name.len() + 2;
        to = from + inner.len();
    }
    if text[..from].ends_with('[')
        && let Some(rest) = text[to..].strip_prefix("](")
        && let Some(end) = rest.find([')', '\n']).filter(|end| rest[*end..].starts_with(')'))
    {
        return (text.to_string(), to + 2..to + 2 + end);
    }
    let label = &text[from..to];
    // An address that was typed out leads to itself.
    let own = || (label.starts_with("https://") || label.starts_with("http://")).then_some(label);
    let address = address.or_else(own).unwrap_or("https://");
    let empty = label.is_empty();
    let label = if empty { words } else { label };
    let select = if empty { from + 1..from + 1 + label.len() } else { from + label.len() + 3..from + label.len() + 3 + address.len() };
    (format!("{}[{label}]({address}){}", &text[..from], &text[to..]), select)
}

/// Where the link around `caret` ends: a line break inside would tear it apart.
fn behind_link(text: &str, caret: usize) -> Option<usize> {
    let from = text[..caret].rfind('\n').map_or(0, |at| at + 1);
    let line = text[from..].split('\n').next()?;
    line.match_indices("](").find_map(|(middle, _)| {
        let start = line[..middle].rfind('[').filter(|start| !line[*start..middle].contains(']'))?;
        let end = middle + line[middle..].find([')', ' ']).filter(|end| line[middle + end..].starts_with(')'))?;
        (from + start < caret && caret <= from + end).then_some(from + end + 1)
    })
}

/// How long the number is that `line` starts with, when it is an item of a numbered list.
fn number(line: &str) -> Option<usize> {
    let digits = line.bytes().take_while(u8::is_ascii_digit).count();
    (digits > 0 && line[digits..].starts_with(". ")).then_some(digits + 2)
}

/// The kind of list all lines of `range` are items of.
fn list_of(text: &str, range: Range<usize>) -> Option<Lines> {
    let lines = &text[whole_lines(text, &range)];
    if lines.split('\n').all(|line| line.starts_with("- ")) { Some(Lines::List) } else { lines.split('\n').all(|line| number(line).is_some()).then_some(Lines::Numbers) }
}

/// `text` with every line `range` touches changed the way `lines` says. A list turns back into lines when all are items.
fn started(text: &str, range: Range<usize>, how: Lines) -> (String, Range<usize>) {
    let place = whole_lines(text, &range);
    let item = |line: &str| if line.starts_with("- ") { 2 } else { number(line).unwrap_or(0) };
    let off = list_of(text, range.clone()) == Some(how);
    let new: Vec<String> = text[place.clone()]
        .split('\n')
        .enumerate()
        .map(|(at, line)| match how {
            Lines::List | Lines::Numbers if off => line[item(line)..].to_string(),
            Lines::List => format!("- {}", &line[item(line)..]),
            Lines::Numbers => format!("{}. {}", at + 1, &line[item(line)..]),
            Lines::Deeper if line.starts_with('>') => format!(">{line}"),
            Lines::Deeper => format!("> {line}"),
            Lines::Shallower => line.strip_prefix("> ").or_else(|| line.strip_prefix('>')).unwrap_or(line).to_string(),
        })
        .collect();
    let new = new.join("\n");
    let end = place.start + new.len();
    // A caret alone goes to the end of its line, to write on.
    let select = if range.is_empty() { end..end } else { place.start..end };
    (format!("{}{new}{}", &text[..place.start], &text[place.end..]), select)
}

/// The words in `{name|words}` when all of `text` is that.
fn undressed(text: &str) -> Option<(&str, &str)> {
    let (name, inner) = text.strip_prefix('{')?.strip_suffix('}')?.split_once('|')?;
    // `{red|a} b {red|c}` is two of them.
    let mut depth = 0i32;
    let one = inner.bytes().all(|byte| {
        depth += i32::from(byte == b'{') - i32::from(byte == b'}');
        depth >= 0
    });
    one.then_some((name, inner))
}

/// The lines `range` touches.
fn whole_lines(text: &str, range: &Range<usize>) -> Range<usize> {
    text[..range.start].rfind('\n').map_or(0, |at| at + 1)..text[range.end..].find('\n').map_or(text.len(), |at| range.end + at)
}

/// `text` with the lines of `range` in the middle, at the right, or back at the left.
fn aligned(text: &str, range: Range<usize>, side: Option<&str>) -> (String, Range<usize>) {
    let place = whole_lines(text, &range);
    let new: Vec<String> = text[place.clone()]
        .split('\n')
        .map(|line| {
            let words = line.trim();
            let bare = undressed(words).filter(|(name, _)| SIDES.contains(name)).map_or(words, |(_, inner)| inner);
            match side {
                Some(side) if !bare.is_empty() => format!("{{{side}|{bare}}}"),
                _ if words.is_empty() => line.to_string(),
                _ => line.replacen(words, bare, 1),
            }
        })
        .collect();
    let new = new.join("\n");
    let end = place.start + new.len();
    // A caret alone goes to the end of the words, to write on.
    let caret = end - usize::from(side.is_some() && new.ends_with('}'));
    (format!("{}{new}{}", &text[..place.start], &text[place.end..]), if range.is_empty() { caret..caret } else { place.start..end })
}

/// The side all lines of `range` stand at that have words.
fn side_of(text: &str, range: Range<usize>) -> Option<&'static str> {
    let lines = text[whole_lines(text, &range)].split('\n').map(str::trim).filter(|line| !line.is_empty());
    let mut sides = lines.map(|line| undressed(line).and_then(|(name, _)| SIDES.into_iter().find(|side| *side == name)));
    let first = sides.next()??;
    sides.all(|side| side == Some(first)).then_some(first)
}

#[cfg(test)]
mod tests {
    use super::{Lines, aligned, behind_link, difference, linked, list_of, quoted, side_of, started};

    #[test]
    fn lists_start_every_line_and_stop_again() {
        let (text, range) = started("one\ntwo\nthree", 1..5, Lines::List);
        assert_eq!((text.as_str(), range.clone()), ("- one\n- two\nthree", 0..11));
        assert_eq!(started(&text, range.clone(), Lines::List).0, "one\ntwo\nthree");
        // One kind of list turns into the other.
        assert_eq!(started(&text, range, Lines::Numbers).0, "1. one\n2. two\nthree");
        assert_eq!(started("1. one\n2. two", 0..13, Lines::Numbers).0, "one\ntwo");
        assert_eq!(started("", 0..0, Lines::List), ("- ".into(), 2..2));
        assert_eq!((list_of("- a\n- b\nc", 1..5), list_of("- a\n- b\nc", 1..9), list_of("12. a", 0..0)), (Some(Lines::List), None, Some(Lines::Numbers)));
    }

    #[test]
    fn quotes_go_deeper_and_come_back() {
        assert_eq!(started("a\n> b", 0..5, Lines::Deeper).0, "> a\n>> b");
        assert_eq!(started("> a\n>> b\nc", 0..10, Lines::Shallower).0, "a\n> b\nc");
        assert_eq!(quoted("one\n\n> two"), "> one\n>\n>> two");
    }

    #[test]
    fn a_line_goes_to_the_side_and_back() {
        assert_eq!(aligned("one\ntwo", 5..5, Some("center")), ("one\n{center|two}".into(), 15..15));
        assert_eq!(aligned("one\n{center|two}", 13..13, Some("right")), ("one\n{right|two}".into(), 14..14));
        assert_eq!(aligned("one\n{center|two}", 13..13, None), ("one\ntwo".into(), 7..7));
        assert_eq!(aligned("one\n\n{red|two}", 1..8, Some("right")).0, "{right|one}\n\n{right|{red|two}}");
        assert_eq!(side_of("one\n{center|two}\n\n{center|three}", 10..30), Some("center"));
        assert_eq!(side_of("one\n{center|two}", 0..16), None);
    }

    #[test]
    fn a_link_stays_in_its_line() {
        let (text, range) = linked("see here now", 4..9, None, "link");
        assert_eq!((text.as_str(), &text[range.clone()]), ("see [here](https://) now", "https://"));
        // Once more on the words of a link: its address is what can be changed.
        assert_eq!(linked(&text, 5..9, Some("https://a.example"), "link"), (text.clone(), range));
        let (text, range) = linked("see ", 4..4, Some("https://a.example"), "link");
        assert_eq!((text.as_str(), &text[range]), ("see [link](https://a.example)", "link"));
        assert_eq!(linked("one\n\ntwo", 0..8, None, "link").0, "[one](https://)\n\ntwo");
        assert_eq!(linked("\none\ntwo", 0..8, None, "link").0, "\n[one](https://)\ntwo");
        assert_eq!(linked("{center|{red|one}}", 0..18, None, "link").0, "{center|[{red|one}](https://)}");
        assert_eq!(linked("https://a.example", 0..17, None, "link").0, "[https://a.example](https://a.example)");
    }

    #[test]
    fn enter_leaves_a_link_in_one_piece() {
        let text = "see [here](https://a.example) now\nnext";
        for caret in 5..29 {
            assert_eq!(behind_link(text, caret), Some(29), "{caret}");
        }
        for caret in [0, 4, 29, 32, 36] {
            assert_eq!(behind_link(text, caret), None, "{caret}");
        }
        assert_eq!(behind_link("a [b] c (d)", 3), None);
        assert_eq!(behind_link("[b](https://a.example", 6), None);
    }

    #[test]
    fn only_the_difference_is_replaced() {
        assert_eq!(difference("abc", "abXc"), (2..2, "X"));
        assert_eq!(difference("aaa", "aa"), (2..3, ""));
        assert_eq!(difference("same", "same"), (4..4, ""));
        // "ś" and "ć" share their first byte.
        assert_eq!(difference("aśb", "aćb"), (1..3, "ć"));
        assert_eq!(difference("", "new"), (0..0, "new"));
    }
}
