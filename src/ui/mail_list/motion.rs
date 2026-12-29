//! How the lines get from where they were to where they are when some of them come or go: what goes folds away, what
//! comes unfolds, and what stays glides along between the two, so that nothing ever lies over anything else. The list
//! itself shows how it ends from the start; the way there is drawn in its place.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

use gpui_kit::{Pixels, SharedString, px};

use super::rows::{HEADING, Line, Sections};

/// What the way is made of.
#[derive(Clone)]
pub enum What {
    Heading(SharedString),
    /// A line, and whether a heading over it says its day.
    Line(Arc<Line>, bool),
}

impl What {
    fn key(&self) -> Key {
        match self {
            What::Heading(title) => Key::Heading(title.clone()),
            What::Line(line, _) => Key::Line(line.conversation.key()),
        }
    }
}

#[derive(PartialEq, Eq, Hash)]
enum Key {
    Heading(SharedString),
    Line(i64),
}

/// Where a piece stands in the window of the list, and how solid it is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Part {
    pub top: Pixels,
    pub height: Pixels,
    pub solid: f32,
}

/// What becomes of a piece.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Way {
    Stays,
    Goes,
    Comes,
}

/// A piece at rest or on its way.
struct Standing {
    what: What,
    part: Part,
    way: Way,
}

struct Piece {
    what: What,
    from: Part,
    to: Part,
    way: Way,
}

impl Piece {
    fn at(&self, done: f32) -> Part {
        let between = |from: f32, to: f32| from + (to - from) * done;
        Part { top: px(between(self.from.top.into(), self.to.top.into())), height: px(between(self.from.height.into(), self.to.height.into())), solid: between(self.from.solid, self.to.solid) }
    }
}

pub struct Motion {
    pub since: Instant,
    /// How the list is scrolled at the end. Once the user scrolls it further the way is over.
    pub offset: Pixels,
    view: Pixels,
    pieces: Vec<Piece>,
}

/// The rows as they stand at rest with the list scrolled to `offset`.
fn placed(sections: &Sections, row: Pixels, offset: Pixels) -> Vec<Standing> {
    let mut all = Vec::new();
    let mut top = offset;
    let mut place = |what: What, height: Pixels| {
        all.push(Standing { what, part: Part { top, height, solid: 1. }, way: Way::Stays });
        top += height;
    };
    for (title, lines) in sections {
        if let Some(title) = title {
            place(What::Heading(title.clone()), HEADING);
        }
        for line in lines {
            place(What::Line(line.clone(), title.is_some()), row);
        }
    }
    all
}

impl Motion {
    /// The way from `old` to `new`, each with how far the list is scrolled then, or from where a way that is not over
    /// has got to. Nothing when nothing moves in the window, which is `view` high.
    pub fn between(old: (&Sections, Pixels), new: (&Sections, Pixels), running: Option<(Motion, f32)>, row: Pixels, view: Pixels, since: Instant) -> Option<Motion> {
        let before = match running {
            Some((motion, done)) => {
                let parts = motion.parts(done);
                motion.pieces.into_iter().zip(parts).filter(|(_, part)| part.height > px(0.)).map(|(piece, part)| Standing { what: piece.what, part, way: piece.way }).collect()
            }
            None => placed(old.0, row, old.1),
        };
        let after = placed(new.0, row, new.1);
        let mut pieces = Vec::with_capacity(before.len().max(after.len()));
        // Where the pieces so far end, at the start of the way and at its end.
        let mut start = before.first().map_or(old.1, |first| first.part.top);
        let mut end = new.1;
        let (mut was, mut is) = (0, 0);
        for (kept_was, kept_is) in in_order(&before, &after).into_iter().map(|(was, is)| (Some(was), Some(is))).chain([(None, None)]) {
            for Standing { what, part, .. } in &before[was..kept_was.unwrap_or(before.len())] {
                pieces.push(Piece { what: what.clone(), from: *part, to: Part { top: end, height: px(0.), solid: 0. }, way: Way::Goes });
                start = part.top + part.height;
            }
            for Standing { what, part, .. } in &after[is..kept_is.unwrap_or(after.len())] {
                // What comes after everything else, as a page read on does, has room already.
                let (height, way) = if kept_is.is_some() { (px(0.), Way::Comes) } else { (part.height, Way::Stays) };
                pieces.push(Piece { what: what.clone(), from: Part { top: start, height, solid: 0. }, to: *part, way });
                start += height;
            }
            let (Some(kept_was), Some(kept_is)) = (kept_was, kept_is) else { break };
            let (from, Standing { what, part: to, .. }) = (before[kept_was].part, &after[kept_is]);
            pieces.push(Piece { what: what.clone(), from, to: *to, way: Way::Stays });
            (start, end) = (from.top + from.height, to.top + to.height);
            (was, is) = (kept_was + 1, kept_is + 1);
        }
        let motion = Motion { since, offset: new.1, view, pieces };
        let moves = motion.pieces.iter().any(|piece| (motion.shows(piece.from) || motion.shows(piece.to)) && (piece.from.solid != piece.to.solid || (piece.from.top - piece.to.top).abs() > px(0.5)));
        moves.then_some(motion)
    }

