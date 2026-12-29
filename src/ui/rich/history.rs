//! What was done to a text, to take it back step by step. The memory the field has by itself knows neither that a word
//! and the marks around it are one thing, nor what a button did to them.

use std::ops::Range;
use std::time::{Duration, Instant};

use betterletter_core::marks::At;

/// Letters typed one after another are taken back together, unless the keys rested for so long between them.
const PAUSE: Duration = Duration::from_millis(1500);
/// How many steps are kept.
const MOST: usize = 1000;

/// Where what was chosen begins and ends.
pub(super) type Span = (At, At);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Typing,
    Erasing,
    /// Something that is always a step of its own.
    Other,
}

/// At `at` of the text, `old` gave way to `new`.
struct Step {
    at: usize,
    old: String,
    new: String,
    /// What was chosen before and after it.
    before: Span,
    after: Span,
    kind: Kind,
    when: Instant,
}

impl Step {
    /// The step that does what this one and the `next` do. `middle` is the text between the two.
    fn and(self, next: Step, middle: &str) -> Step {
        let end = self.at + self.new.len();
        let (from, to) = (self.at.min(next.at), end.max(next.at + next.old.len()));
        let old = [&middle[from..self.at], &self.old, &middle[end..to]].concat();
        let new = [&middle[from..next.at], &next.new, &middle[next.at + next.old.len()..to]].concat();
        Step { at: from, old, new, before: self.before, ..next }
    }
}

#[derive(Default)]
pub(super) struct History {
    done: Vec<Step>,
    undone: Vec<Step>,
    /// The caret is still where the last step left it, so that the next one may go on with it.
    open: bool,
}

impl History {
    /// Keeps how the text `was` became what it is `now`.
    pub fn note(&mut self, was: &str, now: &str, (before, after): (Span, Span), kind: Kind, when: Instant) {
        let (place, new) = difference(was, now);
        if place.is_empty() && new.is_empty() {
            return;
        }
        let mut step = Step { at: place.start, old: was[place].into(), new: new.into(), before, after, kind, when };
        let goes_on = |last: &mut Step| last.kind == kind && kind != Kind::Other && when.duration_since(last.when) < PAUSE;
        if self.open
            && !step.new.contains('\n')
            && let Some(last) = self.done.pop_if(goes_on)
        {
            step = last.and(step, was);
        }
        self.undone.clear();
        self.done.push(step);
        if self.done.len() > MOST {
            self.done.remove(0);
        }
        self.open = true;
    }

    /// The next letter begins a step of its own.
    pub fn close(&mut self) {
        self.open = false;
    }

    /// The text without its last step, and what was chosen then.
    pub fn undo(&mut self, text: &str) -> Option<(String, Span)> {
        let step = self.done.pop()?;
        let before = [text.get(..step.at)?, &step.old, text.get(step.at + step.new.len()..)?].concat();
        let chosen = step.before;
        self.undone.push(step);
        self.open = false;
        Some((before, chosen))
    }

    /// The text with the step that was taken back last.
    pub fn redo(&mut self, text: &str) -> Option<(String, Span)> {
        let step = self.undone.pop()?;
        let after = [text.get(..step.at)?, &step.new, text.get(step.at + step.old.len()..)?].concat();
        let chosen = step.after;
        self.done.push(step);
        self.open = false;
        Some((after, chosen))
    }
}

/// Where `new` differs from `old`, and what stands there instead.
pub(super) fn difference<'a>(old: &str, new: &'a str) -> (Range<usize>, &'a str) {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn at(word: usize) -> Span {
        (At { line: 0, word }, At { line: 0, word })
    }

    /// Notes each text after the one before it.
    fn noted(history: &mut History, texts: &[&str], kind: Kind, start: Instant, pause: Duration) {
        for (number, pair) in texts.windows(2).enumerate() {
            history.note(pair[0], pair[1], (at(pair[0].len()), at(pair[1].len())), kind, start + pause * number as u32);
        }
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

    #[test]
    fn letters_typed_in_one_go_are_one_step() {
        let (mut history, start, quick) = (History::default(), Instant::now(), Duration::from_millis(90));
        noted(&mut history, &["", "a", "ab", "abc"], Kind::Typing, start, quick);
        assert_eq!(history.undo("abc"), Some((String::new(), at(0))));
        assert_eq!(history.redo(""), Some(("abc".into(), at(3))));
        // What was erased comes back as one piece too, but not together with what was typed.
        noted(&mut history, &["abc", "ab", "a"], Kind::Erasing, start, quick);
        assert_eq!(history.undo("a"), Some(("abc".into(), at(3))));
        assert_eq!(history.undo("abc"), Some((String::new(), at(0))));
        assert_eq!(history.undo(""), None);
    }

    #[test]
    fn a_pause_a_new_line_and_a_moved_caret_begin_a_new_step() {
        let start = Instant::now();
        let mut history = History::default();
        noted(&mut history, &["", "a", "ab"], Kind::Typing, start, PAUSE);
        assert_eq!(history.undo("ab"), Some(("a".into(), at(1))));

        let mut history = History::default();
        noted(&mut history, &["", "a", "a\n", "a\nb"], Kind::Typing, start, Duration::ZERO);
        assert_eq!(history.undo("a\nb"), Some(("a".into(), at(1))));

        let mut history = History::default();
        history.note("", "a", (at(0), at(1)), Kind::Typing, start);
        history.close();
        history.note("a", "ab", (at(1), at(2)), Kind::Typing, start);
        assert_eq!(history.undo("ab"), Some(("a".into(), at(1))));
        // Something new makes an end of what could be done again.
        history.note("a", "ax", (at(1), at(2)), Kind::Other, start);
        assert_eq!(history.redo("ax"), None);
        history.note("ax", "axy", (at(2), at(3)), Kind::Typing, start);
        assert_eq!(history.undo("axy"), Some(("ax".into(), at(2))));
    }

    #[test]
    fn steps_that_overlap_become_one() {
        // A mark that comes and goes around the letters makes the change longer than the letter.
        let start = Instant::now();
        let texts = ["one two", "one [t]two", "one [th]two", "one the]two"];
        let mut history = History::default();
        noted(&mut history, &texts, Kind::Typing, start, Duration::ZERO);
        assert_eq!(history.undo(texts[3]), Some((texts[0].into(), at(7))));
        assert_eq!(history.redo(texts[0]).map(|(text, _)| text).as_deref(), Some(texts[3]));
    }
}
