//! Text with looks, as the composer holds it: bold words, links, lists, quotes, pictures.
//!
//! It is one string, to be typed in, compared and stored like any other. What is no letter of the words stands in it as
//! marks made of characters that every program draws as nothing and that belong to the letter before them, so that a
//! caret steps over both at once: variation selectors, of which no script uses these. A mark is a sign, what it says in
//! ASCII moved up among them, and an end.
//!
//! A line begins with its frame when it has one: spaces, which leave room for the bullets and bars the field draws there
//! and keep its second row in line with the first, and a mark that says what the line is. In a line, a mark says how the
//! letters look from there on. Every line begins anew, so each can be read by itself.
//!
//! A star or a `>` somebody types is only that. What stands for a look while it is typed becomes one at once
//! ([`formed`]), and until the message leaves nothing has to guess.

use std::ops::Range;

use crate::address;
use crate::html;
use crate::model::Color;

mod edit;
#[cfg(test)]
mod notes;
mod page;
mod taken;

pub use edit::{Edit, Touch, Turn, back, dressed, enter, enter_plain, formed, insert, link, link_at, quoted, replace, settle, toggle, turn, typed};
pub use page::{Block, Item, QUOTE, bare, blocks, copied, rich, rich_with};
pub use taken::{from_draft, from_html, from_plain};

/// The signs a mark begins with, and the one it ends with.
const LOOK: char = '\u{E0180}';
const LINE: char = '\u{E0181}';
const PICTURE: char = '\u{E0182}';
const END: char = '\u{E0183}';
/// How far the letters of a mark are from the ASCII they stand for.
const LIFT: u32 = 0xE0100;
/// The narrowest space there is, for a field that puts the words of a line where they belong to the pixel.
pub const HAIR: char = '\u{200A}';

/// The letter a picture stands for among the words; the mark behind it says which one it is.
pub const OBJECT: &str = "\u{FFFC}";

/// Whether a character is part of a mark and none of the words.
pub fn is_mark(c: char) -> bool {
    matches!(c, '\u{E0120}'..='\u{E01EF}')
}

/// Text from elsewhere, where these characters say nothing and would only be in the way.
pub fn strip(text: &str) -> String {
    text.chars().filter(|c| !is_mark(*c)).collect()
}

/// How letters look.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Look {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    pub highlight: bool,
    pub code: bool,
    pub color: Option<Color>,
    /// Steps from the usual size: 1 and 2 are larger, -1 is smaller.
    pub size: i8,
}

/// All there is to say about letters beside what they are.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Dress {
    pub look: Look,
    /// Where they lead.
    pub link: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Center,
    Right,
}

/// A line that is an item of a list.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct List {
    /// 0 in the outermost list.
    pub level: u8,
    /// None for a bullet. A list counts on from its first number, so 0 is the one that follows.
    pub number: Option<u32>,
}

/// What a line is, whatever its words are.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Frame {
    /// How deep in quotes it is.
    pub quote: u8,
    pub list: Option<List>,
    /// None is the left.
    pub side: Option<Side>,
    pub code: bool,
}

/// One of the draft's files, shown among the words.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Picture {
    pub cid: String,
    pub name: String,
}

/// Letters that look the same.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Run {
    pub words: String,
    pub dress: Dress,
    /// The words are a single [`OBJECT`] then.
    pub picture: Option<Picture>,
    /// Where it stands in the text, the mark of a picture included.
    pub raw: Range<usize>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Line {
    pub frame: Frame,
    pub runs: Vec<Run>,
    /// Where it stands in the text, without the line break.
    pub raw: Range<usize>,
    /// Where its frame ends in the text.
    pub head: usize,
}

/// A text taken apart. There is always a line in it, if only an empty one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Text {
    pub lines: Vec<Line>,
}

/// A place in a text: a line, and a byte of its words.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct At {
    pub line: usize,
    pub word: usize,
}

impl Default for Text {
    fn default() -> Text {
        Text { lines: vec![Line::default()] }
    }
}

