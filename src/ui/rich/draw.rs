//! What a text looks like while it is written: the colours of its words, and what stands beside them, bullets, bars and
//! pictures. The kit's field draws the words; this draws around it.

use std::cell::RefCell;
use std::ops::Range;
use std::path::Path;
use std::rc::Rc;

use betterletter_core::Color as Hue;
use betterletter_core::marks::{Dress, HAIR, Line, OBJECT, Run, Side, Text};
use gpui_kit::component::input::{EditorState, RopeExt as _, TextDecoration};
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenu};
use gpui_kit::component::{ActiveTheme as _, Theme};
use gpui_kit::*;

use super::{Rich, Sheet};
use crate::ui::flag_color;
use crate::ui::picture::{Picture, fitted};

/// The kit's field breaks its rows this much before its right edge.
const EDGE: Pixels = px(10.);
/// The most of a picture that is shown among the words.
const TALL: Pixels = px(320.);
/// Between a picture and what is above and under it.
const GAP: Pixels = px(6.);
/// The spaces each level of a quote and each piece of code begins with; `Frame` in the core has the same.
const LEVEL: usize = 3;

/// The colours of the looks.
#[derive(Clone, PartialEq)]
pub struct Palette {
    ink: Hsla,
    link: Hsla,
    pub code: Hsla,
    marker: Hsla,
    hues: [Hsla; 7],
    pub quote: Hsla,
}

impl Palette {
    pub fn of(cx: &App) -> Palette {
        let theme = cx.theme();
        Palette { ink: theme.foreground, link: theme.link, code: theme.muted, marker: theme.yellow.opacity(0.35), hues: Hue::ALL.map(|hue| flag_color(hue, cx)), quote: theme.muted_foreground }
    }

    pub fn style(&self, dress: &Dress, quoted: bool) -> HighlightStyle {
        let (look, is_link) = (&dress.look, dress.link.is_some());
        let line = UnderlineStyle { thickness: px(1.), color: None, wavy: false };
        let own = look.color.and_then(|hue| Hue::ALL.iter().position(|own| *own == hue)).map(|at| self.hues[at]);
        HighlightStyle {
            color: if is_link { Some(self.link) } else { own.or(quoted.then_some(self.quote)) },
            font_weight: look.bold.then_some(FontWeight::BOLD),
            font_style: look.italic.then_some(FontStyle::Italic),
            background_color: if look.highlight { Some(self.marker) } else { look.code.then_some(self.code) },
            underline: (look.underline || is_link).then_some(line),
            strikethrough: look.strike.then_some(StrikethroughStyle { thickness: px(1.), color: None }),
            fade_out: None,
        }
    }
}

/// The looks of all words for the kit's field. It has one size, so large words are bold in it and small ones pale.
pub(super) fn looks(text: &Text, palette: &Palette) -> Vec<TextDecoration> {
    let mut looks = Vec::new();
    for line in &text.lines {
        let runs = line.linked();
        for (at, run) in runs.iter().enumerate() {
            let end = runs.get(at + 1).map_or(line.raw.end, |next| next.raw.start);
            let mut style = palette.style(&run.dress, line.frame.quote > 0);
            if run.picture.is_some() {
                style = HighlightStyle { color: Some(palette.ink.opacity(0.)), ..HighlightStyle::default() };
            } else if run.dress.look.size > 0 {
                style.font_weight = Some(FontWeight::BOLD);
            } else if run.dress.look.size < 0 {
                style.color = Some(style.color.unwrap_or(palette.ink).opacity(0.75));
            }
            if style != HighlightStyle::default() {
                looks.push(TextDecoration::new(run.raw.start..end, style));
            }
        }
    }
    looks
}

/// How large the picture in a file is.
pub(super) fn size_of(path: &Path) -> Size<f32> {
    imagesize::size(path).map_or(size(240., 160.), |own| size(own.width.max(1) as f32, own.height.max(1) as f32))
}

fn drawn(sheet: &Sheet, cid: &str) -> Size<Pixels> {
    let own = sheet.pictures.get(cid).map_or(size(240., 160.), |(_, own)| *own);
    fitted(own, size(if sheet.room > px(80.) { sheet.room - px(6.) } else { px(480.) }, TALL))
}

fn pictures(line: &Line) -> impl Iterator<Item = &Run> {
    line.runs.iter().filter(|run| run.picture.is_some())
}

