//! Texts for the tests: written down so that a person can read them, and by chance.

use std::ops::Range;

use super::*;

/// A text from notes: `{>*}` at the start of a line says what it is, `[b|words]` how words look, `[!cid name|]` is a
/// picture, and each `¦` a place.
pub fn made(notes: &str) -> (Text, String, Vec<At>) {
    let (mut text, mut places) = (Text { lines: Vec::new() }, Vec::new());
    for line in notes.split('\n') {
        let (frame, words) = line.strip_prefix('{').and_then(|line| line.split_once('}')).unwrap_or(("", line));
        let mut own = Line { frame: Frame::read(frame), ..Line::default() };
        for (number, part) in words.split(['[', ']']).enumerate() {
            let (signs, words) = if number % 2 == 1 { part.split_once('|').unwrap() } else { ("", part) };
            if let Some((cid, name)) = signs.strip_prefix('!').and_then(|said| said.split_once(' ')) {
                own.runs.push(Run { words: OBJECT.into(), picture: Some(Picture { cid: cid.into(), name: name.into() }), ..Run::default() });
            }
            for (number, words) in words.split('¦').enumerate() {
                if number > 0 {
                    places.push(At { line: text.lines.len(), word: own.len() });
                }
                own.runs.push(Run { words: words.into(), dress: Dress::read(signs), ..Run::default() });
            }
        }
        text.lines.push(own);
    }
    let raw = text.write();
    (text, raw, places)
}

/// The text, and what is chosen in it.
pub fn chosen(notes: &str) -> (String, Range<usize>) {
    let (text, raw, places) = made(notes);
    let range = match places[..] {
        [at] => text.range(at, at),
        [from, to] => text.range(from, to),
        _ => panic!("no place in {notes}"),
    };
    (raw, range)
}

/// Notes of a text. A place is told behind the letter before it.
pub fn told(raw: &str, range: Range<usize>) -> String {
    let text = Text::read(raw);
    assert_eq!(text.clone().write(), raw, "it is not written as it should be");
    assert!(raw.is_char_boundary(range.start) && raw.is_char_boundary(range.end), "{range:?} in {raw:?}");
    let mut places = vec![text.place(range.end)];
    if !range.is_empty() {
        places.push(text.place(range.start));
    }
    let mut notes = Vec::new();
    for (number, line) in text.lines.iter().enumerate() {
        let own: Vec<usize> = places.iter().filter(|at| at.line == number).map(|at| at.word).collect();
        let frame = line.frame.said(true);
        let mut note = if frame.is_empty() { String::new() } else { format!("{{{frame}}}") };
        note += &"¦".repeat(own.iter().filter(|at| **at == 0).count());
        let mut start = 0;
        for run in &line.runs {
            let end = start + run.words.len();
            let mut words = run.words.clone();
            for at in own.iter().filter(|at| start < **at && **at <= end) {
                words.insert(at - start, '¦');
            }
            note += &match &run.picture {
                Some(picture) => format!("[!{} {}|]{}", picture.cid, picture.name, words.trim_start_matches(OBJECT)),
                None if run.dress == Dress::default() => words,
                None => format!("[{}|{words}]", run.dress.said()),
            };
            start = end;
        }
        notes.push(note);
    }
    notes.join("\n")
}

/// Numbers that are the same in every run.
pub fn dice() -> impl FnMut(usize) -> usize {
    let mut state = 0x2545_f491_4f6c_dd1du64;
    move |most| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state >> 16) as usize % most
    }
}

const DRESSES: [&str; 9] = ["", "", "", "b", "bi", "0", "u4+", "i@https://a.pl", "@https://a.pl"];
const FRAMES: [&str; 11] = ["", "", "", "", "*", "*/1", "#", "#7/2", ">", ">>*", "="];

/// A text of which every letter is another one, from `first` on.
pub fn random(roll: &mut impl FnMut(usize) -> usize, first: u32) -> Text {
    let mut letter = first;
    let mut text = Text { lines: Vec::new() };
    for _ in 0..=roll(5) {
        let mut own = Line { frame: Frame::read(FRAMES[roll(FRAMES.len())]), ..Line::default() };
        for _ in 0..roll(4) {
            let words: String = (0..=roll(3)).map(|_| if roll(5) == 0 { ' ' } else { next(&mut letter) }).collect();
            own.runs.push(Run { words, dress: Dress::read(DRESSES[roll(DRESSES.len())]), ..Run::default() });
            if roll(8) == 0 && !own.frame.code {
                own.runs.push(Run { words: OBJECT.into(), picture: Some(Picture { cid: "a@b".into(), name: "x y".into() }), ..Run::default() });
            }
        }
        text.lines.push(own);
    }
    text
}

pub fn next(letter: &mut u32) -> char {
    *letter += 1;
    char::from_u32(*letter).unwrap()
}

/// Its letters without the spaces, each with its look.
pub fn letters(text: &str) -> Vec<(char, Dress)> {
    let is_letter = |c: &char| *c != ' ' && !OBJECT.starts_with(*c);
    Text::read(text).lines.iter().flat_map(|line| &line.runs).flat_map(|run| run.words.chars().filter(is_letter).map(|c| (c, run.dress.clone())).collect::<Vec<_>>()).collect()
}

pub fn boundary(text: &str, roll: &mut impl FnMut(usize) -> usize) -> usize {
    text.floor_char_boundary(roll(text.len() + 1))
}
