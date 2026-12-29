//! Finding words in the text of a message made ready to read (`readable`), the way they are seen: a word that is half
//! bold is one word, `ż` is found by `z`, and `"` finds `”`. And finding them in a text being written.

use std::ops::Range;

use crate::html::is_padding;
use crate::store::fold;

/// One place where the words stand: the parts of the HTML they cover, which are several when tags stand between them.
pub type Place = Vec<Range<usize>>;

/// Elements that go on in the same line of text. Words do not reach over the edge of any other.
const INLINE: [&str; 13] = ["a", "b", "strong", "i", "em", "s", "u", "code", "sub", "sup", "mark", "span", "q"];
const VOID: [&str; 4] = ["br", "hr", "img", "wbr"];

/// A letter as it is compared, and where it stands.
struct Letter {
    folded: char,
    at: Range<usize>,
    /// Which text between two tags it is in.
    part: usize,
}

/// Every place in readable HTML where `words` stand, in order, none over another.
pub fn places(html: &str, words: &str) -> Vec<Place> {
    let Some(wanted) = wanted(words) else { return Vec::new() };
    let mut places = Vec::new();
    let mut line: Vec<Letter> = Vec::new();
    let mut part = 0;
    let mut at = 0;
    while at < html.len() {
        if html[at..].starts_with('<') {
            let end = tag_end(html, at);
            let name = tag_name(&html[at..end]);
            part += 1;
            if name == "br" {
                push(&mut line, ' ', end..end, part);
            } else if !INLINE.contains(&name) {
                search(&line, &wanted, &mut places);
                line.clear();
            }
            at = end;
            continue;
        }
        let (c, length) = letter(&html[at..]);
        same(c, |c| push(&mut line, c, at..at + length, part));
        at += length;
    }
    search(&line, &wanted, &mut places);
    places
}

/// The HTML with `color` (as CSS has it) behind every place; the closure gives the colour for the number of a place.
pub fn marked(html: &str, places: &[Place], color: impl Fn(usize) -> String) -> String {
    let mut marked = String::with_capacity(html.len() + places.len() * 64);
    let mut at = 0;
    for (number, place) in places.iter().enumerate() {
        let open = format!("<mark style=\"background-color:{}\">", color(number));
        for range in place {
            marked += &html[at..range.start];
            marked += &open;
            marked += &html[range.clone()];
            marked += "</mark>";
            at = range.end;
        }
    }
    marked + &html[at..]
}

/// The HTML as far as the word that `at` is in, everything open there closed: as high as the text above that word is.
pub fn up_to(html: &str, at: usize) -> String {
    let end = at + html[at..].find(|c: char| c == '<' || c.is_whitespace()).unwrap_or(html.len() - at);
    let mut open: Vec<&str> = Vec::new();
    let mut from = 0;
    while let Some(start) = html[from..end].find('<').map(|start| from + start) {
        from = tag_end(html, start);
        let name = tag_name(&html[start..from]);
        if html[start..].starts_with("</") {
            open.pop();
        } else if !VOID.contains(&name) {
            open.push(name);
        }
    }
    let mut part = html[..end].to_string();
    for name in open.iter().rev() {
        part += &format!("</{name}>");
    }
    part
}

/// Every place in a line of plain text, like a subject, found the way it is in HTML.
pub fn in_line(text: &str, words: &str) -> Vec<Range<usize>> {
    let Some(wanted) = wanted(words) else { return Vec::new() };
    let mut line = Vec::new();
    for (at, c) in text.char_indices() {
        same(c, |folded| push(&mut line, folded, at..at + c.len_utf8(), 0));
    }
    let mut places = Vec::new();
    search(&line, &wanted, &mut places);
    places.into_iter().flatten().collect()
}

/// The words as they are compared; None when there are none.
fn wanted(words: &str) -> Option<Vec<char>> {
    let mut wanted: Vec<char> = Vec::new();
    for c in words.chars() {
        same(c, |c| {
            if c != ' ' || wanted.last() != Some(&' ') {
                wanted.push(c);
            }
        });
    }
    wanted.iter().any(|c| *c != ' ').then_some(wanted)
}