impl Dress {
    fn said(&self) -> String {
        let look = &self.look;
        let mut said = String::new();
        for (on, sign) in [(look.bold, 'b'), (look.italic, 'i'), (look.underline, 'u'), (look.strike, 's'), (look.highlight, 'h'), (look.code, 'c')] {
            if on {
                said.push(sign);
            }
        }
        if let Some(at) = look.color.and_then(|color| Color::ALL.iter().position(|own| *own == color)) {
            said += &at.to_string();
        }
        said += match look.size {
            2.. => "++",
            1 => "+",
            0 => "",
            _ => "-",
        };
        if let Some(target) = &self.link {
            said.push('@');
            said += target;
        }
        said
    }

    fn read(said: &str) -> Dress {
        let (signs, link) = said.split_once('@').map_or((said, None), |(signs, target)| (signs, Some(target.to_string())));
        let mut look = Look::default();
        for sign in signs.chars() {
            match sign {
                'b' => look.bold = true,
                'i' => look.italic = true,
                'u' => look.underline = true,
                's' => look.strike = true,
                'h' => look.highlight = true,
                'c' => look.code = true,
                '+' => look.size = (look.size + 1).clamp(1, 2),
                '-' => look.size = -1,
                digit => look.color = digit.to_digit(10).and_then(|at| Color::ALL.get(at as usize).copied()),
            }
        }
        Dress { look, link: link.filter(|target| is_address(target)) }
    }

    /// What two have in common.
    fn and(&self, other: &Dress) -> Dress {
        let (one, two) = (&self.look, &other.look);
        Dress {
            look: Look {
                bold: one.bold && two.bold,
                italic: one.italic && two.italic,
                underline: one.underline && two.underline,
                strike: one.strike && two.strike,
                highlight: one.highlight && two.highlight,
                code: one.code && two.code,
                color: one.color.filter(|color| two.color == Some(*color)),
                size: if one.size == two.size { one.size } else { 0 },
            },
            link: self.link.clone().filter(|link| other.link.as_ref() == Some(link)),
        }
    }
}

impl Frame {
    /// The spaces a line with it begins with.
    fn room(&self) -> usize {
        let list = self.list.map_or(0, |list| 6 * (usize::from(list.level) + 1));
        3 * usize::from(self.quote) + list + if self.code { 3 } else { 0 }
    }

    /// `begins` when the number of the item does not follow from the ones before.
    fn said(&self, begins: bool) -> String {
        let mut said = ">".repeat(self.quote.into());
        if let Some(list) = self.list {
            match list.number {
                None => said.push('*'),
                Some(number) if begins && number > 1 => said += &format!("#{number}"),
                Some(_) => said.push('#'),
            }
            if list.level > 0 {
                said += &format!("/{}", list.level);
            }
        }
        match self.side {
            Some(Side::Center) => said.push('^'),
            Some(Side::Right) => said.push('$'),
            None => {}
        }
        if self.code {
            said.push('=');
        }
        said
    }

    fn read(said: &str) -> Frame {
        let mut frame = Frame::default();
        let mut signs = said.chars().peekable();
        while let Some(sign) = signs.next() {
            let mut number = || {
                let mut number = 0u32;
                while let Some(digit) = signs.peek().and_then(|sign| sign.to_digit(10)) {
                    number = number.saturating_mul(10).saturating_add(digit);
                    signs.next();
                }
                number
            };
            match sign {
                '>' => frame.quote = (frame.quote + 1).min(DEEPEST),
                '*' => frame.list = Some(List::default()),
                '#' => frame.list = Some(List { level: 0, number: Some(number()) }),
                '/' => {
                    let level = number().min(DEEPEST.into()) as u8;
                    if let Some(list) = &mut frame.list {
                        list.level = level;
                    }
                }
                '^' => frame.side = Some(Side::Center),
                '$' => frame.side = Some(Side::Right),
                '=' => frame.code = true,
                _ => {}
            }
        }
        frame
    }
}

/// How deep quotes and lists go; what is meant to be deeper stays here.
const DEEPEST: u8 = 9;

/// Adds a mark to the text.
fn mark(sign: char, said: &str, text: &mut String) {
    text.push(sign);
    for byte in said.bytes() {
        let own = matches!(byte, b' '..=b'~') && byte != b'%';
        let written = if own { char::from(byte).to_string() } else { format!("%{byte:02X}") };
        text.extend(written.bytes().filter_map(|byte| char::from_u32(LIFT + u32::from(byte))));
    }
    text.push(END);
}

