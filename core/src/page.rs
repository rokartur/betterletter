//! A message in the design its writer gave it, for a web view inside the conversation. Which messages have a design at
//! all is decided here: words, pictures and quotes in the app's own type need no web view.

use std::ops::Range;

use percent_encoding::{NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};

use crate::html::{Clean, escape};
use crate::readable::{Tree, VOID};

/// The scheme of every picture in a page. The app answers for it, so the page itself has nothing to ask the network for.
pub const PICTURE: &str = "betterletter-picture";
/// How the address of one from the network starts.
const NETWORK: &str = "betterletter-picture:http";

/// The parts of a message that need a web view, each as a whole page without a head.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Pages {
    pub own: Option<Page>,
    /// The message quoted under it.
    pub quote: Option<Page>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Page {
    /// What browsers go by to tell old pages from new; empty for the oldest kind.
    pub doctype: &'static str,
    /// The writer's styles, without their element.
    pub css: String,
    /// `<body …>` and all that is in it.
    pub body: String,
    /// It has a colour or a picture behind something, so its text only fits what the writer put it on.
    pub ground: bool,
    /// It says it looks right on a dark page too.
    pub dark: bool,
    /// There are pictures from the network; loading them tells the sender that the message was opened.
    pub remote: bool,
}

/// The pages of a message, from its HTML as it came and cleaned. `split` when the quote is shown apart (`readable`).
/// Without `pictures` those from the network give way to their descriptions.
pub fn pages(original: &str, clean: &Clean, split: bool, pictures: bool) -> Pages {
    let tree = Tree::parse(&clean.html);
    let end = tree.nodes.len();
    let part = |nodes: Range<usize>| part(&tree, nodes, original, clean, pictures);
    match tree.quote().filter(|_| split) {
        Some(start) => Pages { own: part(1..start), quote: part(start..end) },
        None => Pages { own: part(1..end), quote: None },
    }
}

fn part(tree: &Tree, nodes: Range<usize>, original: &str, clean: &Clean, pictures: bool) -> Option<Page> {
    let seen = |at: &usize| !tree.is_hidden(*at);
    let ground = grounds(&tree.css) || nodes.clone().filter(seen).any(|at| has_ground(tree, at));
    let designed = ground || nodes.clone().filter(seen).any(|at| lays_out(tree, at) || has_color(tree, at));
    if !designed {
        return None;
    }
    let top = body(tree, original);
    let mut writer = Writer { tree, nodes, top, pictures, remote: false, html: String::from("<body") };
    if let Some(top) = top {
        writer.attributes(top);
    }
    writer.html += "><betterletter-all>";
    writer.element(0);
    writer.html += "</betterletter-all></body>";
    let css = with_own_addresses(&tree.css);
    let remote = writer.remote || css.contains(NETWORK);
    Some(Page { doctype: doctype(original), css, body: writer.html, ground, dark: clean.dark, remote })
}

/// The element the cleaner made out of `<body …>`.
fn body(tree: &Tree, original: &str) -> Option<usize> {
    let first = tree.nodes[0].children.iter().copied().find(|at| !tree.nodes[*at].name.is_empty() || !tree.nodes[*at].text.trim().is_empty())?;
    (tree.nodes[first].name == "div" && original.to_ascii_lowercase().contains("<body")).then_some(first)
}

/// Pages without a doctype and those of the transitional kind stack their pictures without gaps, which mail relies on.
fn doctype(original: &str) -> &'static str {
    let start: String = original.chars().take(600).collect::<String>().to_ascii_lowercase();
    match start.split_once("<!doctype") {
        None => "",
        Some((_, rest)) if rest.split('>').next().is_some_and(|kind| kind.contains("transitional")) => {
            r#"<!DOCTYPE html PUBLIC "-//W3C//DTD XHTML 1.0 Transitional//EN" "http://www.w3.org/TR/xhtml1/DTD/xhtml1-transitional.dtd">"#
        }
        Some(_) => "<!DOCTYPE html>",
    }
}

struct Writer<'a> {
    tree: &'a Tree,
    nodes: Range<usize>,
    /// The element that is written as the body.
    top: Option<usize>,
    pictures: bool,
    remote: bool,
    html: String,
}