/// Every place in a text being written where `words` stand, in order, none over another. Only the case of the letters
/// makes no difference here: what is found may be replaced, and `sąd` is another word than `sad`.
pub fn written(text: &str, words: &str) -> Vec<Range<usize>> {
    let wanted: Vec<char> = words.chars().flat_map(char::to_lowercase).collect();
    if words.trim().is_empty() {
        return Vec::new();
    }
    let letters: Vec<(char, Range<usize>)> = text.char_indices().flat_map(|(at, c)| c.to_lowercase().map(move |lower| (lower, at..at + c.len_utf8()))).collect();
    let mut places: Vec<Range<usize>> = Vec::new();
    let mut at = 0;
    while at + wanted.len() <= letters.len() {
        let found = &letters[at..at + wanted.len()];
        let place = found[0].1.start..found[found.len() - 1].1.end;
        // One letter may be two in lower case, and belongs to one place only.
        if found.iter().zip(&wanted).all(|((letter, _), wanted)| letter == wanted) && places.last().is_none_or(|last| last.end <= place.start) {
            places.push(place);
            at += wanted.len();
        } else {
            at += 1;
        }
    }
    places
}

fn push(line: &mut Vec<Letter>, folded: char, at: Range<usize>, part: usize) {
    // Several spaces are seen as one.
    if folded == ' '
        && let Some(last) = line.last_mut()
        && last.folded == ' '
    {
        if last.part == part {
            last.at.end = at.end;
        }
        return;
    }
    line.push(Letter { folded, at, part });
}

fn search(line: &[Letter], wanted: &[char], places: &mut Vec<Place>) {
    let mut at = 0;
    while at + wanted.len() <= line.len() {
        let found = &line[at..at + wanted.len()];
        if !found.iter().zip(wanted).all(|(letter, wanted)| letter.folded == *wanted) {
            at += 1;
            continue;
        }
        let mut place: Place = Vec::new();
        let mut last = usize::MAX;
        for letter in found.iter().filter(|letter| !letter.at.is_empty()) {
            match place.last_mut() {
                Some(range) if last == letter.part => range.end = range.end.max(letter.at.end),
                _ => place.push(letter.at.clone()),
            }
            last = letter.part;
        }
        if !place.is_empty() {
            places.push(place);
        }
        at += wanted.len();
    }
}

/// What a letter is compared as: without case and accents, and the marks a typesetter puts as those on the keyboard.
fn same(c: char, mut each: impl FnMut(char)) {
    match c {
        c if c.is_whitespace() => each(' '),
        c if c.is_ascii() => each(c.to_ascii_lowercase()),
        '‘' | '’' | '‚' | '′' => each('\''),
        '“' | '”' | '„' | '″' | '«' | '»' => each('"'),
        '‐' | '‑' | '–' | '—' | '−' => each('-'),
        '…' => (0..3).for_each(|_| each('.')),
        c if is_padding(c) => {}
        c => fold(c.encode_utf8(&mut [0; 4])).chars().for_each(each),
    }
}

/// The first letter of a text and how long it is written there: `&amp;` is one letter.
fn letter(text: &str) -> (char, usize) {
    let first = text.chars().next().unwrap_or(' ');
    if first != '&' {
        return (first, first.len_utf8());
    }
    let Some(end) = text.bytes().take(12).position(|byte| byte == b';') else { return ('&', 1) };
    let name = &text[1..end];
    let number = name.strip_prefix('#').and_then(|number| match number.strip_prefix(['x', 'X']) {
        Some(hex) => u32::from_str_radix(hex, 16).ok(),
        None => number.parse().ok(),
    });
    let c = match name {
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "quot" => Some('"'),
        "apos" => Some('\''),
        "nbsp" => Some(' '),
        _ => number.and_then(char::from_u32),
    };
    c.map_or(('&', 1), |c| (c, end + 1))
}

/// Where the tag that starts at `at` is over.
fn tag_end(html: &str, at: usize) -> usize {
    let mut quoted = false;
    let end = html[at..].bytes().position(|byte| {
        quoted ^= byte == b'"';
        byte == b'>' && !quoted
    });
    end.map_or(html.len(), |end| at + end + 1)
}

fn tag_name(tag: &str) -> &str {
    let tag = tag.trim_start_matches('<').trim_start_matches('/');
    &tag[..tag.find(|c: char| !c.is_ascii_alphanumeric()).unwrap_or(tag.len())]
}

#[cfg(test)]
#[allow(clippy::single_range_in_vec_init, reason = "one place found is what these mean")]
mod tests {
    use super::*;

    fn texts(html: &str, words: &str) -> Vec<Vec<String>> {
        places(html, words).into_iter().map(|place| place.into_iter().map(|range| html[range].to_string()).collect()).collect()
    }

