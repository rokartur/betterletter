//! The message as it will arrive. It is drawn from the text as it is written: the kit's view of HTML knows neither the
//! colours of words nor their sizes.

use std::cell::Cell;
use std::collections::HashMap;
use std::ops::Range;
use std::path::PathBuf;

use betterletter_core::marks::{self, Block, Dress, Item, Look, Run, Side};
use betterletter_core::{Card, Draft, compose, html, readable};
use gpui_kit::component::text::TextView;
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::Composer;
use super::text::LEADING;
use crate::pictures;
use crate::settings::Settings;
use crate::ui::rich::Palette;
use crate::ui::{self, BODY, picture::Picture};

/// The most of a picture in the text that is shown here.
const PICTURE: Size<Pixels> = size(px(560.), px(420.));

/// How large letters of a size are beside the usual ones: 11, 18 and 24 for 14 pixels.
fn scale(size: i8) -> f32 {
    match size {
        2.. => 24. / 14.,
        1 => 18. / 14.,
        0 => 1.,
        _ => 11. / 14.,
    }
}

struct Page {
    size: Pixels,
    palette: Palette,
    ink: Hsla,
    font: SharedString,
    mono: SharedString,
    radius: Pixels,
    /// The pictures of the draft by their Content-IDs.
    pictures: HashMap<String, PathBuf>,
    /// Counts the lines with links, which need names of their own.
    links: Cell<usize>,
}

impl Page {
    fn blocks(&self, text: &str, ink: Hsla) -> Div {
        self.stack(&marks::blocks(text), ink)
    }

    fn stack(&self, blocks: &[Block], ink: Hsla) -> Div {
        v_flex().w_full().children(blocks.iter().map(|block| self.block(block, ink)))
    }

    /// The own words with the previews of their links, each under the line of its link.
    fn letter(&self, text: &str, cards: &[Card]) -> Div {
        let mut left: Vec<&Card> = cards.iter().collect();
        let blocks = marks::blocks(text);
        v_flex().w_full().children(
            blocks.iter().flat_map(|block| std::iter::once(self.block(block, self.ink)).chain(compose::cards_under(block, &mut left).into_iter().map(|card| self.card(card))).collect::<Vec<_>>()),
        )
    }

    fn card(&self, card: &Card) -> AnyElement {
        let muted = self.palette.quote;
        let small = |text: &str| div().w_full().text_size(self.size * 0.93).line_height(relative(1.4)).text_color(muted).child(text.to_string());
        let words = v_flex()
            .flex_1()
            .min_w_0()
            .px_3p5()
            .py_2p5()
            .gap_0p5()
            .child(div().w_full().font_weight(FontWeight::BOLD).line_height(relative(1.4)).child(card.title.clone()))
            .when(!card.text.is_empty(), |this| this.child(small(&card.text)))
            .child(small(&card.site));
        let file = card.picture.as_ref().and_then(|picture| Some((picture, self.pictures.get(&picture.cid)?.clone())));
        let url = card.url.clone();
        let frame = div()
            .id(SharedString::from(format!("letter-card-{url}")))
            .w_full()
            .max_w(px(compose::CARD as f32))
            .my_2()
            .rounded(self.radius * 1.5)
            .border_1()
            .border_color(muted.opacity(0.25))
            .bg(self.palette.code.opacity(0.6))
            .cursor_pointer()
            .on_click(move |_, _, cx| crate::files::browse(&url, cx));
        match file {
            Some((picture, path)) if picture.is_wide() => {
                let ratio = picture.width as f32 / picture.height.max(1) as f32;
                frame.flex().flex_col().child(div().w_full().aspect_ratio(ratio).child(img(path).size_full().object_fit(ObjectFit::Cover).rounded_t(self.radius * 1.5 - px(1.)))).child(words)
            }
            Some((picture, path)) => {
                let largest = picture.width.max(picture.height).max(1) as f32;
                let side = |side: u32| px(side as f32 * compose::CARD_PICTURE as f32 / largest);
                frame.flex().items_start().child(img(path).flex_none().my_3().ml_3().w(side(picture.width)).h(side(picture.height)).rounded(px(6.))).child(words)
            }
            None => frame.flex().child(words),
        }
        .into_any_element()
    }

    fn block(&self, block: &Block, ink: Hsla) -> AnyElement {
        match block {
            Block::Line { runs, .. } if runs.iter().all(|run| run.words.trim().is_empty()) => div().h(self.size * LEADING).into_any_element(),
            Block::Line { side, runs } => self.line(runs, *side, ink).into_any_element(),
            Block::List(items) => v_flex().w_full().children(items.iter().map(|item| self.item(item, ink))).into_any_element(),
            Block::Quote(inner) => div().w_full().my_0p5().pl_3().border_l_2().border_color(self.palette.quote.opacity(0.35)).child(self.stack(inner, self.palette.quote)).into_any_element(),
            Block::Code(code) => div()
                .w_full()
                .my_2()
                .p_3()
                .rounded(self.radius)
                .bg(self.palette.code)
                .text_color(ink)
                .font_family(self.mono.clone())
                .text_size(self.size * 0.93)
                .line_height(relative(LEADING))
                .child(code.clone())
                .into_any_element(),
        }
    }

    fn item(&self, item: &Item, ink: Hsla) -> Div {
        let mark = item.number.map_or_else(|| "•".to_string(), |number| format!("{number}."));
        let mark = div().flex_none().w(self.size * 2.).pr(self.size * 0.5).text_right().text_color(ink).text_size(self.size).line_height(relative(LEADING)).child(mark);
        h_flex().w_full().items_start().pl(self.size * 2. * item.level as f32).child(mark).child(div().flex_1().min_w_0().child(self.line(&item.runs, None, ink)))
    }