impl Writer<'_> {
    fn element(&mut self, at: usize) {
        // Every element comes before what is in it, so nothing behind the end can hold something before it.
        if at >= self.nodes.end {
            return;
        }
        let node = &self.tree.nodes[at];
        let own = at > 0 && at >= self.nodes.start && Some(at) != self.top;
        if own && node.name.is_empty() {
            self.html += &node.text;
        }
        let named = own && !node.name.is_empty();
        if named {
            self.html += &format!("<{}", node.name);
            self.attributes(at);
            self.html.push('>');
        }
        for child in &node.children {
            self.element(*child);
        }
        if named && !VOID.contains(&node.name.as_str()) {
            self.html += &format!("</{}>", node.name);
        }
    }

    fn attributes(&mut self, at: usize) {
        for (name, value) in &self.tree.nodes[at].attributes {
            let value = match name.as_str() {
                // What is too small to see counts opens.
                "src" if self.tree.picture(at).is_none() => continue,
                "src" | "background" => own_address(value),
                "style" => with_own_addresses(value),
                _ => value.clone(),
            };
            let remote = matches!(name.as_str(), "src" | "background" | "style") && value.contains(NETWORK);
            self.remote |= remote;
            // Without an address a picture shows its description, and not the sign of a broken one.
            if remote && !self.pictures && name != "style" {
                continue;
            }
            self.html += &format!(" {name}=\"{}\"", escape(&value));
        }
    }
}

fn own_address(address: &str) -> String {
    let address = address.trim();
    if address.get(..5).is_some_and(|start| start.eq_ignore_ascii_case("data:")) {
        return address.to_string();
    }
    let whole = if address.starts_with("//") { format!("https:{address}") } else { address.to_string() };
    format!("{PICTURE}:{}", utf8_percent_encode(&whole, NON_ALPHANUMERIC))
}

/// The address a page means with one of its own.
pub fn picture_address(own: &str) -> Option<String> {
    let encoded = own.strip_prefix(PICTURE)?.strip_prefix(':')?;
    percent_decode_str(encoded).decode_utf8().ok().map(String::from)
}

/// CSS with every `url(…)` turned into an address of the app's own. One hidden by escapes stays, and leads nowhere.
fn with_own_addresses(css: &str) -> String {
    let lower = css.to_ascii_lowercase();
    let mut out = String::with_capacity(css.len());
    let mut from = 0;
    while let Some(start) = lower[from..].find("url(").map(|at| from + at + 4) {
        let Some(end) = css[start..].find(')').map(|at| start + at) else { break };
        let address = css[start..end].trim_matches(|c: char| c.is_whitespace() || c == '"' || c == '\'');
        // An address in quotes may have a `)` in it; then this is not all of it.
        let whole = css[start..end].matches(['"', '\'']).count() % 2 == 0;
        out += &css[from..start];
        out += &if whole && !address.is_empty() { format!("\"{}\"", own_address(address)) } else { css[start..end].to_string() };
        from = end;
    }
    out + &css[from..]
}

/// A table that places things on the page.
fn lays_out(tree: &Tree, at: usize) -> bool {
    let node = &tree.nodes[at];
    node.name == "table" && node.full && !tree.is_data(&tree.rows(at))
}

fn has_ground(tree: &Tree, at: usize) -> bool {
    tree.get(at, "background").is_some_and(|address| !address.trim().is_empty())
        || tree.get(at, "bgcolor").is_some_and(is_ground)
        || ["background", "background-color", "background-image"].iter().any(|property| tree.style(at, property).is_some_and(|value| is_ground(&value)))
}

fn has_color(tree: &Tree, at: usize) -> bool {
    let node = &tree.nodes[at];
    // The app gives links a colour of its own.
    if !node.full || node.name == "a" {
        return false;
    }
    let color = tree.get(at, "color").map(str::to_ascii_lowercase).or_else(|| tree.style(at, "color"));
    color.and_then(|color| rgb(&color)).is_some_and(|[red, green, blue]| red.max(green).max(blue) - red.min(green).min(blue) > 40)
}

/// Whether a style sheet puts something behind the text.
fn grounds(css: &str) -> bool {
    let css = css.to_ascii_lowercase();
    css.split(['{', ';', '}'])
        .filter_map(|declaration| declaration.split_once(':'))
        .any(|(name, value)| matches!(name.trim(), "background" | "background-color" | "background-image") && is_ground(value))
}

