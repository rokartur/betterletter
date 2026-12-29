//! What a text becomes in the message that leaves: HTML with its looks, and plain words for programs that show no HTML.

use super::{Frame, Line, OBJECT, Run, Side, Text};
use crate::html::escape;
use crate::model::Color;

/// A part of a text between two others: what decides where its words stand.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Block {
    Line {
        side: Option<Side>,
        runs: Vec<Run>,
    },
    List(Vec<Item>),
    /// What was quoted, one level less deep.
    Quote(Vec<Block>),
    Code(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    /// 0 in the outermost list.
    pub level: usize,
    /// None for a bullet.
    pub number: Option<u32>,
    pub runs: Vec<Run>,
}

impl Block {
    /// The web addresses it leads to. What was quoted leads nowhere of its own, nor does code.
    pub fn links(&self) -> Vec<String> {
        let of = |runs: &[Run]| runs.iter().filter_map(|run| run.dress.link.clone()).filter(|target| super::is_web(target)).collect::<Vec<_>>();
        match self {
            Block::Line { runs, .. } => of(runs),
            Block::List(items) => items.iter().flat_map(|item| of(&item.runs)).collect(),
            Block::Quote(_) | Block::Code(_) => Vec::new(),
        }
    }
}

/// A text taken apart into its lines, lists, quotes and pieces of code. Addresses among the words are links by now.
pub fn blocks(text: &str) -> Vec<Block> {
    parted(&Text::read(text).lines, 0)
}

fn parted(lines: &[Line], depth: u8) -> Vec<Block> {
    let mut blocks = Vec::new();
    let mut at = 0;
    while at < lines.len() {
        let Frame { quote, list, side, code } = lines[at].frame;
        let count = |of: fn(&Frame, u8) -> bool| lines[at..].iter().take_while(|line| of(&line.frame, depth)).count();
        let length = if quote > depth {
            let length = count(|frame, depth| frame.quote > depth);
            blocks.push(Block::Quote(parted(&lines[at..at + length], depth + 1)));
            length
        } else if code {
            let length = count(|frame, depth| frame.code && frame.quote == depth);
            blocks.push(Block::Code(lines[at..at + length].iter().map(Line::words).collect::<Vec<_>>().join("\n")));
            length
        } else if list.is_some() {
            let length = count(|frame, depth| frame.list.is_some() && frame.quote == depth);
            let item = |line: &Line| line.frame.list.map(|list| Item { level: list.level.into(), number: list.number, runs: line.linked() });
            blocks.push(Block::List(lines[at..at + length].iter().filter_map(item).collect()));
            length
        } else {
            blocks.push(Block::Line { side, runs: lines[at].linked() });
            1
        };
        at += length;
    }
    blocks
}

/// The looks other clients give a quote; they fold away what carries Gmail's class names.
pub const QUOTE: &str = "margin:0 0 0 .8ex;border-left:1px solid #ccc;padding-left:1ex";
const LIST: &str = "margin:0;padding-left:2em";

/// The colours of words on white paper.
pub(super) fn paint(color: Color) -> &'static str {
    match color {
        Color::Red => "#d1242f",
        Color::Orange => "#bc4c00",
        Color::Yellow => "#9a6700",
        Color::Green => "#1a7f37",
        Color::Blue => "#0969da",
        Color::Purple => "#8250df",
        Color::Gray => "#6e7781",
    }
}

/// A text as HTML. Every line stays a line.
pub fn rich(text: &str) -> String {
    rich_with(text, |_| String::new())
}

/// The same, with HTML of the caller's `under` each part of it.
pub fn rich_with(text: &str, mut under: impl FnMut(&Block) -> String) -> String {
    let mut html = String::with_capacity(text.len() * 5 / 4);
    for block in blocks(text) {
        write(&block, &mut html);
        html += &under(&block);
    }
    html
}