/// The ASCII letter a letter of a mark stands for.
fn lowered(c: char) -> Option<u8> {
    u32::from(c).checked_sub(LIFT).and_then(|c| u8::try_from(c).ok()).filter(|byte| matches!(byte, b' '..=b'~'))
}

enum Token {
    Letters(Range<usize>),
    /// Its sign, what it says, and where it stands.
    Mark(char, String, Range<usize>),
}

/// What a line is made of. A mark that is not whole says nothing and is left out.
fn tokens(line: &str) -> Vec<Token> {
    let mut tokens = Vec::new();
    let mut at = 0;
    while let Some(first) = line[at..].chars().next() {
        let start = at;
        if !is_mark(first) {
            at = line[at..].find(is_mark).map_or(line.len(), |found| at + found);
            tokens.push(Token::Letters(start..at));
            continue;
        }
        at += first.len_utf8();
        if matches!(first, LOOK | LINE | PICTURE) {
            let said: Vec<u8> = line[at..].chars().map_while(lowered).collect();
            // All of them are as long as the first.
            at += said.len() * first.len_utf8();
            if line[at..].starts_with(END) {
                at += END.len_utf8();
                tokens.push(Token::Mark(first, percent_encoding::percent_decode(&said).decode_utf8_lossy().into_owned(), start..at));
            }
        }
    }
    tokens
}

impl Line {
    /// Reads the line that stands at `from` in its text.
    fn read(line: &str, from: usize) -> Line {
        let mut read = Line { raw: from..from + line.len(), head: from, ..Line::default() };
        let mut dress = Dress::default();
        let mut framed = false;
        for token in tokens(line) {
            match token {
                Token::Letters(range) => {
                    for words in line[range].split_inclusive(OBJECT) {
                        let at = from + (words.as_ptr() as usize - line.as_ptr() as usize);
                        let (own, object) = words.strip_suffix(OBJECT).map_or((words, false), |own| (own, true));
                        let mut push = |words: &str, at: usize| read.runs.push(Run { words: words.into(), dress: dress.clone(), picture: None, raw: at..at + words.len() });
                        if !own.is_empty() {
                            push(own, at);
                        }
                        if object {
                            push(OBJECT, at + own.len());
                        }
                    }
                }
                Token::Mark(LINE, said, range) => {
                    if !framed && read.runs.iter().all(|run| run.words.chars().all(|c| matches!(c, ' ' | HAIR))) {
                        framed = true;
                        read.runs.clear();
                        (read.frame, read.head) = (Frame::read(&said), from + range.end);
                    }
                }
                Token::Mark(LOOK, said, _) => dress = Dress::read(&said),
                Token::Mark(_, said, range) => {
                    if let Some(run) = read.runs.last_mut().filter(|run| run.words == OBJECT && run.picture.is_none() && run.raw.end == from + range.start) {
                        let (cid, name) = said.split_once(' ').unwrap_or((&said, ""));
                        run.picture = Some(Picture { cid: cid.into(), name: name.into() });
                        run.raw.end = from + range.end;
                    }
                }
            }
        }
        // One that says of no picture which it is.
        read.runs.retain(|run| run.words != OBJECT || run.picture.is_some());
        read
    }

    /// How long its words are.
    pub fn len(&self) -> usize {
        self.runs.iter().map(|run| run.words.len()).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.runs.is_empty()
    }

    pub fn words(&self) -> String {
        self.runs.iter().map(|run| run.words.as_str()).collect()
    }

    /// Its runs, each with where its words start in the line.
    fn placed(&self) -> impl DoubleEndedIterator<Item = (usize, &Run)> {
        let mut starts = Vec::with_capacity(self.runs.len());
        let mut at = 0;
        for run in &self.runs {
            starts.push(at);
            at += run.words.len();
        }
        starts.into_iter().zip(&self.runs)
    }