    #[test]
    fn finds_words_as_they_are_seen() {
        assert_eq!(texts("<p>Zażółć gęślą JAŹŃ</p>", "jazn"), [["JAŹŃ"]]);
        assert_eq!(texts("<p>Zażółć gęślą JAŹŃ</p>", "ZAZOLC GES"), [["Zażółć gęś"]]);
        assert_eq!(texts("<p>one two one</p><p>One</p>", "one").len(), 3);
        assert_eq!(texts("<p>„Tak” – powiedział…</p>", "\"tak\" - powiedzial..."), [["„Tak” – powiedział…"]]);
        assert_eq!(texts("<p>die Straße</p>", "strasse"), [["Straße"]]);
        assert!(places("<p>one</p>", "  ").is_empty() && places("<p>one</p>", "").is_empty() && places("", "one").is_empty());
    }

    #[test]
    fn a_word_goes_on_over_tags_but_not_over_blocks() {
        assert_eq!(texts("<p>first <b>bo</b>ld word</p>", "bold"), [vec!["bo", "ld"]]);
        assert_eq!(texts("<p><a href=\"https://x.pl/?a=bold&amp;b=1\">a link</a></p>", "link"), [["link"]]);
        assert!(places("<p><a href=\"https://x.pl/bold\">a link</a></p>", "bold").is_empty());
        assert!(places("<p>one</p><p>two</p>", "one two").is_empty());
        assert_eq!(texts("<p>one<br>two</p>", "one two"), [vec!["one", "two"]]);
        assert_eq!(texts("<ul><li>one</li><li>two</li></ul>", "two"), [["two"]]);
    }

    #[test]
    fn letters_written_as_entities_are_letters() {
        assert_eq!(texts("<p>Marks &amp; Spencer</p>", "marks & s"), [["Marks &amp; S"]]);
        assert_eq!(texts("<p>a &lt;b&gt;&nbsp; c &#39;d&#x27; R&D</p>", "a <b> c 'd' r&d"), [["a &lt;b&gt;&nbsp; c &#39;d&#x27; R&D"]]);
        assert_eq!(texts("<pre>fn main()\n    run()</pre>", "main() run"), [["main()\n    run"]]);
        assert_eq!(texts("<p>so\u{ad}ft</p>", "soft"), [["so\u{ad}ft"]]);
    }

    #[test]
    fn places_do_not_lie_over_each_other() {
        assert_eq!(places("<p>aaaa</p>", "aa"), [vec![3..5], vec![5..7]]);
    }

    #[test]
    fn a_subject_is_searched_like_a_text() {
        assert_eq!(in_line("Zażółć  gęślą jaźń", "zazolc gesla"), [0.."Zażółć  gęślą".len()]);
        assert_eq!(in_line("a <b> a &amp; a", "a").len(), 4);
        assert!(in_line("a", " ").is_empty());
    }

    #[test]
    fn in_a_text_being_written_accents_count() {
        let text = "Sąd i sad. W SĄDZIE sadu nie ma.";
        let found = |words: &str| written(text, words).into_iter().map(|place| &text[place]).collect::<Vec<_>>();
        assert_eq!(found("sąd"), ["Sąd", "SĄD"]);
        assert_eq!(found("SAD"), ["sad", "sad"]);
        assert_eq!(found("d i s"), ["d i s"]);
        assert!(found("  ").is_empty() && found("").is_empty() && found(&"x".repeat(80)).is_empty());
        assert_eq!(written("aaaa a", "aa"), [0..2, 2..4]);
        assert_eq!(written("İİ", "i\u{307}"), [0..2, 2..4]);
        assert_eq!(written("İi", "\u{307}"), [0..2]);
    }

    #[test]
    fn marks_stand_inside_the_tags() {
        let html = "<p>first <b>bo</b>ld, bold</p>";
        let found = places(html, "bold");
        let color = |at: usize| if at == 1 { "#ff0".to_string() } else { "#aaa".to_string() };
        assert_eq!(
            marked(html, &found, color),
            "<p>first <b><mark style=\"background-color:#aaa\">bo</mark></b><mark style=\"background-color:#aaa\">ld</mark>, <mark style=\"background-color:#ff0\">bold</mark></p>"
        );
        assert_eq!(marked(html, &[], color), html);
    }

    #[test]
    fn the_text_as_far_as_a_word_is_whole_html() {
        let html = "<p>one <b>two three</b></p><ul><li>four</li><li>five<br>six</li></ul>";
        let to = |word: &str| up_to(html, html.find(word).unwrap());
        assert_eq!(to("two"), "<p>one <b>two</b></p>");
        assert_eq!(to("hree"), "<p>one <b>two three</b></p>");
        assert_eq!(to("six"), html);
        assert_eq!(to("four"), "<p>one <b>two three</b></p><ul><li>four</li></ul>");
        assert_eq!(up_to("one", 3), "one");
    }
}
