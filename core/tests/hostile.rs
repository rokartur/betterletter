//! Mail comes from anyone, so whatever is in it must not bring the app down: samples are broken at random, always in the
//! same way, and go through everything that reads them. `BETTERLETTER_ROUNDS` runs more of it than the usual test.

use betterletter_core::{address, find, html, marks, mime, readable};

struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % sides.max(1) as u64) as usize
    }
}

const PIECES: &[&str] = &[
    "<",
    ">",
    "\"",
    "'",
    "&",
    ";",
    "=",
    "/",
    "</",
    "Ś",
    "🙂",
    "\u{301}",
    "\u{a0}",
    "\0",
    "\r\n",
    "\n\n",
    " ",
    "<!--",
    "-->",
    "<style>",
    "</style>",
    "<style",
    "<script>",
    "</script>",
    "<table>",
    "<tr>",
    "<td>",
    "</td>",
    "</table>",
    "<img src=\"https://a.example/ż.png\" width=0>",
    "<a href=\"javascript:x\">",
    "</a>",
    "<blockquote type=\"cite\">",
    "</blockquote>",
    "<div class=\"gmail_quote\">",
    "<div style=\"border-top:1px\">From:",
    "<ul>",
    "<li>",
    "<ol start=\"99999999999\">",
    "<pre>",
    "</pre>",
    "<h1>",
    "</h7>",
    "&nbsp;",
    "&#x1F642;",
    "&#99999999;",
    "&amp",
    "<![if !mso]>",
    "<![endif]-->",
    "<br>",
    "<hr>",
    "style=\"display:none\"",
    "font-size:0",
    "url(",
    "> ",
    ">> Ś",
    "On Mon, x wrote:",
    "https://ś.example/ą?b=",
    "mailto:",
    "=?utf-8?B?",
    "=?utf-8?Q?=C5=9A?=",
    "?=",
    "--x",
    "--x--",
    "Content-Type: text/html; charset=iso-8859-2\r\n\r\n",
    "Content-Transfer-Encoding: base64\r\n",
    "boundary=\"x\"",
    "=C5",
    "=\r\n",
];

fn broken(sample: &str, dice: &mut Dice) -> String {
    let mut text = sample.to_string();
    for _ in 0..1 + dice.roll(12) {
        let places: Vec<usize> = text.char_indices().map(|(at, _)| at).chain([text.len()]).collect();
        let at = places[dice.roll(places.len())];
        match dice.roll(4) {
            0 => {
                let end = places[dice.roll(places.len())].clamp(at, (at + 40).min(text.len()));
                let end = (at..=end).rev().find(|end| text.is_char_boundary(*end)).unwrap_or(at);
                text.replace_range(at..end, "");
            }
            1 => text.truncate(if dice.roll(8) == 0 { at } else { text.len() }),
            _ => text.insert_str(at, PIECES[dice.roll(PIECES.len())]),
        }
    }
    text
}

fn rounds(usual: usize) -> usize {
    std::env::var("BETTERLETTER_ROUNDS").ok().and_then(|rounds| rounds.parse().ok()).unwrap_or(usual)
}

const PAGES: &[&str] = &[
    "<html><head><style>.x{display:none}</style></head><body><div class=\"x\">ukryte</div><table><tr><td><h1>Środa</h1><p>Świt &amp; <b>zmierzch</b></p><img src=\"https://a.example/a.png\" alt=\"Dolina\"></td></tr></table><table><tr><td>Kod</td><td>12</td></tr><tr><td>Do</td><td>30</td></tr></table></body></html>",
    "Świetnie<div class=\"gmail_quote\"><div class=\"gmail_attr\">W dniu… pisze:</div><blockquote>Cześć</blockquote></div>",
    "<p>a<ul><li>ą<li>b</ul><ol start=\"3\"><li><p>c</p></ol><pre>x  y\nz</pre><blockquote type=\"cite\">ż<br>ź</blockquote><a href=\"https://a.example/?a=1&b=2\">łącze</a>",
    "Zwykły tekst > z ogonkami\nOn Mon, Anna wrote:\n> Ś\n>> ą\n\nhttps://a.example/ścieżka oraz anna@example.com.",
];