    /// Makes a run begin at this byte of the words, and gives its number.
    fn split(&mut self, at: usize) -> usize {
        let found = self.placed().enumerate().find(|(_, (start, run))| at < start + run.words.len()).map(|(number, (start, _))| (number, at.saturating_sub(start)));
        match found {
            None => self.runs.len(),
            Some((number, 0)) => number,
            Some((number, within)) => {
                let run = &mut self.runs[number];
                let rest = Run { words: run.words.split_off(within), dress: run.dress.clone(), picture: None, raw: run.raw.start + within..run.raw.end };
                run.raw.end = rest.raw.start;
                self.runs.insert(number + 1, rest);
                number + 1
            }
        }
    }

    /// What the letter before this place looks like.
    fn before(&self, at: usize) -> Option<&Run> {
        self.placed().find(|(start, run)| *start < at && at <= start + run.words.len()).map(|(_, run)| run)
    }

    /// And the one behind it.
    fn behind(&self, at: usize) -> Option<&Run> {
        self.placed().find(|(start, run)| *start <= at && at < start + run.words.len()).map(|(_, run)| run)
    }

    /// Its runs with the web and mail addresses among the words as the links they are.
    pub fn linked(&self) -> Vec<Run> {
        let words = if self.frame.code { String::new() } else { self.words() };
        let mut line = Line { runs: self.runs.clone(), ..Line::default() };
        for (start, end, target) in html::links(&words) {
            let (first, last) = (line.split(start), line.split(end));
            // One that is in a link or in code already is only its words.
            if line.runs[first..last].iter().all(|run| run.dress.link.is_none() && !run.dress.look.code && run.picture.is_none()) {
                line.runs[first..last].iter_mut().for_each(|run| run.dress.link = Some(target.clone()));
            }
        }
        line.runs
    }
}

/// Counts the items of the lists, line by line.
#[derive(Default)]
struct Counter {
    quote: u8,
    /// The number of the last item at each level, none for a bullet.
    open: Vec<Option<u32>>,
}

impl Counter {
    /// Whether an item starts a list whose numbers follow from nothing.
    fn begins(&self, frame: &Frame) -> bool {
        self.quote != frame.quote || frame.list.is_some_and(|list| self.open.get(usize::from(list.level)).copied().flatten().is_none())
    }

    /// The item the next line is: no list is deeper than one level under the item before, and each counts on from its
    /// first number.
    fn next(&mut self, frame: &Frame) -> Option<List> {
        if self.quote != frame.quote || frame.list.is_none() {
            (self.quote, self.open) = (frame.quote, Vec::new());
        }
        let list = frame.list?;
        let level = usize::from(list.level).min(self.open.len());
        self.open.truncate(level + 1);
        let last = self.open.get(level).copied().flatten();
        let number = list.number.map(|own| last.map_or(own.max(1), |last| last.saturating_add(1)));
        self.open.truncate(level);
        self.open.push(number);
        Some(List { level: level as u8, number })
    }
}

impl Text {
    pub fn read(text: &str) -> Text {
        let mut at = 0;
        let mut counter = Counter::default();
        let lines = text.split('\n').map(|line| {
            let mut read = Line::read(line, at);
            at += line.len() + 1;
            read.frame.list = counter.next(&read.frame);
            read
        });
        Text { lines: lines.collect() }
    }

    /// Words somebody typed without any looks.
    pub fn plain(words: &str) -> Text {
        let words = strip(words).replace("\r\n", "\n").replace('\r', "\n").replace(OBJECT, "");
        Text { lines: words.split('\n').map(|line| Line { runs: vec![Run { words: line.into(), ..Run::default() }], ..Line::default() }).collect() }
    }

    /// The text with its marks: each only where something changes, so that the same text is always the same string. The
    /// lines and runs know where they stand in it afterwards.
    pub fn write(&mut self) -> String {
        self.write_padded(|_| (0, 0))
    }

