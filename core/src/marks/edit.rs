//! What buttons, keys and typing do to a text.
//!
//! The field it is typed in knows letters only: it takes some out and puts others in, marks among them or not.
//! [`settle`] then says what the text is after that, from what every letter was before.

use std::ops::Range;

use super::{At, Dress, Frame, Line, List, Look, Run, Side, Text, is_mark, web};
use crate::model::Color;

/// What a button changes about letters.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Touch {
    Bold,
    Italic,
    Underline,
    Strike,
    Highlight,
    Code,
    /// None is the colour letters have by themselves.
    Color(Option<Color>),
    /// Steps from the usual size.
    Size(i8),
    /// Takes all looks off. Links stay.
    Nothing,
}

impl Touch {
    /// Whether letters that look like this have it.
    pub fn is_on(self, look: &Look) -> bool {
        match self {
            Touch::Bold => look.bold,
            Touch::Italic => look.italic,
            Touch::Underline => look.underline,
            Touch::Strike => look.strike,
            Touch::Highlight => look.highlight,
            Touch::Code => look.code,
            Touch::Color(color) => look.color == color,
            Touch::Size(size) => look.size == size,
            Touch::Nothing => *look == Look::default(),
        }
    }

    /// The look after it was put on, or taken off.
    pub fn change(self, look: Look, on: bool) -> Look {
        match self {
            Touch::Bold => Look { bold: on, ..look },
            Touch::Italic => Look { italic: on, ..look },
            Touch::Underline => Look { underline: on, ..look },
            Touch::Strike => Look { strike: on, ..look },
            Touch::Highlight => Look { highlight: on, ..look },
            Touch::Code => Look { code: on, ..look },
            Touch::Color(color) => Look { color, ..look },
            Touch::Size(size) => Look { size, ..look },
            Touch::Nothing => Look::default(),
        }
    }

    /// Whether the button takes it off again where all letters have it. A choice from several stays what it is.
    pub fn is_switch(self) -> bool {
        !matches!(self, Touch::Color(_) | Touch::Size(_) | Touch::Nothing)
    }
}

/// What a button changes about whole lines.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Turn {
    /// Makes them items, with numbers or bullets, or lines again when all are that already.
    List { numbers: bool },
    /// Moves items this many levels in or out.
    Level(i8),
    /// The same with quotes.
    Quote(i8),
    /// None is the left.
    Side(Option<Side>),
}

/// One change of a text: `old` of it gave way to `new` bytes. Of several, each is told in the text the last one left.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Edit {
    pub old: Range<usize>,
    pub new: usize,
}

impl Edit {
    /// What made `now` of `was`, when the caret stands behind what is new. None when they are the same.
    pub fn between(was: &str, now: &str, caret: usize) -> Option<Edit> {
        if was == now {
            return None;
        }
        let same = |one: &mut dyn Iterator<Item = (char, char)>| one.take_while(|(one, other)| one == other).map(|(one, _)| one.len_utf8()).sum::<usize>();
        // Of a letter typed next to the same one, only the caret tells which of the two it is.
        let end = same(&mut was.chars().rev().zip(now[now.floor_char_boundary(caret)..].chars().rev()));
        let start = same(&mut was[..was.len() - end].chars().zip(now[..now.len() - end].chars()));
        Some(Edit { old: start..was.len() - end, new: now.len() - end - start })
    }
}

/// A piece of a text that was changed: how long it is, and where the old text had it. None for what is new.
type Part = (usize, Option<usize>);

fn parts(length: usize, edits: &[Edit]) -> Vec<Part> {
    let mut parts = vec![(length, Some(0))];
    for Edit { old, new } in edits {
        let mut next = Vec::with_capacity(parts.len() + 2);
        let (mut start, mut put) = (0, false);
        for (length, from) in parts {
            let end = start + length;
            if start < old.start {
                next.push((end.min(old.start) - start, from));
            }
            if !put && end >= old.start {
                put = true;
                next.push((*new, None));
            }
            if end > old.end {
                let gone = old.end.max(start) - start;
                next.push((length - gone, from.map(|from| from + gone)));
            }
            start = end;
        }
        if !put {
            next.push((*new, None));
        }
        next.retain(|(length, _)| *length > 0);
        parts = next;
    }
    parts
}

/// The look of letters typed between two others. Only what is in the middle of a link belongs to it.
fn between(before: Option<&Run>, behind: Option<&Run>) -> Dress {
    let mut own = before.or(behind).map(|run| run.dress.clone()).unwrap_or_default();
    own.link = link_around(before, behind);
    own
}

fn link_around(before: Option<&Run>, behind: Option<&Run>) -> Option<String> {
    let link = |run: Option<&Run>| run.and_then(|run| run.dress.link.clone());
    link(before).filter(|target| link(behind).as_ref() == Some(target))
}

impl Text {
    /// Changes the letters between two places.
    fn each(&mut self, from: At, to: At, mut change: impl FnMut(&mut Run)) {
        for number in from.line..=to.line.min(self.lines.len() - 1) {
            let line = &mut self.lines[number];
            let start = if number == from.line { from.word } else { 0 };
            let end = if number == to.line { to.word } else { line.len() };
            if start < end {
                let (first, last) = (line.split(start), line.split(end));
                line.runs[first..last].iter_mut().for_each(&mut change);
            }
        }
    }

    /// What all letters between two places look like, or how the next one typed there will. Spaces have a say only where
    /// there is nothing else, and code none.
    pub fn dress(&self, from: At, to: At) -> Dress {
        if from == to {
            let line = &self.lines[from.line];
            return if line.frame.code { Dress::default() } else { between(line.before(from.word), line.behind(from.word)) };
        }
        let (mut own, mut solid): (Option<Dress>, bool) = (None, false);
        for (number, line) in self.lines.iter().enumerate().take(to.line + 1).skip(from.line).filter(|(_, line)| !line.frame.code) {
            let start = if number == from.line { from.word } else { 0 };
            let end = if number == to.line { to.word } else { line.len() };
            for (at, run) in line.placed() {
                let (first, last) = (start.max(at), end.min(at + run.words.len()));
                if first >= last {
                    continue;
                }
                let space = run.picture.is_some() || run.words[first - at..last - at].trim().is_empty();
                if solid && space {
                    continue;
                }
                if !solid && !space {
                    (own, solid) = (None, true);
                }
                own = Some(own.map_or_else(|| run.dress.clone(), |own| own.and(&run.dress)));
            }
        }
        own.unwrap_or_default()
    }

    /// What the lines between two places have in common. Empty ones have no say in where the others stand.
    pub fn frame(&self, from: At, to: At) -> Frame {
        let lines = &self.lines[from.line..=last_of(from, to)];
        let mut own = lines[0].frame;
        if let Some(line) = lines.iter().find(|line| !line.is_empty()) {
            own.side = line.frame.side;
        }
        for Line { frame, runs, .. } in lines {
            own.quote = own.quote.min(frame.quote);
            own.code &= frame.code;
            own.list = own.list.filter(|list| frame.list.is_some_and(|other| other.number.is_some() == list.number.is_some()));
            own.side = own.side.filter(|side| runs.is_empty() || frame.side == Some(*side));
        }
        own
    }