    fn shows(&self, part: Part) -> bool {
        part.height > px(0.) && part.top < self.view && part.top + part.height > px(0.)
    }

    /// Where every piece is when `done` of the way is behind it. Those that go or come together close and open as one,
    /// from its end, and not each by itself.
    fn parts(&self, done: f32) -> Vec<Part> {
        let mut parts: Vec<Part> = self.pieces.iter().map(|piece| piece.at(done)).collect();
        let mut rest = parts.as_mut_slice();
        for run in self.pieces.chunk_by(|one, next| one.way != Way::Stays && one.way == next.way) {
            let (block, others) = rest.split_at_mut(run.len());
            rest = others;
            if run.len() > 1 {
                let (mut top, end) = (block[0].top, block[run.len() - 1].top + block[run.len() - 1].height);
                for (part, piece) in block.iter_mut().zip(run) {
                    let whole = piece.from.height.max(piece.to.height);
                    (part.top, part.height) = (top, (end - top).min(whole).max(px(0.)));
                    top += part.height;
                }
            }
        }
        parts
    }

    /// What is in the window then.
    pub fn at(&self, done: f32) -> impl Iterator<Item = (&What, Part)> {
        self.pieces.iter().map(|piece| &piece.what).zip(self.parts(done)).filter(|(_, part)| self.shows(*part))
    }
}