    /// The same for a field that knows only one way to put a line in the middle or at the right: `pad` says how many
    /// spaces and hair spaces go before the words of a line beside those of its frame. A line without a frame gets none.
    /// Read again, they are gone.
    pub fn write_padded(&mut self, pad: impl Fn(&Line) -> (usize, usize)) -> String {
        self.tidy();
        let mut text = String::with_capacity(self.lines.iter().map(|line| line.len() + 1).sum());
        let mut counter = Counter::default();
        for (number, line) in self.lines.iter_mut().enumerate() {
            if number > 0 {
                text.push('\n');
            }
            let start = text.len();
            let begins = counter.begins(&line.frame);
            counter.next(&line.frame);
            if line.frame != Frame::default() {
                let (spaces, hairs) = pad(line);
                text += &" ".repeat(line.frame.room() + spaces);
                text.extend(std::iter::repeat_n(HAIR, hairs));
                mark(LINE, &line.frame.said(begins), &mut text);
            }
            line.head = text.len();
            let plain = Dress::default();
            let mut last = &plain;
            for run in &mut line.runs {
                if run.dress != *last {
                    mark(LOOK, &run.dress.said(), &mut text);
                }
                let at = text.len();
                text += &run.words;
                if let Some(picture) = &run.picture {
                    mark(PICTURE, &format!("{} {}", picture.cid, picture.name), &mut text);
                }
                run.raw = at..text.len();
                last = &run.dress;
            }
            line.raw = start..text.len();
        }
        text
    }

    /// Brings it into the form it is written in.
    fn tidy(&mut self) {
        if self.lines.is_empty() {
            self.lines.push(Line::default());
        }
        let mut counter = Counter::default();
        for line in &mut self.lines {
            let frame = &mut line.frame;
            frame.quote = frame.quote.min(DEEPEST);
            if frame.code {
                (frame.list, frame.side) = (None, None);
            }
            frame.list = counter.next(frame);
            if frame.list.is_some() {
                frame.side = None;
            }
            let code = frame.code;
            for mut run in std::mem::take(&mut line.runs) {
                if code {
                    run.dress = Dress::default();
                }
                match line.runs.last_mut() {
                    _ if run.words.is_empty() || code && run.picture.is_some() => {}
                    Some(last) if last.dress == run.dress && last.picture.is_none() && run.picture.is_none() => last.words += &run.words,
                    _ => line.runs.push(run),
                }
            }
        }
    }

    /// The place this byte of the written text belongs to.
    pub fn place(&self, raw: usize) -> At {
        let number = self.lines.partition_point(|line| line.raw.start <= raw).saturating_sub(1);
        let line = &self.lines[number];
        let word = line
            .placed()
            .rev()
            .find(|(_, run)| run.raw.start <= raw)
            .map_or(0, |(start, run)| start + if run.picture.is_some() && raw > run.raw.start { OBJECT.len() } else { (raw - run.raw.start).min(run.words.len()) });
        At { line: number, word }
    }

    /// Where this place is in the written text, right behind the letter before it: what is typed there looks like it.
    pub fn raw(&self, at: At) -> usize {
        let Some(line) = self.lines.get(at.line) else { return self.lines.last().map_or(0, |line| line.raw.end) };
        let before = line.placed().find(|(start, run)| *start < at.word && at.word <= start + run.words.len());
        match before {
            Some((_, run)) if run.picture.is_some() => run.raw.end,
            Some((start, run)) => run.raw.start + run.words.floor_char_boundary(at.word - start),
            // Behind the frame, and behind the mark that says how the first letter looks.
            None => line.runs.first().map_or(line.head, |run| run.raw.start),
        }
    }

    /// The same, right before the letter behind it.
    pub fn ahead(&self, at: At) -> usize {
        let behind = self.lines.get(at.line).and_then(|line| line.placed().find(|(start, run)| *start <= at.word && at.word < start + run.words.len()));
        behind.map_or_else(|| self.raw(at), |(start, run)| run.raw.start + run.words.floor_char_boundary(at.word - start))
    }

    /// The bytes between two places, without the marks at both ends.
    pub fn range(&self, from: At, to: At) -> Range<usize> {
        if from >= to {
            let at = self.raw(from);
            return at..at;
        }
        self.ahead(from)..self.raw(to)
    }

    /// The two places a part of the written text reaches from and to.
    pub fn span(&self, range: &Range<usize>) -> (At, At) {
        (self.place(range.start), self.place(range.end))
    }

    pub fn end(&self) -> At {
        At { line: self.lines.len() - 1, word: self.lines.last().map_or(0, Line::len) }
    }
}

/// Where a typed link goes; None when it is not an address.
pub fn web(target: &str) -> Option<String> {
    let target = target.trim();
    if is_address(target) {
        return Some(target.to_string());
    }
    let host = target.split(['/', '?', '#']).next().unwrap_or_default();
    if address::valid(target) {
        return Some(format!("mailto:{target}"));
    }
    (host.contains('.') && !target.contains(char::is_whitespace) && !host.contains([':', '@'])).then(|| format!("https://{target}"))
}