    fn line(&self, runs: &[Run], side: Option<Side>, ink: Hsla) -> Div {
        let first = runs.first().map_or(0, |run| run.dress.look.size);
        if runs.iter().all(|run| run.picture.is_none() && run.dress.look.size == first) {
            let line = div().w_full().child(self.words(runs, first, ink));
            return match side {
                Some(Side::Center) => line.text_center(),
                Some(Side::Right) => line.text_right(),
                None => line,
            };
        }
        // Letters of several sizes, and pictures between words, stand side by side and go to the next row one by one.
        let row = h_flex().w_full().flex_wrap().items_end().when(side == Some(Side::Center), |row| row.justify_center()).when(side == Some(Side::Right), |row| row.justify_end());
        // The line letters stand on lies higher in the box of large ones by this much of the difference in size.
        let largest = runs.iter().map(|run| scale(run.dress.look.size)).fold(0., f32::max);
        let lift = |size: i8| self.size * (0.385 * (largest - scale(size)));
        row.children(runs.iter().flat_map(|run| {
            match &run.picture {
                Some(picture) => vec![self.picture(&picture.cid, &picture.name, ink)],
                None => run
                    .words
                    .split_inclusive(' ')
                    // A plain space at the end of a piece would be lost.
                    .map(|word| self.words(&[Run { words: word.replace(' ', "\u{a0}"), ..run.clone() }], run.dress.look.size, ink).pb(lift(run.dress.look.size)).into_any_element())
                    .collect(),
            }
        }))
    }

    fn picture(&self, cid: &str, name: &str, ink: Hsla) -> AnyElement {
        match self.pictures.get(cid) {
            Some(path) => div().my_1().child(Picture::new(path.clone(), PICTURE)).into_any_element(),
            None => self.words(&[Run { words: name.to_string(), dress: Dress { look: Look { italic: true, ..Look::default() }, link: None }, ..Run::default() }], 0, ink).into_any_element(),
        }
    }

    /// Words of one size.
    fn words(&self, runs: &[Run], size: i8, ink: Hsla) -> Div {
        let mut text = String::new();
        let mut looks = Vec::with_capacity(runs.len());
        let mut links: Vec<(Range<usize>, String)> = Vec::new();
        for run in runs {
            let start = text.len();
            text += &run.words;
            let style = self.palette.style(&run.dress, false);
            let font =
                Font { weight: style.font_weight.unwrap_or_default(), style: style.font_style.unwrap_or_default(), ..font(if run.dress.look.code { self.mono.clone() } else { self.font.clone() }) };
            looks.push(TextRun {
                len: run.words.len(),
                font,
                color: style.color.unwrap_or(ink),
                background_color: style.background_color,
                underline: style.underline,
                strikethrough: style.strikethrough,
            });
            if let Some(target) = &run.dress.link {
                links.push((start..text.len(), target.clone()));
            }
        }
        let text = StyledText::new(text).with_runs(looks);
        let line = div().text_size(self.size * scale(size)).line_height(relative(LEADING));
        if links.is_empty() {
            return line.child(text);
        }
        self.links.set(self.links.get() + 1);
        let (places, targets): (Vec<_>, Vec<_>) = links.into_iter().unzip();
        line.child(InteractiveText::new(("preview-line", self.links.get()), text).on_click(places, move |at, _, cx| crate::files::browse(&targets[at], cx)))
    }
}

impl Composer {
    pub(super) fn toggle_preview(&mut self, window: &mut Window, cx: &mut Context<Composer>) {
        if self.is_redirect() {
            return;
        }
        self.preview = !self.preview;
        self.turned = Some(cx.background_executor().now());
        if self.preview {
            // The keys of the composer work on, which need the focus in it.
            self.page.focus(window, cx);
        } else {
            self.text.update(cx, |text, cx| text.focus(window, cx));
        }
        cx.notify();
    }

    pub(super) fn render_preview(&self, cx: &App) -> Div {
        letter(&self.draft, &self.text.read(cx).text(), self.plain.get(), cx)
    }
}

/// A message the way it arrives: what was `typed`, the message it quotes, and what stands under that.
pub fn letter(draft: &Draft, typed: &str, plain: bool, cx: &App) -> Div {
    let theme = cx.theme();
    let page = Page {
        size: BODY * cx.global::<Settings>().zoom,
        palette: Palette::of(cx),
        ink: theme.foreground,
        font: ui::text_font(plain, cx),
        mono: theme.mono_font_family.clone(),
        radius: theme.radius,
        pictures: draft.files.iter().filter_map(|file| Some((file.cid.clone()?, file.path.clone()))).collect(),
        links: Cell::new(0),
    };
    let text = |text: &str| if plain { div().child(text.to_string()) } else { page.blocks(text, page.ink) };
    let quote = draft.quote.as_ref().map(|quote| {
        let intro = format!("<p>{}</p>", html::linked(&quote.intro).replace('\n', "<br>"));
        let read = readable::readable(&if quote.flat { quote.html.clone() } else { format!("<blockquote>{}</blockquote>", quote.html) }, false);
        let sources = page.pictures.clone();
        TextView::html("preview-quote", format!("{intro}{}{}", read.html, read.quote)).selectable(true).image_source(move |address| {
            match address.strip_prefix("cid:").and_then(|cid| sources.get(cid)) {
                Some(path) => path.clone().into(),
                None => pictures::nothing(),
            }
        })
    });
    v_flex()
        .w_full()
        .pb_2()
        .font_family(page.font.clone())
        .text_size(page.size)
        .line_height(relative(LEADING))
        .child(if plain { text(typed) } else { page.letter(typed, &draft.cards) })
        .children(quote.map(|quote| div().mt_2().child(quote)))
        .when(!draft.below.is_empty(), |this| this.child(text(&draft.below)))
}