/// The parts that are in both lists and in the same order in them, as many as there can be, by their places in both.
/// What changed its place among them goes from the old one and comes to the new.
fn in_order(before: &[Standing], after: &[Standing]) -> Vec<(usize, usize)> {
    let mut places: HashMap<Key, usize> = HashMap::with_capacity(before.len());
    // What was on its way out turns back only when it does not stand anywhere else.
    for leaving in [false, true] {
        for (at, standing) in before.iter().enumerate().filter(|(_, standing)| (standing.way == Way::Goes) == leaving) {
            places.entry(standing.what.key()).or_insert(at);
        }
    }
    let both: Vec<(usize, usize)> = after.iter().enumerate().filter_map(|(is, standing)| places.get(&standing.what.key()).map(|was| (*was, is))).collect();
    // The longest rising run: `tails[n]` ends the best run of n + 1 so far, and each part knows the one before it.
    let mut tails: Vec<usize> = Vec::new();
    let mut previous = vec![usize::MAX; both.len()];
    for (at, (was, _)) in both.iter().enumerate() {
        let run = tails.partition_point(|tail| both[*tail].0 < *was);
        if run > 0 {
            previous[at] = tails[run - 1];
        }
        if run == tails.len() {
            tails.push(at);
        } else {
            tails[run] = at;
        }
    }
    let mut run = Vec::with_capacity(tails.len());
    let mut at = tails.last().copied().unwrap_or(usize::MAX);
    while at != usize::MAX {
        run.push(both[at]);
        at = previous[at];
    }
    run.reverse();
    run
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Instant;

    use betterletter_core::Conversation;
    use gpui_kit::{Pixels, SharedString, px};

    use super::{Motion, What};
    use crate::dates;
    use crate::ui::mail_list::rows::{Line, Sections, Whereabouts};

    const ROW: Pixels = px(80.);
    const VIEW: Pixels = px(600.);

    /// Lines under headings: `[("Today", &[1, 2])]`.
    fn list(parts: &[(&str, &[i64])]) -> Sections {
        let now = dates::now();
        let line = |thread: &i64| Arc::new(Line::new(Conversation { thread: *thread, ..Conversation::default() }, &Whereabouts::default(), true, false, &now));
        parts.iter().map(|(title, keys)| (Some(SharedString::from(title.to_string())), keys.iter().map(line).collect())).collect()
    }

    fn name(what: &What) -> String {
        match what {
            What::Heading(title) => title.to_string(),
            What::Line(line, _) => line.conversation.thread.to_string(),
        }
    }

    fn way(old: &[(&str, &[i64])], new: &[(&str, &[i64])], offsets: (f32, f32)) -> Option<Motion> {
        Motion::between((&list(old), px(offsets.0)), (&list(new), px(offsets.1)), None, ROW, VIEW, Instant::now())
    }

    /// Where every piece is at `done`: its name, where it starts, how high it is. Each starts where the one before it
    /// ends, so none lies over another and none leaves a gap.
    fn stacked(motion: &Motion, done: f32) -> Vec<(String, f32, f32)> {
        let pieces: Vec<_> = motion.pieces.iter().zip(motion.parts(done)).map(|(piece, part)| (name(&piece.what), f32::from(part.top), f32::from(part.height))).collect();
        for pair in pieces.windows(2) {
            assert!((pair[0].1 + pair[0].2 - pair[1].1).abs() < 0.01, "at {done}: {pair:?}");
        }
        pieces.into_iter().filter(|(_, _, height)| *height > 0.).collect()
    }

    fn tops(motion: &Motion, done: f32) -> Vec<(String, f32)> {
        stacked(motion, done).into_iter().map(|(name, top, _)| (name, top)).collect()
    }

    fn named(tops: &[(&str, f32)]) -> Vec<(String, f32)> {
        tops.iter().map(|(name, top)| (name.to_string(), *top)).collect()
    }

    #[test]
    fn the_lines_close_over_one_that_goes() {
        let motion = way(&[("Today", &[1, 2, 3])], &[("Today", &[1, 3])], (0., 0.)).unwrap();
        for done in [0.3, 0.7] {
            stacked(&motion, done);
        }
        assert_eq!(tops(&motion, 0.), named(&[("Today", 0.), ("1", 30.), ("2", 110.), ("3", 190.)]));
        assert_eq!(tops(&motion, 1.), named(&[("Today", 0.), ("1", 30.), ("3", 110.)]));
        assert_eq!(motion.at(0.5).find(|(what, _)| name(what) == "2").unwrap().1.solid, 0.5);
    }

    #[test]
    fn lines_that_go_together_close_from_the_last_one() {
        let motion = way(&[("Today", &[1, 2, 3, 4])], &[("Today", &[1, 4])], (0., 0.)).unwrap();
        assert_eq!(stacked(&motion, 0.25), [("Today", 0., 30.), ("1", 30., 80.), ("2", 110., 80.), ("3", 190., 40.), ("4", 230., 80.)].map(|(name, top, height)| (name.to_string(), top, height)));
        assert_eq!(tops(&motion, 0.5), named(&[("Today", 0.), ("1", 30.), ("2", 110.), ("4", 190.)]));
    }

    #[test]
    fn a_heading_goes_with_its_last_line_and_comes_with_its_first() {
        let motion = way(&[("Today", &[1]), ("Yesterday", &[2, 3])], &[("Yesterday", &[2, 3])], (0., 0.)).unwrap();
        for done in [0., 0.5, 1.] {
            stacked(&motion, done);
        }
        let motion = way(&[("Yesterday", &[2, 3])], &[("Today", &[9, 1]), ("Yesterday", &[2, 3])], (0., 0.)).unwrap();
        stacked(&motion, 0.5);
        assert_eq!(tops(&motion, 0.), named(&[("Yesterday", 0.), ("2", 30.), ("3", 110.)]));
        assert_eq!(tops(&motion, 1.), named(&[("Today", 0.), ("9", 30.), ("1", 110.), ("Yesterday", 190.), ("2", 220.), ("3", 300.)]));
    }

    #[test]
    fn a_line_that_jumps_goes_from_one_place_and_comes_to_the_other() {
        let motion = way(&[("Today", &[1, 2, 3, 4])], &[("Today", &[4, 1, 2, 3])], (0., 0.)).unwrap();
        assert_eq!(stacked(&motion, 0.5).iter().filter(|(name, _, _)| name == "4").count(), 2);
        assert_eq!(tops(&motion, 0.), named(&[("Today", 0.), ("1", 30.), ("2", 110.), ("3", 190.), ("4", 270.)]));
        assert_eq!(tops(&motion, 1.), named(&[("Today", 0.), ("4", 30.), ("1", 110.), ("2", 190.), ("3", 270.)]));
    }

    #[test]
    fn nothing_moves_in_view_when_mail_comes_above_it() {
        // The list was scrolled to the second line and is scrolled further by what came.
        let old: Vec<i64> = (1..20).collect();
        let new: Vec<i64> = (0..20).collect();
        assert!(way(&[("Today", &old)], &[("Today", &new)], (-110., -190.)).is_none());
        assert!(way(&[("Today", &old)], &[("Today", &old)], (0., 0.)).is_none());
        // At the top it pushes the others down, and the last one in view out of it.
        let motion = way(&[("Today", &old)], &[("Today", &new)], (0., 0.)).unwrap();
        assert!(motion.at(0.).any(|(what, _)| name(what) == "8") && !motion.at(1.).any(|(what, _)| name(what) == "8"));
    }

    #[test]
    fn a_page_read_on_has_its_room_at_once() {
        let motion = way(&[("Today", &[1, 2])], &[("Today", &[1, 2, 3, 4])], (0., 0.)).unwrap();
        assert_eq!(tops(&motion, 0.), tops(&motion, 1.));
        // Out of view it is no motion at all.
        let (old, new): (Vec<i64>, Vec<i64>) = ((1..20).collect(), (1..40).collect());
        assert!(way(&[("Today", &old)], &[("Today", &new)], (0., 0.)).is_none());
    }

    #[test]
    fn a_way_goes_on_from_where_another_one_got_to() {
        let lists = [list(&[("Today", &[1, 2, 3, 4])]), list(&[("Today", &[1, 3, 4])]), list(&[("Today", &[1, 4])])];
        let first = Motion::between((&lists[0], px(0.)), (&lists[1], px(0.)), None, ROW, VIEW, Instant::now()).unwrap();
        let there = tops(&first, 0.25);
        let second = Motion::between((&lists[1], px(0.)), (&lists[2], px(0.)), Some((first, 0.25)), ROW, VIEW, Instant::now()).unwrap();
        assert_eq!(tops(&second, 0.), there);
        stacked(&second, 0.5);
        assert_eq!(tops(&second, 1.), named(&[("Today", 0.), ("1", 30.), ("4", 110.)]));
        // Taken back half way, the line that was going unfolds again and does not stand there twice.
        let back = Motion::between((&lists[2], px(0.)), (&lists[0], px(0.)), Some((second, 0.5)), ROW, VIEW, Instant::now()).unwrap();
        assert_eq!(tops(&back, 1.), named(&[("Today", 0.), ("1", 30.), ("2", 110.), ("3", 190.), ("4", 270.)]));
        assert_eq!(stacked(&back, 0.5).len(), 5);
    }
}