fn write(block: &Block, html: &mut String) {
    match block {
        Block::Line { runs, .. } if runs.iter().all(|run| run.words.trim().is_empty()) => html.push_str("<div><br></div>"),
        Block::Line { side, runs } => {
            let side = match side {
                Some(Side::Center) => " style=\"text-align:center\"",
                Some(Side::Right) => " style=\"text-align:right\"",
                None => "",
            };
            *html += &format!("<div{side}>{}</div>", inline(runs));
        }
        Block::List(items) => list(items, html),
        Block::Quote(blocks) => {
            *html += &format!("<blockquote type=\"cite\" style=\"{QUOTE}\">");
            blocks.iter().for_each(|block| write(block, html));
            html.push_str("</blockquote>");
        }
        Block::Code(code) => {
            // An empty line at either end is not seen there without one more.
            let last = if code.is_empty() || code.ends_with('\n') { "\n" } else { "" };
            let first = if code.is_empty() || code.starts_with('\n') { "\n" } else { "" };
            *html += &format!(
                "<pre style=\"margin:.5em 0;padding:.75em;border-radius:6px;background:#f5f5f5;color:#222;font-family:Menlo,Consolas,monospace;font-size:13px;white-space:pre-wrap\">{first}{}{last}</pre>",
                escape(code)
            );
        }
    }
}

fn list(items: &[Item], html: &mut String) {
    // The closing tags of the open lists.
    let mut open: Vec<&str> = Vec::new();
    for item in items {
        let close = if item.number.is_some() { "</ol>" } else { "</ul>" };
        while open.len() > item.level + 1 {
            *html += &format!("</li>{}", open.pop().unwrap_or_default());
        }
        if open.len() > item.level {
            html.push_str("</li>");
        }
        // Bullets after numbers are a list of their own.
        if open.len() > item.level && open.last() != Some(&close) {
            html.push_str(open.pop().unwrap_or_default());
        }
        if open.len() <= item.level {
            *html += &match item.number {
                Some(1) => format!("<ol style=\"{LIST}\">"),
                Some(number) => format!("<ol start=\"{number}\" style=\"{LIST}\">"),
                None => format!("<ul style=\"{LIST}\">"),
            };
            open.push(close);
        }
        *html += &format!("<li>{}", inline(&item.runs));
    }
    while let Some(close) = open.pop() {
        *html += &format!("</li>{close}");
    }
}

/// One of the looks letters can have.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part<'a> {
    Link(&'a str),
    Size(i8),
    Color(Color),
    Highlight,
    Bold,
    Italic,
    Underline,
    Strike,
    Code,
}

impl<'a> Part<'a> {
    /// Those of a run, in the order they stand around it when they all end with it.
    fn of(run: &'a Run) -> Vec<Part<'a>> {
        let look = &run.dress.look;
        let own = [(look.highlight, Part::Highlight), (look.bold, Part::Bold), (look.italic, Part::Italic), (look.underline, Part::Underline), (look.strike, Part::Strike), (look.code, Part::Code)];
        let first = [run.dress.link.as_deref().map(Part::Link), (look.size != 0).then_some(Part::Size(look.size)), look.color.map(Part::Color)];
        first.into_iter().flatten().chain(own.into_iter().filter_map(|(on, part)| on.then_some(part))).collect()
    }
}

enum Step<'a> {
    /// It begins, with the numbers of the first run it is not around any more.
    Open(Part<'a>, usize),
    Run(usize),
    Close(Part<'a>, usize),
}

/// Walks through runs with each look around as many of them as have it: the one that lasts longest is outside.
fn nest<'a>(runs: &'a [Run], range: std::ops::Range<usize>, open: &mut Vec<Part<'a>>, out: &mut impl FnMut(Step<'a>, usize)) {
    let mut at = range.start;
    while at < range.end {
        let lasts = |part: &Part| runs[at..range.end].iter().take_while(|run| Part::of(run).contains(part)).count();
        // The first of those that last equally long.
        let next = Part::of(&runs[at]).into_iter().filter(|part| !open.contains(part)).map(|part| (lasts(&part), part)).rev().max_by_key(|(length, _)| *length);
        match next {
            Some((length, part)) => {
                let end = at + length;
                out(Step::Open(part, end), at);
                open.push(part);
                nest(runs, at..end, open, out);
                open.pop();
                out(Step::Close(part, at), end);
                at = end;
            }
            None => {
                out(Step::Run(at), at);
                at += 1;
            }
        }
    }
}

