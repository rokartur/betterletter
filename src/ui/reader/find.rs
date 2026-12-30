//! Looking for words in the conversation that is open: every place is marked, and the one at hand is brought into view.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;
use std::time::Duration;

use betterletter_core::{MessageId, find};
use gpui_kit::base::{SelectableText, TextSelection};
use gpui_kit::component::{ActiveTheme as _, Colorize as _};
use gpui_kit::*;

use super::{Entry, Reader, Text};
use crate::settings::Settings;
use crate::ui::BODY;
use crate::ui::find::{FindEvent, marker};

/// What stands above the place at hand when it was out of sight, as a part of the pane.
const ABOVE: f32 = 0.33;
/// What is closer to the edge of the pane than this is out of sight.
const EDGE: Pixels = px(28.);
/// Words that are only in messages folded away open one of them when the user stops typing for this long.
const PAUSE: Duration = Duration::from_millis(500);

/// One text of the conversation: a piece of what someone wrote or of what they quoted.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct Spot {
    pub message: MessageId,
    pub quote: bool,
    pub piece: usize,
}

/// The subject over the conversation; no message has this number.
const TITLE: Spot = Spot { message: 0, quote: false, piece: 0 };

/// A place where the words stand.
struct Hit {
    spot: Spot,
    /// Which one it is in its text.
    number: usize,
    /// Where it starts there.
    start: usize,
    /// How far down its text it is, by the letters.
    share: f32,
}

#[derive(Default)]
pub(super) struct Hits {
    title: Vec<Range<usize>>,
    places: HashMap<Spot, Vec<find::Place>>,
    list: Vec<Hit>,
    at: usize,
    /// The texts with marks in them, and the colours of the marks: of the place at hand, and of the others.
    marked: HashMap<Spot, SharedString>,
    colors: [String; 2],
    /// The place at hand is to come into view as soon as it is laid out, and what it is in unfolds for that.
    seeks: bool,
    unfolds: bool,
    /// Where the texts stand in the window.
    drawn: Rc<RefCell<HashMap<Spot, Bounds<Pixels>>>>,
    waits: Option<Task<()>>,
}

impl Hits {
    /// The HTML of a text with the marks in it.
    pub fn marked(&self, spot: Spot) -> Option<&SharedString> {
        self.marked.get(&spot)
    }

    /// The subject with the marks in it.
    pub fn title(&self, id: ElementId, subject: SharedString, cx: &App) -> SelectableText {
        let own = self.list.get(self.at).filter(|hit| hit.spot == TITLE).map(|hit| hit.number);
        let marks = self.title.iter().enumerate().map(|(number, place)| {
            let (mark, words) = marker(own == Some(number), cx);
            (place.clone(), HighlightStyle { color: Some(words), background_color: Some(mark), ..Default::default() })
        });
        // The places are of the subject there was when it was looked through.
        let marks: Vec<_> = marks.filter(|(place, _)| subject.is_char_boundary(place.start) && subject.is_char_boundary(place.end)).collect();
        SelectableText::new(id, subject).in_paint_order().highlights(marks)
    }

    /// Before the texts are drawn again.
    pub fn clear_drawn(&self) {
        self.drawn.borrow_mut().clear();
    }

    /// Where the place at hand starts in this text, when it is this text that has to come into view.
    pub fn sought(&self, spot: Spot) -> Option<usize> {
        self.list.get(self.at).filter(|hit| self.seeks && hit.spot == spot).map(|hit| hit.start)
    }

    /// Whether the words stand in this part of a message, and which place of those there is the one at hand.
    pub fn in_part(&self, message: MessageId, quote: bool) -> Option<Option<usize>> {
        let part = |hit: &Hit| hit.spot.message == message && hit.spot.quote == quote;
        self.list.iter().any(part).then(|| self.list.get(self.at).filter(|hit| part(hit)).map(|_| self.list[..self.at].iter().filter(|hit| part(hit)).count()))
    }

    /// Whether the place at hand still has to come into view.
    pub fn seeks(&self) -> bool {
        self.seeks
    }

    pub fn drawn(&self) -> Rc<RefCell<HashMap<Spot, Bounds<Pixels>>>> {
        self.drawn.clone()
    }
}