    /// What stands between two places, as a text of its own. A part of one line is only its words: what the line is
    /// belongs to all of it.
    pub fn piece(&self, from: At, to: At) -> Text {
        if from >= to {
            return Text::default();
        }
        let mut lines = self.lines[from.line..=to.line].to_vec();
        let several = lines.len() > 1;
        if let Some(last) = lines.last_mut() {
            let at = last.split(to.word);
            last.runs.truncate(at);
            // Only the line break before it was taken.
            if several && to.word == 0 {
                last.frame = Frame::default();
            }
        }
        let at = lines[0].split(from.word);
        lines[0].runs.drain(..at);
        if from.word > 0 || !several {
            lines[0].frame = Frame::default();
        }
        Text { lines }
    }

    /// Takes out what stands between two places. What is left of both lines is one, of the kind the first was.
    fn cut(&mut self, from: At, to: At) {
        if from >= to {
            return;
        }
        let at = self.lines[to.line].split(to.word);
        let rest = self.lines[to.line].runs.split_off(at);
        let line = &mut self.lines[from.line];
        let at = line.split(from.word);
        line.runs.truncate(at);
        line.runs.extend(rest);
        self.lines.drain(from.line + 1..=to.line);
    }

    /// Adds what stood in a part of the text `old`. `home` is the line of it the last one here begins as.
    fn keep(&mut self, old: &Text, part: Range<usize>, home: &mut Option<usize>) {
        let first = old.lines.partition_point(|line| line.raw.end < part.start);
        for (number, line) in old.lines.iter().enumerate().skip(first) {
            for run in &line.runs {
                let (from, to) = (part.start.max(run.raw.start), part.end.min(run.raw.start + run.words.len()));
                let Some(own) = self.lines.last_mut() else { return };
                if from >= to || run.picture.is_some() && (to - from < run.words.len() || own.frame.code) {
                    continue;
                }
                // One that joins a line of which nothing is left stays what it was; so does the rest of one, when nobody
                // had made anything of that line.
                if own.is_empty() && home.is_some_and(|was| was != number && (part.start <= line.head || old.lines[was].is_empty() && old.lines[was].frame == Frame::default())) {
                    own.frame = line.frame;
                }
                own.runs.push(Run { words: run.words[from - run.raw.start..to - run.raw.start].into(), ..run.clone() });
            }
            if line.raw.end >= part.end || number + 1 >= old.lines.len() {
                break;
            }
            self.lines.push(Line { frame: old.lines[number + 1].frame, ..Line::default() });
            *home = Some(number + 1);
        }
    }

    /// Adds what was typed or put in. `looks` is what it looks like where it says nothing of its own, else that follows
    /// from the letters around it; `behind` is the next one.
    fn put(&mut self, words: &str, looks: Option<&Dress>, behind: Option<&Run>) {
        let dressed = words.contains(is_mark);
        let mut home = self.lines.last().map(|line| line.frame).unwrap_or_default();
        for (number, line) in Text::read(words).lines.into_iter().enumerate() {
            if number > 0 {
                if let Some(List { number: Some(number), .. }) = &mut home.list {
                    *number = 0;
                }
                self.lines.push(Line { frame: home, ..Line::default() });
            }
            let Some(own) = self.lines.last_mut() else { return };
            // Lines that are something by themselves stay that, within the quote they are put in.
            if line.frame != Frame::default() && own.is_empty() {
                own.frame = Frame { quote: home.quote + line.frame.quote, ..line.frame };
            }
            if dressed {
                let code = own.frame.code;
                own.runs.extend(line.runs.into_iter().filter(|run| !code || run.picture.is_none()));
            } else if !line.is_empty() {
                let last = own.runs.last();
                let dress = looks.map_or_else(|| between(last, behind), |looks| Dress { link: link_around(last, behind), ..looks.clone() });
                own.runs.push(Run { words: line.words(), dress, ..Run::default() });
            }
        }
    }

    /// The first letters that stand in a part of the text.
    pub fn first_in(&self, part: Range<usize>) -> Option<&Run> {
        self.lines.iter().skip_while(|line| line.raw.end < part.start).take_while(|line| line.raw.start < part.end).flat_map(|line| &line.runs).find(|run| {
            let letters = run.raw.start..run.raw.start + run.words.len();
            letters.start < part.end && part.start < letters.end
        })
    }

    /// The lines between two places.
    fn touched(&mut self, from: At, to: At) -> &mut [Line] {
        &mut self.lines[from.line..=last_of(from, to)]
    }
}

/// The last line between two places. What ends at the beginning of a line does not reach into it.
fn last_of(from: At, to: At) -> usize {
    if to.word == 0 && to.line > from.line { to.line - 1 } else { to.line }
}

/// What the text is after `edits` made `now` of `was`, and where the caret is in it. Every letter that stayed looks as it
/// did, every line that stayed is what it was; what is new looks like `typing`, or like what was there before it.
pub fn settle(was: &str, edits: &[Edit], now: &str, typing: Option<&Dress>, caret: usize) -> (String, usize) {
    let old = Text::read(was);
    let parts = parts(was.len(), edits);
    let mut new = Text::default();
    // Where nothing of it is left, the text begins as anything.
    if parts.iter().any(|(_, from)| from.is_some()) {
        new.lines[0].frame = old.lines[0].frame;
    }
    let (mut home, mut place) = (Some(0), At::default());
    // Where the old text goes on after the last part, and where this one is in the new text.
    let (mut last, mut at) = (0, 0);
    for (number, (length, from)) in parts.iter().enumerate() {
        let end = at + length;
        match from {
            Some(from) => {
                let part = *from..from + length;
                if (at + 1..end).contains(&caret) {
                    let middle = from + (caret - at);
                    new.keep(&old, part.start..middle, &mut home);
                    place = new.end();
                    new.keep(&old, middle..part.end, &mut home);
                } else {
                    new.keep(&old, part.clone(), &mut home);
                }
                last = part.end;
            }
            None => {
                let next = parts[number + 1..].iter().find_map(|(_, from)| *from);
                let behind = next.map(|next| old.place(next)).and_then(|at| old.lines[at.line].behind(at.word));
                let gone = old.first_in(last..next.unwrap_or(was.len()).max(last)).map(|run| &run.dress);
                new.put(&now[at..end], typing.or(gone), behind);
                if new.lines.len() > 1 && now[at..end].contains('\n') {
                    home = None;
                }
                if (at + 1..end).contains(&caret) {
                    place = new.end();
                }
            }
        }
        at = end;
        if at == caret {
            place = new.end();
        }
    }
    let text = new.write();
    (text, new.raw(place))
}

/// Puts words in the places of others, which look like the first letter that stood there.
pub fn replace(text: &str, mut places: Vec<(Range<usize>, String)>) -> String {
    places.sort_by_key(|(place, _)| std::cmp::Reverse(place.start));
    let mut now = text.to_string();
    let mut edits = Vec::with_capacity(places.len());
    for (place, words) in places {
        now.replace_range(place.clone(), &words);
        edits.push(Edit { new: words.len(), old: place });
    }
    settle(text, &edits, &now, None, 0).0
}