fn inline(runs: &[Run]) -> String {
    let mut html = String::new();
    // Whether the last letter was a space: HTML shows several as one, and none at the start of a line.
    let mut space = true;
    nest(runs, 0..runs.len(), &mut Vec::new(), &mut |step, _| match step {
        Step::Open(part, _) => {
            html += &match part {
                Part::Link(target) => format!("<a href=\"{}\">", escape(target)),
                Part::Size(size) => format!(
                    "<span style=\"font-size:{}px\">",
                    match size {
                        2.. => 24,
                        1 => 18,
                        _ => 11,
                    }
                ),
                Part::Color(color) => format!("<span style=\"color:{}\">", paint(color)),
                Part::Highlight => "<span style=\"background-color:#fff1a8;color:#1f2328\">".into(),
                Part::Bold => "<b>".into(),
                Part::Italic => "<i>".into(),
                Part::Underline => "<u>".into(),
                Part::Strike => "<s>".into(),
                Part::Code => "<code style=\"font-family:Menlo,Consolas,monospace;font-size:.92em\">".into(),
            };
        }
        Step::Close(part, _) => {
            html += match part {
                Part::Link(_) => "</a>",
                Part::Size(_) | Part::Color(_) | Part::Highlight => "</span>",
                Part::Bold => "</b>",
                Part::Italic => "</i>",
                Part::Underline => "</u>",
                Part::Strike => "</s>",
                Part::Code => "</code>",
            };
        }
        Step::Run(at) => {
            let run = &runs[at];
            if let Some(picture) = &run.picture {
                html += &format!("<img src=\"cid:{}\" style=\"max-width:100%\" alt=\"{}\">", escape(&picture.cid), escape(&picture.name));
                space = false;
                return;
            }
            for word in escape(&run.words).split_inclusive([' ', '\t']) {
                let (letters, end) = word.strip_suffix([' ', '\t']).map_or((word, ""), |letters| (letters, &word[letters.len()..]));
                space &= letters.is_empty();
                html += letters;
                html += match end {
                    "" => continue,
                    "\t" => "&nbsp;&nbsp;&nbsp; ",
                    _ if space => "&nbsp;",
                    _ => " ",
                };
                space = true;
            }
        }
    });
    html
}

/// The words for programs that show no HTML. Stars and `>` say there what they always said; colours and sizes have no
/// meaning in it, a link shows where it goes, and a picture its name.
pub fn bare(text: &str) -> String {
    plainly(text, |line, plain| said(&line.linked(), plain))
}

/// The words for another app: lists and quotes are still that in it, but nobody typed the signs for looks.
pub fn copied(text: &str) -> String {
    plainly(text, |line, plain| line.runs.iter().filter(|run| run.picture.is_none()).for_each(|run| *plain += &run.words))
}

fn plainly(text: &str, said: impl Fn(&Line, &mut String)) -> String {
    let mut plain = String::with_capacity(text.len());
    for (number, line) in Text::read(text).lines.iter().enumerate() {
        if number > 0 {
            plain.push('\n');
        }
        let start = plain.len();
        plain += &">".repeat(line.frame.quote.into());
        if line.frame.quote > 0 {
            plain.push(' ');
        }
        if let Some(list) = line.frame.list {
            plain += &"   ".repeat(list.level.into());
            plain += &list.number.map_or_else(|| "- ".to_string(), |number| format!("{number}. "));
        }
        let words = plain.len();
        said(line, &mut plain);
        // Nothing but what an empty quoted line would end with.
        if plain.len() == words && line.frame.list.is_none() {
            plain.truncate(start + plain[start..].trim_end().len());
        }
    }
    plain
}

/// The words of a line, with the looks plain text has signs for.
fn said(runs: &[Run], plain: &mut String) {
    let runs = tight(runs);
    let letter = |at: Option<usize>, last: bool| {
        let run: &Run = runs.get(at?)?;
        let c = if last { run.words.chars().next_back() } else { run.words.chars().next() };
        c.filter(|_| run.picture.is_none())
    };
    // Around a part of a word a sign would be one of its letters.
    let whole = |from: usize, to: usize| ![letter(from.checked_sub(1), true), letter(Some(to), false)].into_iter().flatten().any(char::is_alphanumeric);
    let sign = |part: Part, from: usize, to: usize| match part {
        Part::Bold if whole(from, to) => "*",
        Part::Italic if whole(from, to) => "_",
        Part::Strike if whole(from, to) => "~",
        Part::Code => "`",
        _ => "",
    };
    nest(&runs, 0..runs.len(), &mut Vec::new(), &mut |step, at| match step {
        Step::Open(part, end) => *plain += sign(part, at, end),
        Step::Close(part, from) => {
            *plain += sign(part, from, at);
            if let Part::Link(target) = part
                && !shows(&runs[from..at].iter().map(|run| run.words.as_str()).collect::<String>(), target)
            {
                *plain += &format!(" <{target}>");
            }
        }
        Step::Run(at) => match &runs[at].picture {
            Some(picture) => *plain += &format!("[{}]", picture.name),
            None => *plain += &runs[at].words,
        },
    });
}

