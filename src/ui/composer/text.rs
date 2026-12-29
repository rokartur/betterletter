//! The text of a message while it is written: the field with its menu, the signature, and the message it answers.

use std::ops::Range;

use betterletter_core::{html, marks, readable};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::text::TextView;
use gpui_kit::component::{ActiveTheme as _, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::Composer;
use super::files::{is_in_quote, is_in_text};
use crate::post::sign_of;
use crate::settings::Settings;
use crate::ui::motion::{self, Reveal};
use crate::ui::rich::RichField;
use crate::ui::{self, BODY, TEXT};
use crate::{pictures, tr};

/// How many lines an answer under a conversation shows before it scrolls.
const LINES: Range<usize> = 4..14;
pub(super) const LEADING: f32 = 1.5;
/// Around the text, so that it stands under the labels of the head.
const ROOM: Edges<Pixels> = Edges { top: px(16.), right: px(14.), bottom: px(4.), left: px(14.) };
/// The part of it the kit's field has by itself.
const OWN: Edges<Pixels> = Edges { top: px(8.), right: px(10.), bottom: px(8.), left: px(6.) };

/// A text as it was before its looks were taken off, and what was left of it.
pub(super) struct Dressed {
    bare: String,
    text: String,
    signature: String,
    begun: String,
}

impl Composer {
    pub(super) fn pick_emoji(&mut self, window: &mut Window, cx: &mut Context<Composer>) {
        self.text.update(cx, |text, cx| text.focus(window, cx));
        window.show_character_palette();
    }

    /// Turns the message into one without looks: what only stood for them leaves the text. It comes back with them as
    /// long as nothing else was written meanwhile.
    pub(super) fn toggle_plain(&mut self, window: &mut Window, cx: &mut Context<Composer>) {
        let mut text = self.text.read(cx).text().to_string();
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
        } else {
            let dressed = |text: &str| marks::from_plain(text);
            (text, self.signature, self.begun) = (dressed(&text), dressed(&self.signature), dressed(&self.begun));
        }
        self.text.update(cx, |rich, cx| rich.set(&text, window, cx));
        self.touch(cx);
    }

    /// Changes the signature to another one of the account, or takes it away.
    pub(super) fn sign(&mut self, with: &str, window: &mut Window, cx: &mut Context<Composer>) {
        let new = sign_of(with);
        let text = self.text.read(cx).text();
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
            self.text.update(cx, |rich, cx| rich.put_beside(&text, window, cx));
        }
        if self.begun.ends_with(&self.signature) {
            self.begun = self.text.read(cx).text().to_string();
        }
        self.signature = new;
        self.touch(cx);
    }

    /// Takes the quoted message into the text, to be shortened or answered line by line.
    pub(super) fn edit_quote(&mut self, window: &mut Window, cx: &mut Context<Composer>) {
        let Some(quote) = self.draft.quote.take() else { return };
        (self.quoted, self.quote_html) = (false, None);
        let text = self.text.read(cx).text();
        let start = text.trim_end().len();
        let quoted = if self.plain.get() {
            let words = if quote.text.trim().is_empty() { html::to_text(&quote.html) } else { quote.text };
            words.trim().lines().map(|line| if line.starts_with('>') { format!(">{line}") } else { format!("> {line}").trim_end().to_string() }).collect::<Vec<_>>().join("\n")
        } else {
            marks::quoted(marks::from_html(&quote.html).trim_matches('\n'))
        };
        let new = format!("{}\n\n{}\n{quoted}\n", &text[..start], quote.intro);
        self.text.update(cx, |rich, cx| {
            rich.put(&new, 0..0, window, cx);
            rich.focus_start(window, cx);
        });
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
            let page = div().id("preview").track_focus(&self.page).w_full().min_h_0().overflow_y_scroll().px(ROOM.left).pt(ROOM.top).child(self.render_preview(cx));
            let frame = div().flex().flex_col().min_h_0();
            return if whole { frame.flex_1() } else { frame.max_h(px(340.)) }.child(page);
        }
        let frame = div().pt(ROOM.top - OWN.top).pr(ROOM.right - OWN.right).pb(ROOM.bottom).pl(ROOM.left - OWN.left);
        // The field scrolls over its own padding, and the text of an answer starts under its first row.
        let line = window.pixel_snap(size * LEADING);
        let rows = self.text.read(cx).rows(cx).clamp(LINES.start, LINES.end);
        let (composer, look, menu) = (cx.weak_entity(), cx.weak_entity(), cx.weak_entity());
        let field = RichField::new(&self.text, tr!("compose.text"), ui::text_font(self.plain.get(), cx), size, line)
            .more(move |menu, _, cx| Composer::link_menu(&composer, menu, cx))
            .pictures(move |cid, window, cx| drop(look.update(cx, |composer, cx| composer.look_at_picture(cid, window, cx))), move |cid, own, _, cx| Composer::picture_menu(&menu, cid, own, cx));
        // Where the pane has no room for all of it, the field gives way and scrolls.
        let tall = |rows: usize| line * rows as f32 + ROOM.top + OWN.bottom + ROOM.bottom;
        if whole { frame.flex_1().min_h(tall(LINES.start)) } else { frame.h(tall(rows)).min_h(tall(LINES.start - 1)) }.child(field)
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