/// Puts a text, or words without looks, in the place of `range`.
pub fn insert(text: &str, range: Range<usize>, piece: &str) -> (String, usize) {
    let now = format!("{}{piece}{}", &text[..range.start], &text[range.end..]);
    settle(text, &[Edit { new: piece.len(), old: range.clone() }], &now, None, range.start + piece.len())
}

/// A text with every line of it one quote level deeper.
pub fn quoted(text: &str) -> String {
    let mut text = Text::read(text);
    text.lines.iter_mut().for_each(|line| line.frame.quote = line.frame.quote.saturating_add(1));
    text.write()
}

/// Words that look like this, as a text of their own.
pub fn dressed(words: &str, dress: Dress) -> String {
    let mut text = Text::plain(words);
    text.lines.iter_mut().flat_map(|line| &mut line.runs).for_each(|run| run.dress = dress.clone());
    text.write()
}

/// Reads a text, changes it between two places, and writes it again.
fn change(text: &str, range: Range<usize>, change: impl FnOnce(&mut Text, At, At)) -> (String, Range<usize>) {
    let mut own = Text::read(text);
    let (from, to) = (own.place(range.start), own.place(range.end));
    change(&mut own, from, to);
    let text = own.write();
    (text, own.range(from, to))
}

/// Gives the letters of `range` a look, or takes it off when all have it.
pub fn toggle(text: &str, range: Range<usize>, touch: Touch) -> (String, Range<usize>) {
    change(text, range, |text, from, to| {
        let on = !touch.is_switch() || !touch.is_on(&text.dress(from, to).look);
        text.each(from, to, |run| run.dress.look = touch.change(run.dress.look, on));
    })
}

/// Makes the lines `range` touches something else.
pub fn turn(text: &str, range: Range<usize>, how: Turn) -> (String, Range<usize>) {
    change(text, range, |text, from, to| {
        let lines = text.touched(from, to);
        match how {
            Turn::List { numbers } => {
                let off = lines.iter().all(|line| line.frame.list.is_some_and(|list| list.number.is_some() == numbers));
                for Line { frame, .. } in lines {
                    let level = frame.list.map_or(0, |list| list.level);
                    frame.code = false;
                    frame.list = (!off).then_some(List { level, number: numbers.then_some(0) });
                }
            }
            Turn::Level(by) => lines.iter_mut().filter_map(|line| line.frame.list.as_mut()).for_each(|list| {
                list.level = list.level.saturating_add_signed(by);
                // It counts among those of its new level.
                list.number = list.number.map(|_| 0);
            }),
            Turn::Quote(by) => lines.iter_mut().for_each(|line| line.frame.quote = line.frame.quote.saturating_add_signed(by)),
            Turn::Side(side) => lines.iter_mut().filter(|line| line.frame.list.is_none()).for_each(|line| line.frame.side = side),
        }
    })
}

/// What Enter does in place of `range`: the next line is what this one is. An item with nothing in it goes a level up or
/// ends its list, and an empty line ends a quote and code. `alone` makes a line that is no item, in the middle of a list.
pub fn enter(text: &str, range: Range<usize>, alone: bool) -> (String, usize) {
    let mut own = Text::read(text);
    let (from, to) = (own.place(range.start), own.place(range.end));
    own.cut(from, to);
    let ends = own.lines.get(from.line + 1).is_none_or(|line| !line.frame.code);
    let line = &mut own.lines[from.line];
    let frame = &mut line.frame;
    let fence = line.runs.first().is_some_and(|run| run.words.starts_with("```")) && line.runs.iter().map(|run| run.words.len()).sum::<usize>() == from.word;
    let mut place = At { word: 0, ..from };
    if fence && (!frame.code || line.runs[0].words.trim_end() == "```") {
        // As it is written elsewhere, code begins and ends with such a line.
        frame.code ^= true;
        line.runs.clear();
    } else if line.runs.is_empty() && frame.code && ends {
        frame.code = false;
    } else if line.runs.is_empty()
        && !frame.code
        && let Some(list) = &mut frame.list
    {
        match list.level.checked_sub(1) {
            Some(level) if !alone => list.level = level,
            _ => frame.list = None,
        }
    } else if line.runs.is_empty() && !frame.code && frame.quote > 0 {
        frame.quote = 0;
    } else {
        let mut next = *frame;
        match &mut next.list {
            list if alone => *list = None,
            Some(List { number: Some(number), .. }) => *number = 0,
            _ => {}
        }
        let at = line.split(from.word);
        let runs = line.runs.split_off(at);
        place.line += 1;
        own.lines.insert(place.line, Line { frame: next, runs, ..Line::default() });
    }
    let text = own.write();
    (text, own.raw(place))
}

/// What Backspace does at the beginning of a line that is more than a line: it is that no longer, or it joins the one
/// before when that is the same. None where the field knows by itself what to do.
pub fn back(text: &str, caret: usize) -> Option<(String, usize)> {
    let mut own = Text::read(text);
    let mut place = own.place(caret);
    let frame = own.lines[place.line].frame;
    if place.word > 0 || frame == Frame::default() {
        return None;
    }
    let same = place.line.checked_sub(1).map(|before| own.lines[before].frame).is_some_and(|before| (before.quote, before.code, before.side) == (frame.quote, frame.code, frame.side));
    let line = &mut own.lines[place.line].frame;
    if frame.list.is_some() {
        line.list = None;
    } else if same {
        let runs = own.lines.remove(place.line).runs;
        place.line -= 1;
        let before = &mut own.lines[place.line];
        place.word = before.len();
        before.runs.extend(runs);
    } else if frame.code {
        line.code = false;
    } else if frame.quote > 0 {
        line.quote -= 1;
    } else {
        line.side = None;
    }
    let text = own.write();
    Some((text, own.raw(place)))
}

/// The link a place is at: where its words stand, and where it leads.
pub fn link_at(text: &str, range: Range<usize>) -> Option<(Range<usize>, String)> {
    let text = Text::read(text);
    let line = &text.lines[text.place(range.start).line];
    let runs = line.linked();
    let near = |run: &Run| if range.is_empty() { run.raw.start <= range.start && range.start <= run.raw.end } else { run.raw.start < range.end && range.start < run.raw.end };
    let at = runs.iter().position(|run| run.dress.link.is_some() && near(run))?;
    let target = runs[at].dress.link.clone()?;
    let same = |run: &&Run| run.dress.link.as_ref() == Some(&target);
    let first = at - runs[..at].iter().rev().take_while(same).count();
    let last = at + runs[at..].iter().take_while(same).count() - 1;
    Some((runs[first].raw.start..runs[last].raw.end, target))
}

/// Leads the letters of `range` to `target`, or nowhere.
pub fn link(text: &str, range: Range<usize>, target: Option<&str>) -> (String, Range<usize>) {
    change(text, range, |text, from, to| text.each(from, to, |run| run.dress.link = target.map(str::to_string)))
}