/// Whether all of a line is one picture, which is then drawn over the row itself.
fn is_picture(line: &Line) -> bool {
    line.runs.len() == 1 && line.runs[0].picture.is_some()
}

/// How many empty rows the pictures of a line need under it.
pub(super) fn rows_under(sheet: &Sheet, line: usize) -> Option<usize> {
    let line = sheet.read.lines.get(line)?;
    let tall: Pixels = pictures(line).filter_map(|run| run.picture.as_ref()).map(|picture| drawn(sheet, &picture.cid).height + GAP * 2.).fold(px(0.), |all, own| all + own);
    let rows = (tall / sheet.line).ceil() as usize;
    Some(if is_picture(line) { rows.saturating_sub(1) } else { rows })
}

/// The spaces and hair spaces that put the words of a line in the middle or at the right. What is longer than a row
/// stays at the left.
pub(super) fn pad(line: &Line, sheet: &Sheet, window: &Window) -> (usize, usize) {
    let Some(side) = line.frame.side else { return (0, 0) };
    if sheet.room <= px(0.) {
        return (0, 0);
    }
    let width = |text: &str, bold: bool, italic: bool| {
        let font = Font { weight: if bold { FontWeight::BOLD } else { FontWeight::NORMAL }, style: if italic { FontStyle::Italic } else { FontStyle::Normal }, ..font(sheet.font.clone()) };
        let run = TextRun { len: text.len(), font, color: Hsla::default(), background_color: None, underline: None, strikethrough: None };
        window.text_system().layout_line(text, sheet.size, &[run], None).width
    };
    let (space, hair) = (width(" ", false, false), width(&HAIR.to_string(), false, false));
    let words = line.runs.iter().map(|run| match &run.picture {
        Some(picture) => drawn(sheet, &picture.cid).width,
        None => width(&run.words, run.dress.look.bold || run.dress.look.size > 0, run.dress.look.italic),
    });
    let words = words.fold(px(0.), |all, own| all + own);
    let free = sheet.room - space * (LEVEL * usize::from(line.frame.quote)) as f32 - words;
    let before = match side {
        Side::Center => free / 2.,
        // A row that is filled to the last pixel breaks.
        Side::Right => free - px(2.),
    };
    if before <= px(0.) || space <= px(0.) {
        return (0, 0);
    }
    let spaces = (before / space).floor();
    // In a font of one width a hair space is as wide as any other.
    let hairs = if hair > px(0.) && hair < space * 0.8 { ((before - space * spaces) / hair).floor() } else { 0. };
    (spaces as usize, hairs as usize)
}