impl Reader {
    /// Opens the bar for the words, or gives it the keyboard again; false when no conversation is here to look in.
    pub fn find(&mut self, window: &mut Window, cx: &mut Context<Reader>) -> bool {
        let words = self.selected(window, cx);
        self.find_words(&words, window, cx)
    }

    /// The same with words to start with.
    pub(super) fn find_words(&mut self, words: &str, window: &mut Window, cx: &mut Context<Reader>) -> bool {
        if self.key().is_none() || self.writing || self.is_hidden(cx) {
            return false;
        }
        // The mark takes the place of the selection, whose colour would lie over it.
        TextSelection::clear(window, cx);
        self.finder.update(cx, |finder, cx| finder.open(Some(words.to_string()), window, cx));
        // What is folded is looked through too.
        let unread: Vec<MessageId> = self.entries.iter().filter(|entry| !entry.is_draft() && matches!(entry.text, Text::No)).map(|entry| entry.message.id).collect();
        for id in unread {
            self.read(id, cx);
        }
        true
    }

    /// Shuts the bar; false when it was not open.
    pub fn stop_finding(&mut self, window: &mut Window, cx: &mut Context<Reader>) -> bool {
        let open = self.finder.read(cx).is_open();
        self.finder.update(cx, |finder, cx| finder.close(window, cx));
        open
    }

    /// Goes `by` places on; without words to go by the bar opens for them.
    pub fn find_step(&mut self, by: isize, window: &mut Window, cx: &mut Context<Reader>) {
        if self.finder.read(cx).is_open() {
            self.finder.update(cx, |finder, cx| finder.go(by, cx));
        } else {
            self.find(window, cx);
        }
    }

    pub(super) fn found(&mut self, event: &FindEvent, window: &mut Window, cx: &mut Context<Reader>) {
        match event {
            FindEvent::Opened | FindEvent::Words | FindEvent::Closed => {
                self.look(cx);
                self.hits.waits = None;
                let Some(hit) = self.hits.list.get(self.hits.at) else { return };
                if self.in_sight(hit.spot) {
                    self.seek(window, cx);
                } else {
                    self.hits.waits = Some(cx.spawn_in(window, async move |this, cx| {
                        cx.background_executor().timer(PAUSE).await;
                        let _ = this.update_in(cx, |this, window, cx| this.seek(window, cx));
                    }));
                }
            }
            FindEvent::Step(by) if !self.hits.list.is_empty() => {
                // A place nobody has seen yet comes first.
                let count = self.hits.list.len();
                let stays = self.hits.list.get(self.hits.at).is_some_and(|hit| !self.in_sight(hit.spot));
                if !stays {
                    self.hits.at = (self.hits.at as isize + by).rem_euclid(count as isize) as usize;
                }
                self.hits.waits = None;
                self.paint(cx);
                self.seek(window, cx);
            }
            _ => {}
        }
    }

    /// Whether the text a place is in is unfolded.
    fn in_sight(&self, spot: Spot) -> bool {
        spot == TITLE || self.entries.iter().any(|entry| entry.message.id == spot.message && entry.open && (entry.quoted || !spot.quote))
    }

    /// Looks for the words in every message: they changed, or the texts did.
    pub(super) fn look(&mut self, cx: &mut Context<Reader>) {
        let words = self.finder.read(cx).words(cx);
        let before = self.hits.list.get(self.hits.at).map(|hit| (hit.spot, hit.start));
        let (mut places, mut list) = (HashMap::new(), Vec::new());
        let mut order: Vec<&Entry> = self.entries.iter().filter(|entry| !words.is_empty() && !entry.is_draft()).collect();
        if cx.global::<Settings>().newest_first {
            order.reverse();
        }
        let title = find::in_line(&self.subject(), &words);
        list.extend(title.iter().enumerate().map(|(number, place)| Hit { spot: TITLE, number, start: place.start, share: 0. }));
        for entry in order {
            let Text::Here(shown) = &entry.text else { continue };
            for (quote, pieces) in [(false, &shown.own), (true, &shown.quote)] {
                for (piece, (_, html)) in pieces.iter().enumerate() {
                    let found = find::places(html, &words);
                    if found.is_empty() {
                        continue;
                    }
                    let spot = Spot { message: entry.message.id, quote, piece };
                    list.extend(found.iter().enumerate().map(|(number, place)| Hit { spot, number, start: place[0].start, share: place[0].start as f32 / html.len() as f32 }));
                    places.insert(spot, found);
                }
            }
        }
        // While the words grow the place at hand stays, else the next one from the top of the pane is it.
        let same = before.and_then(|before| list.iter().position(|hit| (hit.spot, hit.start) == before));
        let at = same.unwrap_or_else(|| {
            let (view, drawn) = (self.scroll.bounds(), self.hits.drawn.borrow());
            // The subject is the first thing in the conversation.
            let title = self.scroll.offset().y > px(-24.);
            let below = |hit: &Hit| {
                if hit.spot == TITLE { title } else { self.in_sight(hit.spot) && drawn.get(&hit.spot).is_some_and(|text| text.top() + text.size.height * hit.share + px(24.) >= view.top()) }
            };
            list.iter().position(below).or_else(|| list.iter().position(|hit| self.in_sight(hit.spot))).unwrap_or(0)
        });
        (self.hits.title, self.hits.places, self.hits.list, self.hits.at) = (title, places, list, at);
        self.paint(cx);
    }