/// Whether this background can be seen on white.
fn is_ground(value: &str) -> bool {
    let value = value.to_ascii_lowercase();
    let value = value.trim_end().trim_end_matches("!important").trim();
    if value.contains("url(") || value.contains("gradient(") {
        return true;
    }
    // `background: #fff none repeat` has its colour among other words.
    let functions = value.contains('(');
    let words = if functions { vec![value] } else { value.split_whitespace().collect() };
    words.into_iter().filter_map(rgb).any(|color| color.iter().any(|part| *part < 250))
}

/// A colour as CSS and old HTML write it; None for transparent ones and for words that are none.
fn rgb(value: &str) -> Option<[u8; 3]> {
    let value = value.trim_end().trim_end_matches("!important").trim();
    if let Some((_, rest)) = value.split_once("rgb") {
        let numbers: Vec<f32> = rest.split(|c: char| !c.is_ascii_digit() && c != '.').filter_map(|number| number.parse().ok()).collect();
        let [red, green, blue, alpha @ ..] = numbers.as_slice() else { return None };
        return (alpha.first() != Some(&0.)).then_some([*red as u8, *green as u8, *blue as u8]);
    }
    let named = match value {
        "white" => "ffffff",
        "black" => "000000",
        "gray" | "grey" => "808080",
        "silver" | "lightgray" | "lightgrey" => "c8c8c8",
        "whitesmoke" => "f5f5f5",
        "red" => "ff0000",
        "maroon" | "darkred" => "8b0000",
        "blue" => "0000ff",
        "navy" | "darkblue" => "000080",
        "green" => "008000",
        "lime" => "00ff00",
        "teal" => "008080",
        "aqua" | "cyan" => "00ffff",
        "purple" => "800080",
        "fuchsia" | "magenta" => "ff00ff",
        "yellow" => "ffff00",
        "olive" => "808000",
        "orange" => "ffa500",
        _ => value.strip_prefix('#').unwrap_or(value),
    };
    if !named.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let part = |at: usize, length: usize| u8::from_str_radix(&named[at * length..(at + 1) * length].repeat(3 - length), 16).ok();
    match named.len() {
        3 => Some([part(0, 1)?, part(1, 1)?, part(2, 1)?]),
        6 => Some([part(0, 2)?, part(1, 2)?, part(2, 2)?]),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{Pages, pages, picture_address, rgb, with_own_addresses};
    use crate::{html, readable};

    fn of(original: &str) -> Pages {
        let clean = html::clean(original);
        let split = !readable::readable(&clean.html, true).quote.is_empty();
        pages(original, &clean, split, true)
    }

    #[test]
    fn words_alone_need_no_web_view() {
        for plain in [
            "<p>Hello</p>",
            r##"<html><body bgcolor="#FFFFFF" style="background:white none"><div style="font-family:Calibri;color:#000">Hi <a href="https://a.example" style="color:#0563c1">there</a></div></body></html>"##,
            r##"<style>a:link{color:#0563C1} p.MsoNormal{margin:0;background-color: #ffffff}</style><p class="MsoNormal" style="color:rgb(33, 33, 33)">Hi</p>"##,
            "<table border=1><tr><td>Code</td><td>12</td></tr><tr><td>Until</td><td>Friday</td></tr></table>",
            r##"<p>Hi</p><div style="display:none;background:#123456">hidden</div>"##,
        ] {
            assert_eq!(of(plain), Pages::default(), "{plain}");
        }
    }

    #[test]
    fn a_design_is_kept() {
        for (designed, ground) in [
            (r##"<table width="600"><tr><td><h1>News</h1><p>Words</p></td></tr></table>"##, false),
            (r##"<div style="background-color:#f2f2f2">Words</div>"##, true),
            (r##"<style>.box{background:#0a5}</style><div class="box">Words</div>"##, true),
            (r##"<body bgcolor="#eee">Words</body>"##, true),
            (r##"<p>One <font color="red">red</font> word</p>"##, false),
            (r##"<div style="background-image:url(https://a.example/x.png)">Words</div>"##, true),
        ] {
            assert_eq!(of(designed).own.map(|page| page.ground), Some(ground), "{designed}");
        }
    }

    #[test]
    fn pictures_go_through_the_app() {
        let page = of(r##"<body background="//a.example/back.png"><table><tr><td style="background:url('https://a.example/a b.png')"><img src="https://a.example/x.png?a=1&amp;b=2" width="90"><img src="cid:logo@x"><img src="data:image/png;base64,AA"><img src="https://a.example/open.gif" width="1" height="1">Words</td></tr></table></body>"##)
            .own
            .unwrap();
        assert!(!page.body.contains("//a.example"), "{}", page.body);
        let mut asked: Vec<String> = page.body.split(['"', ';']).filter_map(|part| picture_address(part.trim_start_matches("&quot").trim_end_matches("&quot"))).collect();
        asked.sort();
        assert_eq!(asked, ["cid:logo@x", "https://a.example/a b.png", "https://a.example/back.png", "https://a.example/x.png?a=1&b=2"]);
        assert!(page.body.contains(r#"src="data:image/png;base64,AA""#) && page.body.contains(r#"<img width="1" height="1">"#) && page.remote, "{}", page.body);
    }

    #[test]
    fn withheld_pictures_leave_their_descriptions() {
        let original = r#"<table><tr><td><img src="https://a.example/x.png" alt="Shop"><img src="cid:logo">Words</td></tr></table>"#;
        let page = pages(original, &html::clean(original), false, false).own.unwrap();
        assert!(page.remote && page.body.contains(r#"<img alt="Shop"><img src="betterletter-picture:cid%3Alogo">"#), "{}", page.body);
        let original = "<style>td{background:url(//a.example/x.png)}</style><table><tr><td>Words</td></tr></table>";
        assert!(pages(original, &html::clean(original), false, false).own.unwrap().remote);
    }

    #[test]
    fn style_sheets_load_nothing_by_themselves() {
        let css = with_own_addresses("a{background:URL( \"https://a.example/x.png\" ) no-repeat} b{background:url(//b.example/y)} c{background:url('cut)");
        assert!(!css.contains("a.example/") && !css.contains("//b.example") && css.contains("no-repeat} b{"), "{css}");
        assert_eq!(css.matches(super::PICTURE).count(), 2);
    }

    #[test]
    fn the_body_keeps_its_place_and_the_page_its_kind() {
        let page = of(r##"<!DOCTYPE html PUBLIC "-//W3C//DTD XHTML 1.0 Transitional//EN" "x"><html><body class="mail" style="margin:0;background:#eee"><p title="a&nbsp;&quot;b&quot;">Words &amp; more</p></body></html>"##).own.unwrap();
        assert!(page.doctype.contains("Transitional"));
        assert!(page.body.starts_with(r##"<body style="margin:0;background:#eee" class="mail"><betterletter-all><p title="a"##), "{}", page.body);
        assert!(page.body.contains("&quot;b&quot;\">Words &amp; more</p>") && !page.body.contains("&amp;nbsp;"), "{}", page.body);
        assert_eq!(of(r##"<body bgcolor="#eee">x</body>"##).own.unwrap().doctype, "");
        assert_eq!(of(r##"<!doctype html><body bgcolor="#eee">x</body>"##).own.unwrap().doctype, "<!DOCTYPE html>");
    }

    #[test]
    fn an_answer_and_what_it_quotes_are_pages_of_their_own() {
        let news = r##"<table bgcolor="#eee"><tr><td>News</td></tr></table>"##;
        let pages = of(&format!(r#"<div>Look at this</div><div class="gmail_quote">On Monday Ola wrote:{news}</div>"#));
        assert_eq!(pages.own, None);
        let quote = pages.quote.unwrap().body;
        assert!(quote.contains("News") && !quote.contains("Look at this"), "{quote}");
        let pages = of(&format!(r##"{news}<div class="gmail_quote">On Monday Ola wrote:<p>Hi</p></div>"##));
        assert!(pages.quote.is_none() && !pages.own.unwrap().body.contains("Ola"));
        // A forwarded message is nothing but its quote.
        assert!(of(&format!(r#"<div class="gmail_quote">{news}</div>"#)).own.is_some());
    }

    #[test]
    fn reads_colors() {
        assert_eq!(rgb("#fff"), Some([255; 3]));
        assert_eq!(rgb("0A5080"), Some([10, 80, 128]));
        assert_eq!(rgb("rgba(1, 2, 3, 0)"), None);
        assert_eq!(rgb("rgb(1 2 3) !important"), Some([1, 2, 3]));
        assert_eq!(rgb("transparent"), None);
        assert_eq!(rgb("żółty"), None);
    }
}