/// A page without its style sheets: a style that nothing closes takes the rest of the page as its text, scripts included.
fn markup(html: &str) -> String {
    let mut rest = html.to_lowercase();
    let mut markup = String::new();
    while let Some(start) = rest.find("<style") {
        markup.push_str(&rest[..start]);
        rest = rest[start..].split_once("</style>").map(|(_, after)| after.to_string()).unwrap_or_default();
    }
    markup + &rest
}

#[test]
fn no_page_brings_the_reader_down() {
    let mut dice = Dice(0x9e37_79b9_7f4a_7c15);
    for round in 0..rounds(4000) {
        let page = broken(PAGES[round % PAGES.len()], &mut dice);
        let clean = html::clean(&page);
        assert!(!markup(&clean.html).contains("<script"), "a script got through: {page:?}");
        for pictures in [false, true] {
            let read = readable::readable(&clean.html, pictures);
            assert!(!read.html.contains("<a href=\"javascript:"), "{page:?}");
            for words in ["ś", " a", "x&"] {
                let places = find::places(&read.html, words);
                let marked = find::marked(&read.html, &places, |_| "#ff0".into());
                assert_eq!(marked.matches("<mark").count(), marked.matches("</mark>").count());
                for place in &places {
                    find::up_to(&read.html, place[0].start);
                }
            }
        }
        let text = html::to_text(&page);
        html::snippet(&text);
        let (own, quote) = html::split_quote(&text);
        html::from_text(own);
        html::from_text(quote);
        html::linked(&page);
        find::in_line(&text, "ś");
        assert!(find::written(&text, "a").iter().all(|place| text[place.clone()].eq_ignore_ascii_case("a")));
        marks::rich(&page);
        marks::from_draft(&page);
        // What a text takes from a page is what the text has to say.
        let text = marks::from_html(&page);
        assert_eq!(marks::from_html(&marks::rich(&text)), marks::from_html(&marks::rich(&marks::from_html(&marks::rich(&text)))));
        marks::bare(&marks::from_plain(&page));
        address::parse_list(&page);
        address::parse(&page);
    }
}

const LETTERS: &[&str] = &[
    "From: =?utf-8?B?xZp3aWF0?= <a@example.com>\r\nTo: b@example.com, \"C, D\" <c@example.com>\r\nSubject: =?iso-8859-2?Q?=A6roda?=\r\nDate: Mon, 28 Dec 2026 10:00:00 +0100\r\nMessage-ID: <1@example.com>\r\nReferences: <0@example.com>\r\nContent-Type: multipart/mixed; boundary=\"x\"\r\n\r\n--x\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: quoted-printable\r\n\r\n=C5=9Aroda=\r\n i czwartek\r\n--x\r\nContent-Type: text/html\r\nContent-Transfer-Encoding: base64\r\n\r\nPHA+xZo8L3A+\r\n--x\r\nContent-Type: image/png; name=\"=?utf-8?Q?=C5=9A.png?=\"\r\nContent-Disposition: attachment; filename*=utf-8''%C5%9A.png\r\nContent-Transfer-Encoding: base64\r\n\r\niVBORw0KGgo=\r\n--x--\r\n",
    "From: a@example.com\r\nSubject: x\r\n\r\nŚ\r\n",
];

#[test]
fn no_message_brings_the_parser_down() {
    let mut dice = Dice(0x2545_f491_4f6c_dd1d);
    for round in 0..rounds(4000) {
        let letter = broken(LETTERS[round % LETTERS.len()], &mut dice);
        mime::headers(letter.as_bytes());
        if let Some(whole) = mime::Whole::parse(letter.into_bytes()) {
            whole.headers();
            let body = whole.body();
            html::snippet(&body.text);
            for (attachment, _) in whole.attachments() {
                let name = mime::safe_name(&attachment.name);
                assert!(!name.contains('/') && !name.is_empty(), "{name:?}");
            }
        }
    }
}