/// Whether a link leads somewhere a message may send its reader to.
fn is_address(target: &str) -> bool {
    let lower = target.to_ascii_lowercase();
    !target.contains(|c: char| c.is_whitespace() || c.is_control()) && ["https://", "http://", "mailto:", "tel:"].iter().any(|scheme| lower.starts_with(scheme))
}

fn is_web(target: &str) -> bool {
    let lower = target.to_ascii_lowercase();
    lower.starts_with("https://") || lower.starts_with("http://")
}

/// The web addresses a text leads to, outside of quotes and code, each with where its words stand.
pub fn links(text: &str) -> Vec<(Range<usize>, String)> {
    let mut found: Vec<(Range<usize>, String)> = Vec::new();
    for line in Text::read(text).lines.iter().filter(|line| line.frame.quote == 0 && !line.frame.code) {
        let mut open = false;
        for run in line.linked() {
            let target = run.dress.link.filter(|target| is_web(target));
            match (target, found.last_mut()) {
                // Its words look different here and there.
                (Some(target), Some((place, last))) if open && *last == target => place.end = run.raw.end,
                (Some(target), _) => {
                    found.push((run.raw, target));
                    open = true;
                }
                (None, _) => open = false,
            }
        }
    }
    found
}

/// A text that is only this picture.
pub fn picture(cid: &str, name: &str) -> String {
    let run = Run { words: OBJECT.into(), picture: Some(Picture { cid: cid.into(), name: name.replace('\n', " ") }), ..Run::default() };
    Text { lines: vec![Line { runs: vec![run], ..Line::default() }] }.write()
}

/// The pictures in a text, each with where it stands.
pub fn pictures(text: &str) -> Vec<(Range<usize>, Picture)> {
    if !text.contains(OBJECT) {
        return Vec::new();
    }
    Text::read(text).lines.into_iter().flat_map(|line| line.runs).filter_map(|run| Some((run.raw, run.picture?))).collect()
}

/// Words taken out of a text, with the way back to where they stand in it.
#[derive(Clone, Debug, Default)]
pub struct Shown {
    pub text: String,
    /// Where each piece of them starts, here and there.
    pieces: Vec<(usize, usize)>,
}

impl Shown {
    /// All the words of a text as they are read.
    pub fn of(text: &str) -> Shown {
        let mut shown = Shown::default();
        for (number, line) in Text::read(text).lines.iter().enumerate() {
            if number > 0 {
                shown.push("\n", line.raw.start - 1);
            }
            for run in line.runs.iter().filter(|run| run.picture.is_none()) {
                shown.push(&run.words, run.raw.start);
            }
        }
        shown
    }

    /// Adds words that stand at `raw`.
    pub fn push(&mut self, words: &str, raw: usize) {
        if !words.is_empty() {
            self.pieces.push((self.text.len(), raw));
            self.text += words;
        }
    }