/// The number a line begins with, when it is one of a list, and how long all that is.
pub(super) fn number(words: &str) -> Option<(u32, usize)> {
    let digits = words.bytes().take_while(u8::is_ascii_digit).count();
    let rest = &words[digits..];
    (digits <= 3 && (rest.starts_with(". ") || rest.starts_with(") "))).then(|| Some((words[..digits].parse().ok()?, digits + 2))).flatten()
}

/// Makes of what was typed right before the caret the look it stands for: `- ` begins a list, `**words**` are bold.
/// With it goes how the next letters look. None when it stands for nothing.
pub fn formed(text: &str, caret: usize) -> Option<(String, usize, Dress)> {
    let mut own = Text::read(text);
    let at = own.place(caret);
    let before_it = at.line.checked_sub(1).and_then(|line| own.lines[line].frame.list).and_then(|list| list.number).unwrap_or(0);
    let line = &mut own.lines[at.line];
    if line.frame.code {
        return None;
    }
    let words = line.words();
    let typed = &words[..at.word];
    let begun = typed.trim_start_matches(' ');
    let frame = match begun {
        "> " => Some(Frame { quote: line.frame.quote + 1, ..line.frame }),
        _ if line.frame.list.is_some() => None,
        "- " | "* " | "• " => Some((None, line.frame)).map(|(number, frame)| item(number, typed.len() - begun.len(), frame)),
        // "28. " in the middle of nowhere is a date.
        _ => number(begun).filter(|(number, length)| *length == begun.len() && (*number == 1 || *number == before_it + 1)).map(|(number, _)| item(Some(number), typed.len() - begun.len(), line.frame)),
    };
    if let Some(frame) = frame {
        line.frame = frame;
        let (from, looks) = (At { word: 0, ..at }, Dress::default());
        own.cut(from, at);
        let text = own.write();
        return Some((text, own.raw(from), looks));
    }
    let signs = signs(typed)?;
    let next = words[at.word..].chars().next();
    let plain = |word: usize| line.behind(word).is_some_and(|run| !run.dress.look.code && run.dress.link.is_none() && run.picture.is_none());
    if next.is_some_and(char::is_alphanumeric) || !plain(signs.open.start) || !plain(signs.close.start) {
        return None;
    }
    let looks = line.behind(signs.open.start).map(|run| run.dress.clone()).unwrap_or_default();
    let there = |word: usize| At { word, ..at };
    own.each(there(signs.open.end), there(signs.close.start), |run| match &signs.stands {
        Stands::Look(touch) => run.dress.look = touch.change(run.dress.look, true),
        Stands::Link(target) => run.dress.link = Some(target.clone()),
    });
    own.cut(there(signs.close.start), there(signs.close.end));
    own.cut(there(signs.open.start), there(signs.open.end));
    let text = own.write();
    Some((text, own.raw(there(at.word - signs.open.len() - signs.close.len())), looks))
}

fn item(number: Option<u32>, spaces: usize, frame: Frame) -> Frame {
    // Two spaces are a level, as elsewhere.
    Frame { list: Some(List { level: (spaces / 2).min(9) as u8, number }), side: None, ..frame }
}

enum Stands {
    Look(Touch),
    Link(String),
}

/// Signs around words that stand for a look of theirs.
struct Signs {
    open: Range<usize>,
    close: Range<usize>,
    stands: Stands,
}

/// Those that end with the last letter of `typed`.
fn signs(typed: &str) -> Option<Signs> {
    let sign = typed.chars().next_back()?;
    if sign == ')' {
        let middle = typed.rfind("](")?;
        let open = typed[..middle].rfind('[').filter(|open| open + 1 < middle && !typed[..middle].contains("]("))?;
        let target = web(&typed[middle + 2..typed.len() - 1])?;
        return Some(Signs { open: open..open + 1, close: middle..typed.len(), stands: Stands::Link(target) });
    }
    let end = typed.trim_end_matches(sign).len();
    let run = typed.len() - end;
    let touch = match (sign, run) {
        ('*', 2) => Touch::Bold,
        ('*' | '_', 1) => Touch::Italic,
        ('~', 2) => Touch::Strike,
        ('`', 1) => Touch::Code,
        _ => return None,
    };
    if typed[..end].ends_with(char::is_whitespace) {
        return None;
    }
    // The nearest run of as many of them, behind no word and right before one.
    let mut at = end;
    while let Some(found) = typed[..at].rfind(sign) {
        let start = typed[..=found].trim_end_matches(sign).len();
        let open = start..found + 1;
        let (before, behind) = (typed[..start].chars().next_back(), typed[open.end..end].chars().next());
        if open.len() == run && !before.is_some_and(char::is_alphanumeric) && behind.is_some_and(|c| !c.is_whitespace()) {
            return Some(Signs { open, close: end..typed.len(), stands: Stands::Look(touch) });
        }
        at = start;
    }
    None
}

/// Words with signs for their looks, as if somebody had just typed them line by line.
pub fn typed(words: &str) -> String {
    let mut text = String::new();
    for (number, line) in words.split('\n').enumerate() {
        if number > 0 {
            text.push('\n');
        }
        let (mut caret, mut looks) = (text.len(), None);
        for letter in line.chars() {
            let mut now = text.clone();
            now.insert(caret, letter);
            let edit = Edit { old: caret..caret, new: letter.len_utf8() };
            (text, caret) = settle(&text, &[edit], &now, looks.as_ref(), caret + letter.len_utf8());
            looks = None;
            if let Some((new, at, dress)) = formed(&text, caret) {
                (text, caret, looks) = (new, at, Some(dress));
            }
        }
    }
    text
}

/// What Enter does in a text without looks besides a line break: a list and a quote go on with the signs they were typed
/// with, and an item with nothing in it ends its list. None when there is nothing besides.
pub fn enter_plain(text: &str, range: Range<usize>) -> Option<(String, usize)> {
    let from = text[..range.start].rfind('\n').map_or(0, |at| at + 1);
    let line = &text[from..range.start];
    let rest = &text[range.end..];
    let quote = line.len() - line.trim_start_matches(['>', ' ']).len();
    let quote = if line.starts_with('>') { &line[..quote] } else { "" };
    let inner = &line[quote.len()..];
    let begun = inner.trim_start_matches(' ');
    let (indent, bullet) = (&inner[..inner.len() - begun.len()], ["- ", "* ", "• "].into_iter().find(|bullet| begun.starts_with(bullet)));
    let (sign, length) = match (bullet, number(begun)) {
        (Some(bullet), _) => (bullet.to_string(), bullet.len()),
        (None, Some((own, length))) => (format!("{}{}", own + 1, &begun[length - 2..length]), length),
        (None, None) if quote.is_empty() => return None,
        (None, None) => (String::new(), 0),
    };
    let empty = begun[length..].trim().is_empty() && rest.chars().next().is_none_or(|c| c == '\n');
    if empty {
        return Some((format!("{}{rest}", &text[..from]), from));
    }
    let next = format!("\n{quote}{indent}{sign}");
    Some((format!("{}{next}{rest}", &text[..range.start]), range.start + next.len()))
}