    /// Puts the marks into the texts.
    fn paint(&mut self, cx: &mut Context<Reader>) {
        let colors = colors(cx);
        let mut marked = HashMap::new();
        for entry in &self.entries {
            let Text::Here(shown) = &entry.text else { continue };
            for (quote, pieces) in [(false, &shown.own), (true, &shown.quote)] {
                for (piece, (_, html)) in pieces.iter().enumerate() {
                    let spot = Spot { message: entry.message.id, quote, piece };
                    let Some(places) = self.hits.places.get(&spot) else { continue };
                    let own = self.hits.list.get(self.hits.at).filter(|hit| hit.spot == spot).map(|hit| hit.number);
                    marked.insert(spot, find::marked(html, places, |number| colors[usize::from(own != Some(number))].clone()).into());
                }
            }
        }
        (self.hits.marked, self.hits.colors) = (marked, colors);
        let (at, count) = (self.hits.at, self.hits.list.len());
        self.finder.update(cx, |finder, cx| finder.set_found(at, count, cx));
        cx.notify();
    }

    /// The marks follow the theme.
    pub(super) fn repaint(&mut self, cx: &mut Context<Reader>) {
        if !self.hits.places.is_empty() && self.hits.colors != colors(cx) {
            self.paint(cx);
        }
    }

    /// Brings the place at hand into view, and unfolds what it is in.
    fn seek(&mut self, window: &mut Window, cx: &mut Context<Reader>) {
        let Some(spot) = self.hits.list.get(self.hits.at).map(|hit| hit.spot) else { return };
        self.hold = None;
        if spot == TITLE {
            self.hits.seeks = false;
            let slow = cx.theme().motion_tokens().duration_slow;
            return self.glide_to(px(0.), slow, cx);
        }
        self.hits.seeks = true;
        self.hits.unfolds = !self.in_sight(spot);
        if self.hits.unfolds {
            self.folded = false;
            if let Some(entry) = self.entry(spot.message) {
                entry.open = true;
                entry.quoted |= spot.quote;
            }
            self.mark_soon(window, cx);
        }
        cx.notify();
    }

    /// The place at hand is laid out: the line it is in ends at `bottom` in the window.
    pub(super) fn bring(&mut self, bottom: Pixels, cx: &mut Context<Reader>) {
        if !std::mem::take(&mut self.hits.seeks) {
            return;
        }
        let (view, offset) = (self.scroll.bounds(), self.scroll.offset().y);
        let top = bottom - BODY * cx.global::<Settings>().zoom * 1.55;
        if top < view.top() + EDGE || bottom > view.bottom() - EDGE {
            let slow = cx.theme().motion_tokens().duration_slow;
            let to = offset + view.top() + view.size.height * ABOVE - top;
            // What unfolds makes the conversation longer on the way.
            let end = if self.hits.unfolds { px(-1e9) } else { -self.scroll.max_offset().y };
            self.glide_to(to.clamp(end, px(0.)), slow, cx);
        }
        cx.notify();
    }
}

/// The marks as CSS has them, of the place at hand and of the others. The words on them take the colour that is read best.
fn colors(cx: &App) -> [String; 2] {
    [true, false].map(|at_hand| marker(at_hand, cx).0.to_hex())
}