    /// Where words of it stand in the whole text.
    pub fn there(&self, range: Range<usize>) -> Range<usize> {
        let place = |at: usize| {
            let (own, whole) = self.pieces.get(self.pieces.partition_point(|(own, _)| *own <= at).saturating_sub(1)).copied().unwrap_or_default();
            whole + at - own
        };
        if range.is_empty() {
            return place(range.start)..place(range.start);
        }
        // The end belongs to the last letter, not to the piece that may start right after it.
        place(range.start)..place(range.end - 1) + 1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bold() -> Dress {
        Dress { look: Look { bold: true, ..Look::default() }, link: None }
    }

    fn run(words: &str, dress: Dress) -> Run {
        Run { words: words.into(), dress, ..Run::default() }
    }

    fn text(lines: Vec<(Frame, Vec<Run>)>) -> Text {
        Text { lines: lines.into_iter().map(|(frame, runs)| Line { frame, runs, ..Line::default() }).collect() }
    }

    #[test]
    fn a_text_reads_back_as_it_was_written() {
        let link = Dress {
            link: Some("https://a.pl/ż?x=1%20&y".into()),
            look: Look { italic: true, underline: true, strike: true, highlight: true, code: true, color: Some(Color::Gray), size: 2, ..Look::default() },
        };
        let picture = Run { words: OBJECT.into(), picture: Some(Picture { cid: "a@b".into(), name: "Zdjęcie z gór.png".into() }), ..Run::default() };
        let list = |level, number| Frame { list: Some(List { level, number }), ..Frame::default() };
        let mut whole = text(vec![
            (Frame::default(), vec![run("Za", Dress::default()), run("żółć", bold()), run("  ", Dress::default())]),
            (Frame::default(), Vec::new()),
            (Frame { quote: 2, side: Some(Side::Right), ..Frame::default() }, vec![run("  tu", link.clone()), picture.clone()]),
            (list(0, Some(3)), vec![run("raz", Dress::default())]),
            (list(1, None), Vec::new()),
            (list(0, Some(4)), vec![picture, run("dwa", Dress { look: Look { size: -1, ..Look::default() }, link: None })]),
            (Frame { quote: 1, code: true, ..Frame::default() }, vec![run("  let x;", Dress::default())]),
        ]);
        let written = whole.write();
        assert_eq!(Text::read(&written), whole);
        assert_eq!(strip(&written), "Zażółć  \n\n        tu\u{FFFC}\n      raz\n            \n      \u{FFFC}dwa\n        let x;");
        // Nobody sees more than the words.
        assert!(written.chars().filter(|c| is_mark(*c)).all(|c| u32::from(c) >= 0xE0120));
        assert_eq!(Text::read(&written).write(), written);
    }

    #[test]
    fn the_room_before_a_line_is_none_of_its_words() {
        let (center, right) = (Frame { side: Some(Side::Center), ..Frame::default() }, Frame { quote: 1, side: Some(Side::Right), ..Frame::default() });
        let mut whole = text(vec![(center, vec![run("  a", bold())]), (Frame::default(), vec![run("b", Dress::default())]), (right, vec![run("c", Dress::default())])]);
        let written = whole.write();
        let padded = whole.write_padded(|line| (line.len(), 2));
        assert_eq!(strip(&padded), "   \u{200A}\u{200A}  a\nb\n    \u{200A}\u{200A}c");
        let mut read = Text::read(&padded);
        assert_eq!(read, whole);
        assert_eq!(read.place(1), At { line: 0, word: 0 });
        assert_eq!(read.write(), written);
    }

    #[test]
    fn words_without_looks_are_their_own_text() {
        for typed in ["", "\n", "a", "  a  b\n\n\tc\n", "*a* > - 1. [x](y) \u{E0100}", "葛\u{E0100}飾"] {
            assert_eq!(Text::read(typed).write(), typed, "{typed:?}");
        }
    }

    #[test]
    fn broken_marks_say_nothing() {
        let mut whole = text(vec![(Frame { quote: 1, ..Frame::default() }, vec![run("a", bold()), run("b", Dress::default())])]);
        let written = whole.write();
        let marks: Vec<usize> = written.char_indices().filter(|(_, c)| is_mark(*c)).map(|(at, _)| at).collect();
        for at in marks {
            let mut broken = written.clone();
            broken.remove(at);
            assert_eq!(Text::read(&broken).lines[0].words().trim_start(), "ab", "{at}");
        }
        assert_eq!(Text::read("a\u{FFFC}b").lines[0].words(), "ab");
        // A mark from elsewhere takes nobody where a typed one could not.
        let mut bad = String::new();
        mark(LOOK, "b@javascript:alert(1)", &mut bad);
        assert_eq!(Text::read(&(bad + "x")).lines[0].runs[0].dress, bold());
    }

    #[test]
    fn every_place_has_two_ends() {
        let mut whole = text(vec![
            (Frame::default(), vec![run("za", bold()), run("ż", Dress::default())]),
            (Frame { quote: 1, ..Frame::default() }, vec![run("b", bold())]),
            (Frame { quote: 1, ..Frame::default() }, Vec::new()),
        ]);
        let written = whole.write();
        for (number, line) in whole.lines.iter().enumerate() {
            let words = line.words();
            for word in (0..=words.len()).filter(|at| words.is_char_boundary(*at)) {
                let at = At { line: number, word };
                assert_eq!((whole.place(whole.raw(at)), whole.place(whole.ahead(at))), (at, at));
                assert!(written.is_char_boundary(whole.raw(at)) && whole.raw(at) <= whole.ahead(at));
            }
        }
        // Behind the bold letters what is typed is bold, before the next one it is not.
        let border = At { line: 0, word: 2 };
        assert!(written[..whole.raw(border)].ends_with('a') && written[whole.ahead(border)..].starts_with('ż'));
        // Everything before the words of a line is their beginning.
        assert_eq!(whole.place(whole.lines[1].raw.start), At { line: 1, word: 0 });
        assert_eq!(whole.end(), At { line: 2, word: 0 });
        assert_eq!(whole.raw(whole.end()), written.len());
    }

    #[test]
    fn lists_count_by_themselves() {
        let item = |quote, level, number| (Frame { quote, list: Some(List { level, number }), ..Frame::default() }, vec![run("x", Dress::default())]);
        let mut whole = text(vec![item(0, 3, Some(3)), item(0, 1, None), item(0, 5, Some(0)), item(0, 0, Some(9)), item(0, 0, None), item(0, 0, Some(0)), item(1, 0, Some(0)), item(1, 0, Some(7))]);
        let written = whole.write();
        let counted: Vec<(u8, Option<u32>)> = Text::read(&written).lines.iter().filter_map(|line| line.frame.list).map(|list| (list.level, list.number)).collect();
        assert_eq!(counted, [(0, Some(3)), (1, None), (2, Some(1)), (0, Some(4)), (0, None), (0, Some(1)), (0, Some(1)), (0, Some(2))]);
        // Only a number that follows from nothing is written.
        assert_eq!(Text::read(&written).write(), written);
    }

    #[test]
    fn addresses_among_the_words_are_links() {
        let mut whole = text(vec![
            (
                Frame::default(),
                vec![run("Zażółć https://a.", Dress::default()), run("pl/x", bold()), run(", ", Dress::default()), run("słowa", Dress { link: Some("https://b.pl".into()), ..Dress::default() })],
            ),
            (Frame { quote: 1, ..Frame::default() }, vec![run("https://quoted.pl", Dress::default())]),
            (Frame { code: true, ..Frame::default() }, vec![run("https://code.pl", Dress::default())]),
            (Frame { list: Some(List::default()), ..Frame::default() }, vec![run("www.e.pl i jan@d.pl", Dress::default())]),
            (Frame::default(), vec![run("https://f.pl", Dress { link: Some("https://g.pl".into()), ..Dress::default() })]),
        ]);
        let written = whole.write();
        let found: Vec<(String, String)> = links(&written).into_iter().map(|(place, target)| (strip(&written[place]), target)).collect();
        let pairs: Vec<(&str, &str)> = found.iter().map(|(words, target)| (words.as_str(), target.as_str())).collect();
        assert_eq!(pairs, [("https://a.pl/x", "https://a.pl/x"), ("słowa", "https://b.pl"), ("www.e.pl", "http://www.e.pl"), ("https://f.pl", "https://g.pl")]);
        assert_eq!((web("a.pl/x_y"), web(" jan@a.pl"), web("javascript:alert(1)"), web("a b.pl"), web("a")), (Some("https://a.pl/x_y".into()), Some("mailto:jan@a.pl".into()), None, None, None));
    }

    #[test]
    fn shown_words_know_where_they_stand() {
        let mut whole = text(vec![
            (Frame { quote: 1, ..Frame::default() }, vec![run("nie", Dress::default()), run("waż", bold()), run("ny", Dress::default())]),
            (Frame::default(), vec![run("x", Dress::default())]),
        ]);
        let written = whole.write();
        let shown = Shown::of(&written);
        assert_eq!(shown.text, "nieważny\nx");
        let place = shown.there(0.."nieważny".len());
        assert_eq!(strip(&written[place.clone()]), "nieważny");
        assert!(written[place].starts_with('n'));
        assert_eq!(&written[shown.there(3..7)], "waż");
        assert_eq!(&written[shown.there(shown.text.len() - 1..shown.text.len())], "x");
        assert_eq!(Shown::of("").there(0..0), 0..0);
    }
}