#[cfg(test)]
mod tests {
    use super::super::OBJECT;
    use super::super::notes::{boundary, chosen, dice, letters, made, next, random, told};
    use super::*;

    #[test]
    fn what_is_quoted_goes_a_level_deeper() {
        assert_eq!(super::quoted(&made("a\n{>}b\n\n{*}c").1), made("{>}a\n{>>}b\n{>}\n{>*}c").1);
    }

    #[test]
    fn a_quote_put_between_words_leaves_them_what_they_were() {
        let text = "one two";
        let (new, caret) = super::insert(text, 4..4, &format!("\n{}\n", super::quoted("said")));
        let read = crate::marks::Text::read(&new);
        let lines: Vec<_> = read.lines.iter().map(|line| (line.frame.quote, line.words())).collect();
        assert_eq!(lines, [(0, "one ".to_string()), (1, "said".into()), (0, "two".into())]);
        assert_eq!(read.place(caret), crate::marks::At { line: 2, word: 0 });
    }

    #[test]
    fn a_look_goes_on_the_letters_and_comes_off_again() {
        let (red, blue) = (Touch::Color(Some(Color::Red)), Touch::Color(Some(Color::Blue)));
        for (before, touch, after) in [
            ("say ¦hello¦ now", Touch::Bold, "say ¦[b|hello¦] now"),
            ("say ¦[b|hello¦] now", Touch::Bold, "say ¦hello¦ now"),
            ("nie¦waż¦ny", Touch::Italic, "nie¦[i|waż¦]ny"),
            ("[b|one ¦two¦ three]", Touch::Bold, "[b|one ¦]two¦[b| three]"),
            ("[b|one ¦two¦ three]", Touch::Italic, "[b|one ¦][bi|two¦][b| three]"),
            ("[b|one ¦two] three¦", Touch::Bold, "[b|one ¦two three¦]"),
            // Every line has its own, and only spaces do not count.
            ("¦one\n\n{*}two¦", Touch::Underline, "¦[u|one]\n\n{*}[u|two¦]"),
            ("¦[b|one] [b|two¦]", Touch::Bold, "¦one two¦"),
            ("one¦ ¦two", Touch::Highlight, "one¦[h| ¦]two"),
            ("¦a\n{=}b\nc¦", Touch::Strike, "¦[s|a]\n{=}b\n[s|c¦]"),
            ("¦[s|a]\n{=}b\n[s|c¦]", Touch::Strike, "¦a\n{=}b\nc¦"),
            // A colour gives way to another instead of standing around it.
            ("say ¦hello¦ now", red, "say ¦[0|hello¦] now"),
            ("say ¦[0|hello¦] now", red, "say ¦[0|hello¦] now"),
            ("¦[0|a]b¦", blue, "¦[4|ab¦]"),
            ("¦[0|a][4b|b¦]", Touch::Color(None), "¦a[b|b¦]"),
            ("¦[b|a¦]", Touch::Size(2), "¦[b++|a¦]"),
            ("¦[b0|a][i@https://a.pl|b]c¦", Touch::Nothing, "¦a[@https://a.pl|b]c¦"),
            ("a¦b", Touch::Bold, "a¦b"),
        ] {
            let (text, range) = chosen(before);
            let (text, range) = toggle(&text, range, touch);
            assert_eq!(told(&text, range), after, "{before} {touch:?}");
        }
    }

    #[test]
    fn the_buttons_show_what_the_letters_have_in_common() {
        for (notes, looks) in [
            ("a ¦[b|b ][bi|c¦]", "b"),
            ("a¦ [b|b¦]", "b"),
            ("a¦ ¦[b|b]", ""),
            ("¦[0|a][4|b¦]", ""),
            ("¦[+|a][+u|b¦]", "+"),
            ("¦[@https://a.pl|a][b@https://a.pl|b¦]", "@https://a.pl"),
            ("¦[b|a]\n{=}x\n[b|c¦]", "b"),
            // What is typed next looks like the letter before, and like the first one at the start of a line.
            ("[b|a¦]c", "b"),
            ("[b|a]c¦", ""),
            ("¦[b|a]c", "b"),
            ("a¦[b|b]", ""),
            ("[b|a]\n¦", ""),
            // A link ends with its last letter.
            ("[i@https://a.pl|a¦]b", "i"),
            ("[i@https://a.pl|a¦b]", "i@https://a.pl"),
            ("{=}a¦", ""),
        ] {
            let (text, range) = chosen(notes);
            let text = Text::read(&text);
            let (from, to) = text.span(&range);
            assert_eq!(text.dress(from, to).said(), looks, "{notes}");
        }
    }

    #[test]
    fn lines_become_items_quotes_and_stand_elsewhere() {
        let (bullets, numbers) = (Turn::List { numbers: false }, Turn::List { numbers: true });
        for (before, how, after) in [
            ("¦raz\ndwa¦", bullets, "{*}¦raz\n{*}dwa¦"),
            ("{*}¦raz\n{*}dwa¦", bullets, "¦raz\ndwa¦"),
            ("{*}¦raz\ndwa¦", bullets, "{*}¦raz\n{*}dwa¦"),
            ("{*}¦raz\n{*/1}dwa¦", numbers, "{#}¦raz\n{#/1}dwa¦"),
            ("{#}raz\nd¦wa", numbers, "{#}raz\n{#2}d¦wa"),
            ("¦raz\n¦dwa", bullets, "{*}¦raz\n¦dwa"),
            ("{*}raz\n{*}d¦wa", Turn::Level(1), "{*}raz\n{*/1}d¦wa"),
            ("{#}raz\n{#2}d¦wa", Turn::Level(1), "{#}raz\n{#/1}d¦wa"),
            ("{*}raz\n{*/1}d¦wa", Turn::Level(-1), "{*}raz\n{*}d¦wa"),
            // Nothing is deeper than one level under what stands before it.
            ("{*}r¦az", Turn::Level(1), "{*}r¦az"),
            ("a¦b", Turn::Level(1), "a¦b"),
            ("a¦b", Turn::Quote(1), "{>}a¦b"),
            ("{>*}a¦b", Turn::Quote(-1), "{*}a¦b"),
            ("a¦b", Turn::Quote(-1), "a¦b"),
            ("a¦b", Turn::Side(Some(Side::Center)), "{^}a¦b"),
            ("{^}a¦b", Turn::Side(None), "a¦b"),
            ("{*}a¦b", Turn::Side(Some(Side::Right)), "{*}a¦b"),
            ("{^}a¦b", bullets, "{*}a¦b"),
        ] {
            let (text, range) = chosen(before);
            let (text, range) = turn(&text, range, how);
            assert_eq!(told(&text, range), after, "{before} {how:?}");
        }
        let at = |notes: &str| {
            let (text, range) = chosen(notes);
            let text = Text::read(&text);
            let (from, to) = text.span(&range);
            text.frame(from, to).said(false)
        };
        assert_eq!([at("{>*}a¦"), at("{>*}¦a\n{>>*/1}b¦"), at("{*}¦a\nb¦"), at("{*}¦a\n{#}b¦"), at("{^}¦a\n\n{^}b¦"), at("{^}¦a\n{$}b¦"), at("¦\n{$}b¦")], [">*", ">*", "", "", "^", "", "$"]);
    }