/// The runs with the spaces at their ends on their own, which have only the looks both sides have: `*bold *` is none.
fn tight(runs: &[Run]) -> Vec<Run> {
    let mut parts: Vec<Run> = Vec::with_capacity(runs.len());
    for run in runs {
        let words = run.words.as_str();
        let (start, end) = (words.len() - words.trim_start().len(), words.trim_end().len());
        let own = |words: &str| Run { words: words.into(), dress: run.dress.clone(), picture: None, raw: 0..0 };
        if run.picture.is_some() || words == OBJECT || start == 0 && end == words.len() {
            parts.push(run.clone());
        } else if start >= end {
            parts.push(own(words));
        } else {
            parts.extend([&words[..start], &words[start..end], &words[end..]].into_iter().filter(|words| !words.is_empty()).map(own));
        }
    }
    let is_space = |run: &Run| run.picture.is_none() && run.words.trim().is_empty();
    for at in 0..parts.len() {
        if !is_space(&parts[at]) {
            continue;
        }
        let before = parts[..at].iter().rev().find(|run| !is_space(run)).map(|run| run.dress.clone()).unwrap_or_default();
        let behind = parts[at..].iter().find(|run| !is_space(run)).map(|run| run.dress.clone()).unwrap_or_default();
        parts[at].dress = before.and(&behind);
    }
    parts
}

/// Whether words end with the address they link to, so that naming it once more would be too much.
fn shows(words: &str, target: &str) -> bool {
    let short = |address: &str| address.trim_start_matches("https://").trim_start_matches("http://").trim_start_matches("mailto:").trim_start_matches("tel:").trim_end_matches('/').to_lowercase();
    words.trim_end_matches('/').to_lowercase().ends_with(&short(target))
}

#[cfg(test)]
mod tests {
    use super::super::{Dress, List, Look, Picture, Turn, turn, typed};
    use super::*;

    /// `words` with each piece in brackets dressed as the letters before its bar say.
    fn dressed(words: &str) -> String {
        let mut line = Line::default();
        for (number, part) in words.split(['[', ']']).enumerate() {
            let (signs, words) = if number % 2 == 1 { part.split_once('|').unwrap_or(("", part)) } else { ("", part) };
            line.runs.push(Run { words: words.into(), dress: Dress::read(signs), ..Run::default() });
        }
        Text { lines: vec![line] }.write()
    }

    #[test]
    fn a_message_keeps_its_lines_and_gets_its_looks() {
        assert_eq!(rich(&typed("Cześć,\n\nto **ważne** i _pilne_.")), "<div>Cześć,</div><div><br></div><div>to <b>ważne</b> i <i>pilne</i>.</div>");
        assert_eq!(rich("a <b> & c"), "<div>a &lt;b&gt; &amp; c</div>");
        assert_eq!(rich("https://a.pl/x_y_z *"), "<div><a href=\"https://a.pl/x_y_z\">https://a.pl/x_y_z</a> *</div>");
        assert_eq!(rich("  wcięte  dwa\tx"), "<div>&nbsp;&nbsp;wcięte &nbsp;dwa&nbsp;&nbsp;&nbsp; x</div>");
        assert_eq!(rich(&dressed("To jest [0|][0b|bardzo][0| ważne].")), "<div>To jest <span style=\"color:#d1242f\"><b>bardzo</b> ważne</span>.</div>");
        assert_eq!(rich(&dressed("[+|Tytuł ][+4|x]")), "<div><span style=\"font-size:18px\">Tytuł <span style=\"color:#0969da\">x</span></span></div>");
        assert_eq!(
            rich(&dressed("[u|raz] [h|dwa] [s|trzy][-|4]")),
            "<div><u>raz</u> <span style=\"background-color:#fff1a8;color:#1f2328\">dwa</span> <s>trzy</s><span style=\"font-size:11px\">4</span></div>"
        );
        assert_eq!(rich(&dressed("[bi|dwa][b| trzy] [bi|cztery][i| pięć]")), "<div><b><i>dwa</i> trzy</b> <i><b>cztery</b> pięć</i></div>");
        assert_eq!(rich(&dressed("[@https://a.pl/?a=1&b|to ][b@https://a.pl/?a=1&b|tu]")), "<div><a href=\"https://a.pl/?a=1&amp;b\">to <b>tu</b></a></div>");
        assert_eq!(rich(&turn(&dressed("[b|Zaproszenie]"), 0..0, Turn::Side(Some(Side::Center))).0), "<div style=\"text-align:center\"><b>Zaproszenie</b></div>");
    }

