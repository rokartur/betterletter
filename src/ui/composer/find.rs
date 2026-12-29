//! Finding words in the text being written, and putting others in their place. The bar is the one the reader has, and so
//! are the colours of the marks.

use std::ops::Range;

use betterletter_core::find;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::{EditorState, TextDecoration, TextDecorationCollection};
use gpui_kit::*;

use super::Composer;
use crate::ui::find::{FindEvent, marker};

/// The places where the words stand.
pub(super) struct Hits {
    marks: TextDecorationCollection,
    places: Vec<Range<usize>>,
    at: usize,
    /// Where the search goes on from: where the caret was, then the place at hand.
    from: usize,
    dark: bool,
}

impl Hits {
    pub fn new(text: &Entity<EditorState>, cx: &mut App) -> Hits {
        let marks = text.update(cx, |text, cx| text.create_decorations_collection(Vec::new(), cx));
        Hits { marks, places: Vec::new(), at: 0, from: 0, dark: false }
    }
}

impl Composer {
    /// Opens the bar with the words that are selected, or with those looked for last.
    pub(super) fn find(&mut self, window: &mut Window, cx: &mut Context<Composer>) {
        if self.is_redirect() {
            return cx.propagate();
        }
        if self.preview {
            self.toggle_preview(window, cx);
        }
        let text = self.text.read(cx);
        let selected = text.selected_text().to_string();
        self.hits.from = text.selected_range().start;
        self.finder.update(cx, |finder, cx| finder.open(Some(selected), window, cx));
    }

    pub(super) fn find_step(&mut self, by: isize, window: &mut Window, cx: &mut Context<Composer>) {
        if self.finder.read(cx).is_open() { self.finder.update(cx, |finder, cx| finder.go(by, cx)) } else { self.find(window, cx) }
    }

    pub(super) fn found(&mut self, event: &FindEvent, window: &mut Window, cx: &mut Context<Composer>) {
        let (at, count) = (self.hits.at, self.hits.places.len());
        match event {
            FindEvent::Opened | FindEvent::Closed => self.look(cx),
            FindEvent::Words => {
                self.look(cx);
                self.show_hit(cx);
            }
            FindEvent::Step(by) if count > 0 => {
                // The place at hand comes first when it was only marked so far.
                let there = self.text.read(cx).selected_range() == self.hits.places[at];
                if there || *by < 0 {
                    self.hits.at = (at as isize + by).rem_euclid(count as isize) as usize;
                }
                self.paint(cx);
                self.show_hit(cx);
            }
            FindEvent::Replace { all: true } if count > 0 => {
                let instead = self.finder.read(cx).instead(cx);
                let places = std::mem::take(&mut self.hits.places);
                self.text.update(cx, |text, cx| text.replace_ranges(places.into_iter().map(|place| (place, instead.clone())), window, cx));
                self.look(cx);
            }
            FindEvent::Replace { .. } if count > 0 => {
                let instead = self.finder.read(cx).instead(cx);
                let place = self.hits.places[at].clone();
                // What was put there is not looked through again.
                self.hits.from = place.start + instead.len();
                self.text.update(cx, |text, cx| {
                    text.set_selected_range(place.clone(), cx);
                    text.replace_ranges([(place, instead)], window, cx);
                });
                self.look(cx);
                self.show_hit(cx);
            }
            _ => {}
        }
    }

    /// The text changed under the marks.
    pub(super) fn look_from_caret(&mut self, cx: &mut Context<Composer>) {
        self.hits.from = self.text.read(cx).selected_range().start;
        self.look(cx);
    }

    /// Looks for the words again: they changed, or the text did.
    fn look(&mut self, cx: &mut Context<Composer>) {
        let words = self.finder.read(cx).words(cx);
        if words.is_empty() && self.hits.places.is_empty() {
            return;
        }
        self.hits.places = find::written(&self.text.read(cx).value(), &words);
        self.hits.at = self.hits.places.iter().position(|place| place.start >= self.hits.from).unwrap_or(0);
        self.paint(cx);
    }

    fn paint(&mut self, cx: &mut Context<Composer>) {
        let (at, count) = (self.hits.at, self.hits.places.len());
        let marks = self.hits.places.iter().enumerate().map(|(number, place)| {
            let (mark, words) = marker(number == at, cx);
            TextDecoration::new(place.clone(), HighlightStyle { color: Some(words), background_color: Some(mark), ..Default::default() })
        });
        self.hits.marks.set(marks.collect(), cx);
        self.hits.dark = cx.theme().is_dark();
        self.finder.update(cx, |finder, cx| finder.set_found(at, count, cx));
    }

    /// The marks follow the theme.
    pub(super) fn repaint(&mut self, cx: &mut Context<Composer>) {
        if !self.hits.places.is_empty() && self.hits.dark != cx.theme().is_dark() {
            self.paint(cx);
        }
    }

    /// Selects the place at hand, which brings it into view and leaves the caret there for when the bar is gone.
    fn show_hit(&mut self, cx: &mut Context<Composer>) {
        let Some(place) = self.hits.places.get(self.hits.at).cloned() else { return };
        self.text.update(cx, |text, cx| text.set_selected_range(place, cx));
    }
}