    #[test]
    fn a_piece_takes_its_looks_along() {
        for (notes, piece) in [
            ("a ¦[b|b¦ c]", "[b|b]"),
            ("{*}a¦b¦", "b"),
            ("{*}¦ab¦", "ab"),
            ("{>}¦a\n{*}b¦c", "{>}a\n{*}b"),
            ("{>}a¦b\n{*}c¦", "b\n{*}c"),
            // A whole line with its break is one with what it is.
            ("x\n{#}¦a\n¦{#2}b", "{#}a\n"),
            ("¦\n¦b", "\n"),
            ("a¦¦b", ""),
            ("¦a[!c@d lake|]¦", "a[!c@d lake|]"),
        ] {
            // A place at the beginning of a framed line is behind its frame.
            let (text, range) = chosen(&notes.replace("¦{#2}", "{#2}¦"));
            let text = Text::read(&text);
            let (from, to) = text.span(&range);
            let mut own = text.piece(from, to);
            let written = own.write();
            let end = written.len();
            assert_eq!(told(&written, end..end).replace('¦', ""), piece, "{notes}");
        }
        // It comes back the way it left.
        let (text, range) = chosen("{>}¦a [b|b]\n{>*}c¦\nd");
        let read = Text::read(&text);
        let (from, to) = read.span(&range);
        let piece = read.piece(from, to).write();
        let (text, at) = insert("x", 1..1, &format!("\n{piece}"));
        assert_eq!(told(&text, at..at), "x\n{>}a [b|b]\n{>*}c¦");
    }

    #[test]
    fn enter_goes_on_with_what_a_line_is() {
        for (before, after) in [
            ("ab¦c", "ab\n¦c"),
            ("[b|ab¦c]", "[b|ab]\n¦[b|c]"),
            ("{*}ab¦c", "{*}ab\n{*}¦c"),
            ("{#4}a¦", "{#4}a\n{#5}¦"),
            ("{#}a¦\n{#2}b", "{#}a\n{#2}¦\n{#3}b"),
            ("{>}a¦", "{>}a\n{>}¦"),
            ("{^}a¦", "{^}a\n{^}¦"),
            ("a¦b\nc¦d", "a\n¦d"),
            // An empty line is where it ends.
            ("{*}a\n{*/1}¦", "{*}a\n{*}¦"),
            ("{*}a\n{*}¦\nb", "{*}a\n¦\nb"),
            ("{>*}¦", "{>}¦"),
            ("{>}a\n{>}¦\n{>}b", "{>}a\n¦\n{>}b"),
            ("```¦", "{=}¦"),
            ("a\n```rust¦\nb", "a\n{=}¦\nb"),
            ("{=}a\n{=}¦\nb", "{=}a\n¦\nb"),
            ("{=}a\n{=}¦\n{=}b", "{=}a\n{=}\n{=}¦\n{=}b"),
            ("{=}a\n{=}```¦", "{=}a\n¦"),
            ("a ```¦", "a ```\n¦"),
        ] {
            let (text, range) = chosen(before);
            let (text, at) = enter(&text, range, false);
            assert_eq!(told(&text, at..at), after, "{before}");
        }
        for (before, after) in [("{*}a¦b", "{*}a\n¦b"), ("{>#}a¦\n{>#2}b", "{>#}a\n{>}¦\n{>#2}b"), ("{*}a\n{*/1}¦", "{*}a\n¦")] {
            let (text, range) = chosen(before);
            let (text, at) = enter(&text, range, true);
            assert_eq!(told(&text, at..at), after, "{before}");
        }
    }

    #[test]
    fn backspace_takes_off_what_a_line_is_first() {
        for (before, after) in [
            ("{*}¦a", Some("¦a")),
            ("{>}a\n{>*}¦b", Some("{>}a\n{>}¦b")),
            ("{>}a\n{>}¦b", Some("{>}a¦b")),
            ("{>*}a\n{>}¦b", Some("{>*}a¦b")),
            ("{>>}¦a", Some("{>}¦a")),
            ("a\n{>}¦b", Some("a\n¦b")),
            ("{^}¦a", Some("¦a")),
            ("{^}a\n{^}¦b", Some("{^}a¦b")),
            ("a\n{=}¦b", Some("a\n¦b")),
            ("a\n¦b", None),
            ("{*}a¦", None),
        ] {
            let (text, range) = chosen(before);
            assert_eq!(back(&text, range.start).map(|(text, at)| told(&text, at..at)).as_deref(), after, "{before}");
        }
    }

    #[test]
    fn signs_become_what_they_stand_for_as_they_are_typed() {
        for (words, after) in [
            ("- a", "{*}a"),
            ("* a\n• b", "{*}a\n{*}b"),
            ("- a\n  - b\n- c", "{*}a\n{*/1}b\n{*}c"),
            ("1. a\n2) b\n4. d", "{#}a\n{#2}b\n4. d"),
            ("28. Dezember\n2. x\n-x\n1.5 kg", "28. Dezember\n2. x\n-x\n1.5 kg"),
            ("> a\n> > b\n> - c\n>d", "{>}a\n{>>}b\n{>*}c\n>d"),
            ("**b** c", "[b|b] c"),
            ("a *i*, _j_ i ~~s~~: `c d`", "a [i|i], [i|j] i [s|s]: [c|c d]"),
            ("**a *b* c** d", "[b|a ][bi|b][b| c] d"),
            ("[to *tu*](a.pl/x) i [x](y)", "[@https://a.pl/x|to ][i@https://a.pl/x|tu] i [x](y)"),
            // What stands for something else stays.
            ("2 * 3 * 4, a*b*, snake_case_x_, __init__", "2 * 3 * 4, a*b*, snake_case_x_, __init__"),
            ("** a** **a ** **** ~a~ ``x``", "** a** **a ** **** ~a~ ``x``"),
            ("żółć **ż**ć", "żółć [b|ż]ć"),
        ] {
            let text = typed(words);
            if words.contains("[x](y)") {
                assert!(text.ends_with("[x](y)"));
                continue;
            }
            let end = text.len();
            assert_eq!(told(&text, end..end).replace('¦', ""), after, "{words}");
        }
        // Not in the middle of a word, not in code, and not around a line break.
        for notes in ["*a*¦b", "{=}*a*¦", "{*}- ¦", "[c|*a*¦]", "*a\nb*¦", "[@https://a.pl|*a*¦]"] {
            let (text, range) = chosen(notes);
            assert_eq!(formed(&text, range.start), None, "{notes}");
        }
        // What follows looks as it did before.
        let (text, range) = chosen("[u|a **b**¦] c");
        let (text, at, next) = formed(&text, range.start).unwrap();
        assert_eq!((told(&text, at..at).as_str(), next.said().as_str()), ("[u|a ][bu|b¦] c", "u"));
    }