    #[test]
    fn lists_quotes_and_code_are_parts_of_their_own() {
        let ul = "<ul style=\"margin:0;padding-left:2em\">";
        let ol = "<ol style=\"margin:0;padding-left:2em\">";
        let item = |words: &str, level: u8, number: Option<u32>| Line {
            frame: Frame { list: Some(List { level, number }), ..Frame::default() },
            runs: vec![Run { words: words.into(), ..Run::default() }],
            ..Line::default()
        };
        let mut text = Text { lines: vec![item("a", 0, None), item("b", 1, None), item("c", 0, None), item("d", 0, Some(0)), item("e", 0, Some(0))] };
        assert_eq!(rich(&text.write()), format!("{ul}<li>a{ul}<li>b</li></ul></li><li>c</li></ul>{ol}<li>d</li><li>e</li></ol>"));
        let mut text = Text { lines: vec![item("a", 0, Some(3)), item("b", 1, Some(0)), item("c", 0, Some(0))] };
        assert_eq!(rich(&text.write()), format!("<ol start=\"3\" style=\"margin:0;padding-left:2em\"><li>a{ol}<li>b</li></ol></li><li>c</li></ol>"));

        let line = |words: &str, quote: u8, code: bool| Line { frame: Frame { quote, code, ..Frame::default() }, runs: vec![Run { words: words.into(), ..Run::default() }], ..Line::default() };
        let mut text = Text { lines: vec![line("raz", 1, false), line("dwa", 2, false), line("  a <b>", 0, true), line("", 0, true), line("c", 0, true)] };
        let page = rich(&text.write());
        assert_eq!(page.matches("<blockquote").count(), 2);
        assert!(page.contains("<div>raz</div><blockquote") && page.contains(">  a &lt;b&gt;\n\nc</pre>"), "{page}");
        assert_eq!(bare(&text.write()), "> raz\n>> dwa\n  a <b>\n\nc");
        assert_eq!(blocks(&text.write()).len(), 2);
    }

    #[test]
    fn a_picture_stands_among_the_words() {
        let picture = Run { words: OBJECT.into(), picture: Some(Picture { cid: "a1@betterletter".into(), name: "jezioro \"1\"".into() }), ..Run::default() };
        let mut text = Text { lines: vec![Line { runs: vec![Run { words: "widok: ".into(), ..Run::default() }, picture], ..Line::default() }] };
        assert_eq!(rich(&text.write()), "<div>widok: <img src=\"cid:a1@betterletter\" style=\"max-width:100%\" alt=\"jezioro &quot;1&quot;\"></div>");
        assert_eq!(bare(&text.write()), "widok: [jezioro \"1\"]");
    }

    #[test]
    fn plain_words_say_what_they_can() {
        assert_eq!(bare(&dressed("To [b0|ważne] i [u|to][+|!]")), "To *ważne* i to!");
        assert_eq!(bare(&dressed("[@https://a.pl/x|strona] i https://b.pl, [@https://c.pl/|c.pl]")), "strona <https://a.pl/x> i https://b.pl, c.pl");
        // Half a word has no signs, and spaces stay outside of them.
        assert_eq!(bare(&dressed("nie[b|waż]ny [b|raz ][bi|dwa][b| trzy ]x [s|c][c|d e]")), "nieważny *raz _dwa_ trzy* x c`d e`");
        assert_eq!(bare(&typed("- a\n  - b\n1) c\n> d\n>")), "- a\n   - b\n1. c\n> d\n>");
        assert_eq!(bare("*a*  b\n"), "*a*  b\n");
        assert_eq!(bare(""), "");
        // Another app gets the words without signs nobody typed.
        assert_eq!(copied(&typed("- **a** i [b](https://b.pl)\n1) c\n\n> `d`\n>")), "- a i b\n1. c\n\n> d\n>");
    }

    #[test]
    fn links_are_known_part_by_part() {
        let text = typed("Zobacz https://a.pl i jan@b.pl\n- www.c.pl\n");
        assert_eq!(blocks(&text).iter().flat_map(Block::links).collect::<Vec<_>>(), ["https://a.pl", "http://www.c.pl"]);
        let looks = |look: Look| Dress { look, link: None };
        assert_eq!(looks(Look { bold: true, italic: true, ..Look::default() }).and(&looks(Look { italic: true, ..Look::default() })), looks(Look { italic: true, ..Look::default() }));
    }
}