pub(super) type Look = Rc<dyn Fn(&str, &mut Window, &mut App)>;
pub(super) type Menu = Rc<dyn Fn(&str, PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu>;

/// The field with everything that stands beside its words.
pub(super) struct Layer {
    pub rich: Entity<Rich>,
    pub field: AnyElement,
    pub font: SharedString,
    pub size: Pixels,
    pub line: Pixels,
    pub open: Option<Look>,
    pub menu: Option<Menu>,
}

/// What a frame has beside the words.
#[derive(Default)]
pub(super) struct Beside {
    /// Behind pieces of code.
    bands: Vec<Bounds<Pixels>>,
    /// At the left of quotes.
    bars: Vec<Bounds<Pixels>>,
    /// Bullets and numbers, each with its right end at the place.
    signs: Vec<(gpui_kit::Point<Pixels>, SharedString, bool)>,
    pictures: Vec<AnyElement>,
}

/// A picture in view: where it is in the text, its name, and its place.
type Found = (Range<usize>, String, gpui_kit::Point<Pixels>);

impl Layer {
    fn beside(&self, field: &EditorState, sheet: &Sheet) -> (Beside, Vec<Found>) {
        let (mut beside, mut found) = (Beside::default(), Vec::new());
        let text = field.text();
        let Some(rows) = field.visible_row_range().filter(|_| text.lines_len() == sheet.read.lines.len()) else { return (beside, found) };
        let at = |offset: usize| field.range_to_bounds(&(offset..offset)).map(|bounds| bounds.origin);
        // The lines above and below that belong together with one in view are drawn as one.
        let rows = rows.start..rows.end.min(sheet.read.lines.len());
        for number in rows {
            let line = &sheet.read.lines[number];
            let Some(bounds) = field.row_bounds(number) else { continue };
            // While a word is composed the field is ahead of what was read.
            let start = text.line_start_offset(number);
            let place = |raw: usize| (start + raw - line.raw.start).min(text.len());
            let next = field.row_bounds(number + 1).map(|next| next.top());
            let frame = line.frame;
            let goes_on = |same: bool| if same { next.unwrap_or(bounds.bottom()) } else { bounds.bottom() };
            let after = sheet.read.lines.get(number + 1).map(|line| line.frame);
            if frame.code {
                let left = at(place(line.raw.start) + LEVEL * usize::from(frame.quote)).map_or(bounds.left(), |at| at.x);
                let bottom = goes_on(after.is_some_and(|after| after.code && after.quote == frame.quote));
                let band = Bounds::from_corners(point(left, bounds.top()), point(bounds.right(), bottom));
                match beside.bands.last_mut().filter(|last| last.bottom() == band.top() && last.left() == band.left()) {
                    Some(last) => last.size.height += band.size.height,
                    None => beside.bands.push(band),
                }
            }
            for level in 0..usize::from(frame.quote) {
                let Some(at) = at(place(line.raw.start) + LEVEL * level) else { continue };
                let bottom = goes_on(after.is_some_and(|after| usize::from(after.quote) > level));
                let under = field.row_bounds(number).map_or(bounds.bottom(), |own| own.bottom()) + sheet.line * rows_under(sheet, number).unwrap_or(0) as f32;
                let bar = Bounds::from_corners(point(at.x + px(1.), bounds.top()), point(at.x + px(3.), bottom.max(under)));
                match beside.bars.iter_mut().find(|last| last.bottom() == bar.top() && last.left() == bar.left()) {
                    Some(last) => last.size.height += bar.size.height,
                    None => beside.bars.push(bar),
                }
            }
            if let Some(list) = frame.list
                && let Some(at) = at(place(line.head))
            {
                let sign = match list.number {
                    Some(number) => format!("{number}."),
                    None => ["•", "◦", "▪"][usize::from(list.level) % 3].to_string(),
                };
                beside.signs.push((point(at.x - sheet.size * 0.45, at.y), sign.into(), frame.quote > 0));
            }
            let mut top = if is_picture(line) { bounds.top() } else { bounds.bottom() } + GAP;
            for run in pictures(line) {
                let picture = run.picture.as_ref().map(|picture| picture.cid.clone()).unwrap_or_default();
                let left = if is_picture(line) { at(place(run.raw.start)).map(|at| at.x) } else { at(place(line.head)).map(|at| at.x) };
                let tall = drawn(sheet, &picture).height;
                if let Some(left) = left {
                    found.push((place(run.raw.start)..place(run.raw.end), picture, point(left, top)));
                }
                top += tall + GAP * 2.;
            }
        }
        (beside, found)
    }

    fn picture(&self, number: usize, place: Range<usize>, cid: &str, sheet: &Sheet, chosen: &Range<usize>, theme: &Theme) -> AnyElement {
        let is_chosen = if chosen.is_empty() { chosen.start == place.end } else { chosen.start <= place.start && place.end <= chosen.end };
        let path = sheet.pictures.get(cid).map(|(path, _)| path.clone()).unwrap_or_default();
        let (rich, open, cid) = (self.rich.clone(), self.open.clone(), cid.to_string());
        let (menu, own) = (self.menu.clone(), cid.clone());
        let frame = div()
            .id(("picture-in-text", number))
            .block_mouse_except_scroll()
            .cursor_default()
            .rounded(theme.radius)
            .child(Picture::new(path, drawn(sheet, &cid)))
            .child(div().absolute().inset_0().rounded(theme.radius).border_2().border_color(if is_chosen { theme.ring } else { theme.ring.opacity(0.) }))
            .on_mouse_down(MouseButton::Left, {
                let place = place.clone();
                move |event, window, cx| {
                    cx.stop_propagation();
                    if event.click_count == 2
                        && let Some(open) = &open
                    {
                        return open(&cid, window, cx);
                    }
                    rich.update(cx, |rich, cx| {
                        rich.choose(place.clone(), cx);
                        rich.focus(window, cx);
                    });
                }
            });
        match menu {
            Some(menu) => frame.context_menu(move |own_menu, window, cx| menu(&own, own_menu, window, cx)).into_any_element(),
            None => frame.into_any_element(),
        }
    }
}

impl Element for Layer {
    type RequestLayoutState = ();
    type PrepaintState = Beside;

    fn id(&self) -> Option<ElementId> {
        Some(("rich", self.rich.entity_id()).into())
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, window: &mut Window, cx: &mut App) -> (LayoutId, ()) {
        (self.field.request_layout(window, cx), ())
    }

    fn prepaint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, bounds: Bounds<Pixels>, _: &mut (), window: &mut Window, cx: &mut App) -> Beside {
        self.field.prepaint(window, cx);
        let (sheet, state): (Rc<RefCell<Sheet>>, _) = {
            let rich = self.rich.read(cx);
            (rich.sheet.clone(), rich.field.clone())
        };
        let room = state.read(cx).input_bounds().size.width - EDGE;
        {
            let mut sheet = sheet.borrow_mut();
            let changed = sheet.room != room || sheet.font != self.font || sheet.size != self.size || sheet.line != self.line;
            if changed {
                (sheet.room, sheet.font, sheet.size, sheet.line) = (room, self.font.clone(), self.size, self.line);
                if sheet.raw.contains(OBJECT) || sheet.read.lines.iter().any(|line| line.frame.side.is_some()) {
                    let rich = self.rich.downgrade();
                    window.defer(cx, move |window, cx| drop(rich.update(cx, |rich, cx| rich.refit(window, cx))));
                }
            }
        }
        let sheet = sheet.borrow();
        let (mut beside, pictures) = self.beside(state.read(cx), &sheet);
        let chosen = state.read(cx).selected_range();
        let theme = cx.theme().clone();
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            for (number, (place, cid, at)) in pictures.into_iter().enumerate() {
                let mut picture = self.picture(number, place, &cid, &sheet, &chosen, &theme);
                picture.prepaint_as_root(at, size(AvailableSpace::MaxContent, AvailableSpace::MaxContent), window, cx);
                beside.pictures.push(picture);
            }
        });
        beside
    }

    fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, bounds: Bounds<Pixels>, _: &mut (), beside: &mut Beside, window: &mut Window, cx: &mut App) {
        let theme = cx.theme();
        let (band, bar, ink, muted, radius) = (theme.muted, theme.muted_foreground.opacity(0.35), theme.foreground, theme.muted_foreground, theme.radius);
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            for bounds in &beside.bands {
                window.paint_quad(fill(*bounds, band).corner_radii(radius));
            }
        });
        self.field.paint(window, cx);
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            for bounds in &beside.bars {
                window.paint_quad(fill(*bounds, bar).corner_radii(px(1.)));
            }
            for (at, sign, quoted) in &beside.signs {
                let run = TextRun { len: sign.len(), font: font(self.font.clone()), color: if *quoted { muted } else { ink }, background_color: None, underline: None, strikethrough: None };
                let sign = window.text_system().shape_line(sign.clone(), self.size, &[run], None);
                let _ = sign.paint(point(at.x - sign.width, at.y), self.line, TextAlign::Left, None, window, cx);
            }
            for picture in &mut beside.pictures {
                picture.paint(window, cx);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use betterletter_core::marks::{Text, picture, typed};
    use gpui_kit::{FontWeight, Hsla, px, size};

    use super::{Palette, looks, rows_under};
    use crate::ui::rich::Sheet;

    fn sheet(text: &str) -> Sheet {
        let mut read = Text::read(text);
        let raw = read.write();
        let pictures = std::collections::HashMap::from([("1".to_string(), ("plan.png".into(), size(400., 100.)))]);
        Sheet { raw, read, pictures, font: "Geist".into(), size: px(14.), line: px(21.), room: px(600.) }
    }

    #[test]
    fn a_picture_gets_the_rows_it_covers() {
        let own = picture("1", "plan.png");
        // 100 pixels and a gap at each end are six rows, and one of them is the line itself.
        assert_eq!(rows_under(&sheet(&own), 0), Some(5));
        assert_eq!(rows_under(&sheet(&format!("see {own}")), 0), Some(6));
        assert_eq!(rows_under(&sheet("see"), 0), Some(0));
    }

    #[test]
    fn only_words_with_looks_are_coloured() {
        let grey = Hsla::default();
        let palette = Palette { ink: grey, link: grey, code: grey, marker: grey, hues: [grey; 7], quote: grey };
        let sheet = sheet(&typed("one **two** three"));
        let found = looks(&sheet.read, &palette);
        assert_eq!(found.len(), 1);
        assert_eq!((betterletter_core::marks::strip(&sheet.raw[found[0].range.clone()]), found[0].style.font_weight), ("two".into(), Some(FontWeight::BOLD)));
    }
}