    /// `notes` with the chosen part replaced by what the field put there.
    fn after(notes: &str, piece: &str, typing: Option<&Dress>) -> String {
        let (text, range) = chosen(notes);
        let now = format!("{}{piece}{}", &text[..range.start], &text[range.end..]);
        let caret = range.start + piece.len();
        let (text, at) = settle(&text, &[Edit { old: range, new: piece.len() }], &now, typing, caret);
        told(&text, at..at)
    }

    #[test]
    fn letters_look_like_those_around_them() {
        let bold = Dress::read("b");
        for (before, piece, looks) in [
            ("[b|a¦]c", "x", "[b|ax¦]c"),
            ("¦[b|a]", "x", "[b|x¦a]"),
            ("a¦[b|b]", "x", "ax¦[b|b]"),
            ("[i@https://a.pl|a¦]", "x", "[i@https://a.pl|a][i|x¦]"),
            ("[@https://a.pl|a¦b]", "x", "[@https://a.pl|ax¦b]"),
            ("¦[b|ab¦] c", "x", "[b|x¦] c"),
            ("¦a[b|b¦]", "x", "x¦"),
            ("[0|a]¦[4|b¦][0|c]", "", "[0|a¦c]"),
            ("a[!c@d lake|]¦", "x", "a[!c@d lake|]x¦"),
            ("a¦[!c@d lake|]¦b", "", "a¦b"),
            // A line stays what it is while its beginning does.
            ("{*}a¦b", "\n", "{*}a\n{*}¦b"),
            ("{>}a¦b", "1\n2\n3", "{>}a1\n{>}2\n{>}3¦b"),
            ("{*}¦abc¦", "", "{*}¦"),
            ("a¦\n{*}b¦c", "", "a¦c"),
            ("{*}a¦b\n{>}c¦d", "x", "{*}ax¦d"),
            ("{*}a\n¦\nb¦", "", "{*}a\n¦"),
            // Of a line that is gone nothing goes over to the next.
            ("{*}¦a\n¦b", "", "¦b"),
            ("{*}¦\n¦b", "", "¦b"),
            ("¦\n{*}¦b", "", "{*}¦b"),
            ("¦\n{*}a¦b", "", "{*}¦b"),
            ("{=}a¦", "x", "{=}ax¦"),
        ] {
            assert_eq!(after(before, piece, None), looks, "{before} {piece:?}");
        }
        assert_eq!(after("a¦c", "x", Some(&bold)), "a[b|x¦]c");
        assert_eq!(after("[i@https://a.pl|a¦b]", "x", Some(&bold)), "[i@https://a.pl|a][b@https://a.pl|x¦][i@https://a.pl|b]");
        assert_eq!(after("{=}a¦", "x", Some(&bold)), "{=}ax¦");
        // Nothing of the text is left.
        let (text, _, _) = made("{>*}[b|abc]");
        let mut text = text;
        let was = text.write();
        assert_eq!(settle(&was, &[Edit { old: 0..was.len(), new: 0 }], "", None, 0), (String::new(), 0));
    }

    #[test]
    fn a_piece_with_looks_keeps_them() {
        let piece = |notes: &str| made(notes).1;
        assert_eq!(after("a¦b", &piece("[b|x]\n{*}y"), None), "a[b|x]\n{*}y¦b");
        assert_eq!(after("[i|a¦b]", &piece("[b|x]"), None), "[i|a][b|x¦][i|b]");
        assert_eq!(after("{*}a¦", &piece("[b|x]\ny"), None), "{*}a[b|x]\n{*}y¦");
        assert_eq!(after("¦", &piece("{*}x\ny"), None), "{*}x\ny¦");
        assert_eq!(after("{>}¦", &piece("{>*}x\ny"), None), "{>>*}x\n{>}y¦");
        assert_eq!(after("a\n¦", &piece("[!c@d lake|]"), None), "a\n[!c@d lake|]¦");
        let (text, range) = chosen("a ¦b¦ c");
        let (text, at) = insert(&text, range, &super::dressed("x", Dress::read("@https://a.pl")));
        assert_eq!(told(&text, at..at), "a [@https://a.pl|x¦] c");
    }

    #[test]
    fn several_places_change_at_once() {
        let (text, was, places) = made("[b|one¦] two[i| one¦]");
        let [first, last] = places[..] else { panic!() };
        let (first, last) = (text.raw(first), text.raw(last));
        let mut now = was.clone();
        now.insert(last, 'x');
        now.insert(first, 'x');
        let edits = [Edit { old: last..last, new: 1 }, Edit { old: first..first, new: 1 }];
        let (text, at) = settle(&was, &edits, &now, None, first + 1);
        assert_eq!(told(&text, at..at), "[b|onex¦] two[i| onex]");

        let shown = super::super::Shown::of(&was);
        let places = shown.text.match_indices("one").map(|(at, word)| (shown.there(at..at + word.len()), "raz".to_string())).collect();
        assert_eq!(told(&replace(&was, places), 0..0), "¦[b|raz] two[i| raz]");
    }

    #[test]
    fn a_change_is_found_where_the_caret_is() {
        for (caret, start) in [(1, 0), (2, 1), (3, 2)] {
            assert_eq!(Edit::between("aa", "aaa", caret), Some(Edit { old: start..start, new: 1 }));
        }
        assert_eq!(Edit::between("a ź b", "a ż b", 4), Some(Edit { old: 2..4, new: 2 }));
        assert_eq!(Edit::between("abc", "", 0), Some(Edit { old: 0..3, new: 0 }));
        assert_eq!(Edit::between("abcabc", "abc", 3), Some(Edit { old: 3..6, new: 0 }));
        assert_eq!(Edit::between("a", "a", 1), None);
    }

    #[test]
    fn a_link_is_known_and_changed_as_a_whole() {
        let (text, range) = chosen("a [@https://a.pl|b][b@https://a.pl|c¦d] e");
        let (place, target) = link_at(&text, range).unwrap();
        assert_eq!((super::super::strip(&text[place.clone()]).as_str(), target.as_str()), ("bcd", "https://a.pl"));
        let (text, range) = link(&text, place.clone(), Some("mailto:jan@b.pl"));
        assert_eq!(told(&text, range.clone()), "a ¦[@mailto:jan@b.pl|b][b@mailto:jan@b.pl|cd¦] e");
        assert_eq!(told(&link(&text, range, None).0, 0..0), "¦a b[b|cd] e");
        // One that is only an address counts too.
        let (text, range) = chosen("a https://b.pl¦ c");
        assert_eq!(link_at(&text, range).map(|(place, target)| (text[place].to_string(), target)), Some(("https://b.pl".into(), "https://b.pl".into())));
        let (text, range) = chosen("a¦ https://b.pl c");
        assert_eq!(link_at(&text, range), None);
    }

    #[test]
    fn a_text_without_looks_goes_on_with_its_signs() {
        for (before, after) in [
            ("- a¦", Some("- a\n- ¦")),
            ("9. a¦b", Some("9. a\n10. ¦b")),
            ("  1) a¦", Some("  1) a\n  2) ¦")),
            ("> a¦", Some("> a\n> ¦")),
            ("> - a¦", Some("> - a\n> - ¦")),
            ("- a\n- ¦\nb", Some("- a\n¦\nb")),
            ("> ¦", Some("¦")),
            ("a¦", None),
            ("28.12¦", None),
            ("¦- a", None),
        ] {
            let caret = before.find('¦').unwrap();
            let new = enter_plain(&before.replace('¦', ""), caret..caret).map(|(text, at)| format!("{}¦{}", &text[..at], &text[at..]));
            assert_eq!(new.as_deref(), after, "{before}");
        }
        assert_eq!(enter_plain("- a b c", 3..6), Some(("- a\n- c".into(), 6)));
    }

    #[test]
    fn every_letter_that_stays_looks_as_it_did() {
        let mut roll = dice();
        for _ in 0..30_000 {
            // Letters of two sizes in bytes, and new ones of a third kind.
            let first = [0x4E00, 0x0400][roll(2)];
            let was = random(&mut roll, first).write();
            let mut now = was.clone();
            let mut caret = 0;
            let edits: Vec<Edit> = (0..=roll(3))
                .map(|number| {
                    let (one, other) = (boundary(&now, &mut roll), boundary(&now, &mut roll));
                    let old = if roll(2) == 0 { one..one } else { one.min(other)..one.max(other) };
                    let mut letter = 0xAC00 + 16 * number as u32;
                    let piece: String = if roll(6) == 0 { random(&mut roll, letter).write() } else { (0..roll(4)).map(|_| if roll(4) == 0 { '\n' } else { next(&mut letter) }).collect() };
                    now.replace_range(old.clone(), &piece);
                    caret = old.start + piece.len();
                    Edit { old, new: piece.len() }
                })
                .collect();
            let case = format!("{was:?} {edits:?} {now:?} {caret}");
            let (new, at) = settle(&was, &edits, &now, None, caret);
            let (before, after) = (letters(&was), letters(&new));
            let whole: String = now.chars().filter(|c| !is_mark(*c) && !matches!(c, ' ' | '\n') && !OBJECT.starts_with(*c)).collect();
            assert_eq!(after.iter().map(|(c, _)| *c).collect::<String>(), whole, "{case}");
            assert_eq!(new.matches('\n').count(), now.matches('\n').count(), "{case}");
            assert_eq!(Text::read(&new).write(), new, "{case}");
            assert!(new.is_char_boundary(at), "{case}");
            // The caret stands behind the same letters.
            let count = |text: &str| text.chars().filter(|c| !is_mark(*c) && *c != ' ' && !OBJECT.starts_with(*c)).count();
            assert_eq!(count(&new[..at]), count(&now[..caret]), "{case}");
            let code = Text::read(&new).lines.iter().filter(|line| line.frame.code).map(Line::words).collect::<String>();
            for (letter, dress) in after {
                if let Some((_, own)) = before.iter().find(|(own, _)| *own == letter)
                    && !code.contains(letter)
                {
                    assert_eq!(*own, dress, "{letter} {case}");
                }
            }
            // What changed is found by looking at both, too.
            let edit = Edit::between(&was, &now, caret);
            let rebuilt = edit.map_or(was.clone(), |Edit { old, new }| format!("{}{}{}", &was[..old.start], &now[old.start..old.start + new], &was[old.end..]));
            assert_eq!(rebuilt, now, "{case}");
        }
    }

    #[test]
    fn whatever_is_done_no_word_gets_lost() {
        let mut roll = dice();
        for _ in 0..30_000 {
            let was = random(&mut roll, 0x4E00).write();
            let (one, other) = (boundary(&was, &mut roll), boundary(&was, &mut roll));
            let range = one.min(other)..one.max(other);
            let whole = Text::read(&was);
            let (from, to) = (whole.place(range.start), whole.place(range.end));
            let touch = [Touch::Bold, Touch::Italic, Touch::Color(Some(Color::Blue)), Touch::Color(None), Touch::Size(-1), Touch::Nothing][roll(6)];
            let how = [Turn::List { numbers: false }, Turn::List { numbers: true }, Turn::Level(1), Turn::Level(-1), Turn::Quote(1), Turn::Quote(-1), Turn::Side(Some(Side::Right))][roll(7)];
            for (what, (new, select)) in [
                ("toggle", toggle(&was, range.clone(), touch)),
                ("turn", turn(&was, range.clone(), how)),
                ("link", link(&was, range.clone(), Some("https://b.pl"))),
                ("unlink", link(&was, range.clone(), None)),
            ] {
                let case = format!("{what} {was:?} {range:?} {touch:?} {how:?}");
                let after = Text::read(&new);
                assert_eq!(after.clone().write(), new, "{case}");
                assert_eq!(after.lines.iter().map(Line::words).collect::<Vec<_>>(), whole.lines.iter().map(Line::words).collect::<Vec<_>>(), "{case}");
                assert_eq!((after.place(select.start), after.place(select.end)), (from, to), "{case}");
            }
            let (new, _) = toggle(&was, range.clone(), touch);
            let before = Text::read(&was);
            let (from, to) = before.span(&range);
            let on = !touch.is_switch() || !touch.is_on(&before.dress(from, to).look);
            if from < to && whole.lines.iter().all(|line| !line.frame.code) {
                let chosen: Vec<char> = was[range.clone()].chars().collect();
                for ((letter, old), (_, new)) in letters(&was).into_iter().zip(letters(&new)) {
                    let look = if chosen.contains(&letter) { touch.change(old.look, on) } else { old.look };
                    assert_eq!(new, Dress { look, ..old }, "{letter} {was:?} {range:?} {touch:?}");
                }
            }
            let words = |text: &str| letters(text).into_iter().map(|(c, _)| c).collect::<String>();
            let (new, at) = enter(&was, range.start..range.start, roll(2) == 0);
            assert!(new.is_char_boundary(at) && words(&new) == words(&was), "{was:?} {range:?}");
            assert_eq!(Text::read(&new).write(), new);
            if let Some((new, at)) = back(&was, range.start) {
                assert!(new.is_char_boundary(at) && words(&new) == words(&was), "{was:?} {range:?}");
                assert_eq!(Text::read(&new).write(), new);
            }
        }
    }

    #[test]
    fn signs_anywhere_do_no_harm() {
        let pieces = ["a", "ż", " ", " ", "*", "**", "_", "~~", "`", "[", "](a.pl)", "](", ")", "\n", "- ", "> ", "1. ", "2) ", "```", "\n", "\u{FFFC}", "\u{E0180}", "\u{E0183}"];
        let mut roll = dice();
        for _ in 0..20_000 {
            let words: String = (0..roll(14)).map(|_| pieces[roll(pieces.len())]).collect();
            let text = typed(&words);
            assert_eq!(Text::read(&text).write(), text, "{words:?}");
            let caret = boundary(&text, &mut roll);
            if let Some((new, at, _)) = formed(&text, caret) {
                assert!(new.is_char_boundary(at), "{words:?} {caret}");
            }
            let plain = words.replace(is_mark, "");
            let caret = boundary(&plain, &mut roll);
            if let Some((new, at)) = enter_plain(&plain, caret..caret) {
                assert!(new.is_char_boundary(at), "{plain:?} {caret}");
            }
        }
    }
}
