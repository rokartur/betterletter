//! HTML in both directions: a stranger's page made safe to show, HTML as text for the list and the search, and plain
//! text as HTML for a reply.

use std::borrow::Cow;
use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// A message's HTML with everything active taken out.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Clean {
    pub html: String,
    /// It loads images or fonts from the network, which tells the sender that the message was opened.
    pub remote: bool,
    /// It sets colors of its own, so it needs the white page it was made for.
    pub styled: bool,
    /// It says it looks right on a dark page too.
    pub dark: bool,
}

const TAGS: [&str; 79] = [
    "a",
    "abbr",
    "acronym",
    "address",
    "article",
    "aside",
    "b",
    "bdi",
    "bdo",
    "big",
    "blockquote",
    "br",
    "caption",
    "center",
    "cite",
    "code",
    "col",
    "colgroup",
    "data",
    "dd",
    "del",
    "details",
    "dfn",
    "dir",
    "div",
    "dl",
    "dt",
    "em",
    "figcaption",
    "figure",
    "font",
    "footer",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "header",
    "hr",
    "i",
    "img",
    "ins",
    "kbd",
    "li",
    "main",
    "map",
    "mark",
    "nav",
    "ol",
    "p",
    "pre",
    "q",
    "s",
    "samp",
    "section",
    "small",
    "span",
    "strike",
    "strong",
    "style",
    "sub",
    "summary",
    "sup",
    "table",
    "tbody",
    "td",
    "tfoot",
    "th",
    "thead",
    "time",
    "tr",
    "tt",
    "u",
    "ul",
    "var",
    "wbr",
    "area",
    "nobr",
];

const ATTRIBUTES: [&str; 42] = [
    "align",
    "alt",
    "aria-hidden",
    "aria-label",
    "background",
    "bgcolor",
    "border",
    "bordercolor",
    "cellpadding",
    "cellspacing",
    "class",
    "clear",
    "color",
    "cols",
    "colspan",
    "coords",
    "datetime",
    "dir",
    "face",
    "height",
    "hspace",
    "id",
    "lang",
    "name",
    "noshade",
    "nowrap",
    "role",
    "rowspan",
    "rules",
    "shape",
    "size",
    "span",
    "start",
    "style",
    "summary",
    "title",
    "type",
    "usemap",
    "valign",
    "value",
    "vspace",
    "width",
];

/// Takes scripts, forms, frames and every other active thing out of `html`. What stays is what mail is made of: text,
/// tables, images and styles. The reader's content policy stops the network on top of this.
pub fn clean(html: &str) -> Clean {
    let html = without_comments(html);
    let html = body_as_div(&html);
    let remote = Arc::new(AtomicBool::new(false));
    let saw = remote.clone();
    let mut builder = ammonia::Builder::empty();
    builder
        .tags(HashSet::from(TAGS))
        .clean_content_tags(HashSet::from(["script", "title", "noembed", "noframes", "iframe", "object", "template", "textarea", "select"]))
        .generic_attributes(HashSet::from(ATTRIBUTES))
        .add_tag_attributes("a", ["href"])
        .add_tag_attributes("area", ["href"])
        .add_tag_attributes("img", ["src"])
        .url_schemes(HashSet::from(["http", "https", "mailto", "tel", "cid", "data"]))
        .link_rel(None)
        .strip_comments(true)
        .attribute_filter(move |element, attribute, value| {
            let scheme = value.trim_start().split(':').next().unwrap_or_default().to_ascii_lowercase();
            let network = matches!(scheme.as_str(), "http" | "https") || value.trim_start().starts_with("//");
            match (element, attribute) {
                ("a" | "area", "href") => matches!(scheme.as_str(), "http" | "https" | "mailto" | "tel").then_some(Cow::Borrowed(value)),
                ("img", "src") | (_, "background") => {
                    saw.fetch_or(network, Ordering::Relaxed);
                    let shown = network || scheme == "cid" || value.trim_start().get(..11).is_some_and(|start| start.eq_ignore_ascii_case("data:image/"));
                    shown.then_some(Cow::Borrowed(value))
                }
                (_, "style") => {
                    saw.fetch_or(loads(value), Ordering::Relaxed);
                    Some(Cow::Borrowed(value))
                }
                _ => Some(Cow::Borrowed(value)),
            }
        });
    let clean = builder.clean(&html).to_string();
    let lower = clean.to_ascii_lowercase();
    let remote = remote.load(Ordering::Relaxed) || styles(&lower).any(loads);
    let styled = ["bgcolor=", "background", "color:", " color="].iter().any(|mark| lower.contains(mark));
    let original = html.to_ascii_lowercase();
    let scheme = original.match_indices("color-scheme").any(|(at, _)| original[at..].chars().take(80).collect::<String>().contains("dark"));
    let dark = scheme || styles(&lower).any(|css| css.contains("prefers-color-scheme"));
    Clean { html: clean, remote, styled, dark }
}

/// The contents of the `<style>` elements in `html`, which is in lower case.
fn styles(html: &str) -> impl Iterator<Item = &str> {
    html.split("<style").skip(1).filter_map(|rest| rest.split("</style").next())
}

/// Whether CSS loads something from the network.
fn loads(css: &str) -> bool {
    let css = css.to_ascii_lowercase();
    let address = css.split("url(").skip(1).any(|rest| {
        let target = rest.trim_start_matches([' ', '"', '\'', '\t', '\n']);
        target.starts_with("http") || target.starts_with("//")
    });
    address || css.contains("@import")
}

/// Drops comments, Outlook's `<!--[if mso]>` blocks among them, before anything looks for tags. `<![if !mso]>` marks
/// stay outside: a parser takes them for comments of their own.
fn without_comments(html: &str) -> Cow<'_, str> {
    if !html.contains("<!--") {
        return Cow::Borrowed(html);
    }
    let mut text = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(at) = rest.find("<!--") {
        text.push_str(&rest[..at]);
        // `<!-->` and `<!--->` are whole comments.
        let after = &rest[at + 4..];
        rest = if let Some(short) = after.strip_prefix('>').or_else(|| after.strip_prefix("->")) { short } else { after.find("-->").map_or("", |end| &after[end + 3..]) };
    }
    text.push_str(rest);
    Cow::Owned(text)
}

/// Turns `<body …>` into a `<div>` with the same look, since a sanitizer keeps no body: many newsletters set their
/// background and text color there. The direction of a right-to-left `<html>` comes along.
fn body_as_div(html: &str) -> Cow<'_, str> {
    let lower = html.to_ascii_lowercase();
    let Some((start, end)) = tag(&lower, "body") else { return Cow::Borrowed(html) };
    let attributes = attributes(&html[start + 5..end]);
    let get = |name: &str| attributes.iter().find(|(own, _)| own == name).map(|(_, value)| value.as_str());
    let mut style = String::new();
    for (attribute, property) in [("bgcolor", "background-color"), ("text", "color")] {
        if let Some(value) = get(attribute) {
            style += &format!("{property}:{value};");
        }
    }
    style += get("style").unwrap_or_default();
    let direction = get("dir").map(str::to_string).or_else(|| {
        let (start, end) = tag(&lower, "html")?;
        self::attributes(&html[start + 5..end]).into_iter().find(|(name, _)| name == "dir").map(|(_, value)| value)
    });
    let mut open = String::from("<div");
    for (name, value) in
        [("style", Some(style.as_str()).filter(|style| !style.is_empty())), ("class", get("class")), ("id", get("id")), ("background", get("background")), ("dir", direction.as_deref())]
    {
        if let Some(value) = value {
            open += &format!(" {name}=\"{}\"", escape(value));
        }
    }
    let close = lower.rfind("</body").filter(|at| *at > end).unwrap_or(html.len());
    Cow::Owned(format!("{}{open}>{}</div>{}", &html[..start], &html[end + 1..close], &html[close..]))
}

/// Where the first `<name …>` starts and where its `>` is, in lower-case `html`.
fn tag(html: &str, name: &str) -> Option<(usize, usize)> {
    let open = format!("<{name}");
    let start = html.match_indices(&open).map(|(at, _)| at).find(|at| html[at + open.len()..].starts_with(|c: char| c.is_whitespace() || c == '>' || c == '/'))?;
    let mut quote = None;
    for (at, c) in html[start..].char_indices() {
        match (quote, c) {
            (None, '>') => return Some((start, start + at)),
            (None, '"' | '\'') => quote = Some(c),
            (Some(open), c) if open == c => quote = None,
            _ => {}
        }
    }
    None
}

pub(crate) fn attributes(text: &str) -> Vec<(String, String)> {
    raw_attributes(text).into_iter().map(|(name, value)| (name, unescape(value))).collect()
}

/// The attributes of a tag as they are written, their `&…;` too.
pub(crate) fn raw_attributes(text: &str) -> Vec<(String, &str)> {
    let mut found = Vec::new();
    let mut rest = text.trim_start_matches(|c: char| c.is_whitespace() || c == '/');
    while !rest.is_empty() {
        let end = rest.find(|c: char| c.is_whitespace() || c == '=').unwrap_or(rest.len());
        let name = rest[..end].to_ascii_lowercase();
        rest = rest[end..].trim_start();
        let mut value = "";
        if let Some(after) = rest.strip_prefix('=') {
            let after = after.trim_start();
            let quote = after.chars().next().filter(|c| matches!(c, '"' | '\''));
            (value, rest) = match quote {
                Some(quote) => after[1..].split_once(quote).unwrap_or((&after[1..], "")),
                None => after.split_at(after.find(char::is_whitespace).unwrap_or(after.len())),
            };
        }
        if !name.is_empty() {
            found.push((name, value));
        } else if end == 0 && value.is_empty() {
            // A stray `=`: skip it, or the loop would stand still.
            rest = rest.get(1..).unwrap_or_default();
        }
        rest = rest.trim_start();
    }
    found
}

pub(crate) fn unescape(text: &str) -> String {
    text.replace("&nbsp;", "\u{a0}").replace("&quot;", "\"").replace("&#39;", "'").replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&")
}

pub fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// The text of an HTML message, blocks on lines of their own.
pub fn to_text(html: &str) -> String {
    let html = without_comments(html);
    let html = without_elements(&html, &["style", "script", "title", "head"]);
    tidy(&mail_parser::html_to_text(&with_points(&html)))
}

/// Puts a dash or its number before the words of each point of a list, as somebody would type it.
fn with_points(html: &str) -> String {
    let lower = html.to_ascii_lowercase();
    if !lower.contains("<li") {
        return html.to_string();
    }
    // The lists around a place: the number of the next point, or None where they have dashes.
    let mut lists: Vec<Option<u32>> = Vec::new();
    let mut point: Option<String> = None;
    let mut out = String::with_capacity(html.len() + 64);
    let mut at = 0;
    while at < html.len() {
        let start = lower[at..].find('<').map_or(html.len(), |found| at + found);
        let words = &html[at..start];
        let blank = words.len() - words.trim_start().len();
        out.push_str(&words[..blank]);
        if blank < words.len() {
            out += &point.take().unwrap_or_default();
        }
        out.push_str(&words[blank..]);
        let end = lower[start..].find('>').map_or(html.len(), |found| start + found + 1);
        let tag = lower[start..end].trim_start_matches('<').trim_end_matches('>');
        match tag.split(|c: char| c.is_whitespace()).next().unwrap_or_default() {
            "ul" => lists.push(None),
            "ol" => {
                let first = raw_attributes(&tag[2..]).into_iter().find(|(name, _)| name == "start").and_then(|(_, value)| value.parse().ok());
                lists.push(Some(first.unwrap_or(1)));
            }
            "/ul" | "/ol" => {
                lists.pop();
            }
            "li" => {
                point = Some(match lists.last_mut() {
                    Some(Some(next)) => {
                        let number = *next;
                        *next = number.saturating_add(1);
                        format!("{number}. ")
                    }
                    _ => "- ".to_string(),
                });
            }
            "/li" => point = None,
            _ => {}
        }
        out.push_str(&html[start..end]);
        at = end;
    }
    out
}

/// Drops the named elements with their contents.
fn without_elements(html: &str, names: &[&str]) -> String {
    let mut html = html.to_string();
    for name in names {
        let lower = html.to_ascii_lowercase();
        let close = format!("</{name}");
        let (mut kept, mut at) = (String::with_capacity(html.len()), 0);
        while let Some((start, open_end)) = tag(&lower[at..], name).map(|(start, end)| (at + start, at + end)) {
            kept.push_str(&html[at..start]);
            // A `<head>` nobody closed ends at the body; anything else nobody closed takes the rest with it, as in a browser.
            let end = lower[open_end..].find(&close).map(|end| open_end + end);
            at = match end {
                Some(end) => lower[end..].find('>').map_or(html.len(), |close| end + close + 1),
                None if *name == "head" => lower[open_end..].find("<body").map_or(open_end + 1, |body| open_end + body),
                None => html.len(),
            };
        }
        kept.push_str(&html[at..]);
        html = kept;
    }
    html
}

/// Trims lines and leaves at most one empty line between paragraphs.
fn tidy(text: &str) -> String {
    let mut tidy = String::with_capacity(text.len());
    let mut empty = 0;
    for line in text.lines() {
        let line = line.trim_end().trim_start_matches(['\u{a0}', ' ', '\t']);
        if line.chars().all(|c| c.is_whitespace() || is_padding(c)) {
            empty += 1;
            continue;
        }
        if !tidy.is_empty() {
            tidy.push_str(if empty > 0 { "\n\n" } else { "\n" });
        }
        empty = 0;
        tidy.push_str(line);
    }
    tidy
}

/// Characters that draw nothing. Newsletters put hundreds of them after the preview text.
pub(crate) fn is_padding(c: char) -> bool {
    matches!(c, '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}' | '\u{1160}' | '\u{17b4}' | '\u{17b5}' | '\u{180e}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{2800}' | '\u{3164}' | '\u{feff}' | '\u{ffa0}')
}

/// How long the preview of a message is, in characters: five lines of a wide list.
const SNIPPET: usize = 400;

/// The first words of a message for the list: its own text, without the quoted message under a reply.
pub fn snippet(text: &str) -> String {
    let mut snippet = String::new();
    let mut length = 0;
    let own = split_quote(text).0;
    let lines = own.lines().filter(|line| !line.starts_with('>')).map(|line| line.strip_prefix("- ").unwrap_or(line));
    for word in lines.flat_map(str::split_whitespace) {
        let word: String = word.chars().filter(|c| !is_padding(*c)).collect();
        // Lines of dashes and stars separate; they say nothing.
        if word.is_empty() || word.len() > 2 && word.chars().all(|c| matches!(c, '-' | '_' | '=' | '*' | '~' | '#' | '|')) {
            continue;
        }
        let long = word.chars().count();
        if length > 0 && length + 1 + long > SNIPPET {
            snippet.push('…');
            break;
        }
        if length > 0 {
            snippet.push(' ');
            length += 1;
        }
        length += long;
        snippet.push_str(&word);
    }
    // A single word may be longer than all of it.
    if length > SNIPPET { snippet.chars().take(SNIPPET).chain(['…']).collect() } else { snippet }
}

/// Splits a plain-text message where the quoted one under it starts: at `On … wrote:` before `>` lines, at a run of
/// `>` lines that lasts to the end, or at `-----Original Message-----`. The quote is empty when there is none.
pub fn split_quote(text: &str) -> (&str, &str) {
    let mut lines: Vec<(usize, &str)> = Vec::new();
    let mut at = 0;
    for line in text.split_inclusive('\n') {
        lines.push((at, line.trim()));
        at += line.len();
    }
    let original = lines.iter().position(|(_, line)| {
        let words = line.trim_matches(['-', ' ', '_']);
        line.starts_with("---")
            && ["Original Message", "Wiadomość oryginalna", "Oryginalna wiadomość", "Ursprüngliche Nachricht", "Message d'origine", "Forwarded message", "Treść przekazanej wiadomości"]
                .contains(&words)
    });
    // From the end: quoted lines and empty ones, up to a line that is neither.
    let mut first = lines.len();
    while first > 0 && (lines[first - 1].1.starts_with('>') || lines[first - 1].1.is_empty()) {
        first -= 1;
    }
    let quoted = lines[first..].iter().any(|(_, line)| line.starts_with('>'));
    let mut start = quoted.then_some(first);
    if let Some(quote) = start {
        // `On Mon, 7 Dec 2026, Jan wrote:` over one or two lines.
        let intro = lines[..quote].iter().rposition(|(_, line)| !line.is_empty());
        if let Some(last) = intro.filter(|last| lines[*last].1.ends_with(':')) {
            let above = last.checked_sub(1).filter(|above| !lines[*above].1.is_empty() && starts_intro(lines[*above].1) && !starts_intro(lines[last].1));
            start = Some(above.unwrap_or(last));
        }
    }
    let Some(start) = [original, start].into_iter().flatten().min() else { return (text, "") };
    let cut = lines.get(start).map_or(text.len(), |(at, _)| *at);
    // A message that is nothing but a quote, such as a bare forward, is shown whole.
    if text[..cut].trim().is_empty() { (text, "") } else { (text[..cut].trim_end(), &text[cut..]) }
}

fn starts_intro(line: &str) -> bool {
    ["On ", "Am ", "Le ", "El ", "Dnia ", "W dniu ", "Il ", "Op ", "Em "].iter().any(|start| line.starts_with(start)) || line.starts_with(|c: char| c.is_ascii_digit())
}

/// Plain text as HTML: links live, line breaks kept, `>` levels as quotes.
pub fn from_text(text: &str) -> String {
    let mut html = String::with_capacity(text.len() * 5 / 4);
    let mut depth = 0;
    let mut first = true;
    for line in text.lines() {
        let (level, rest) = quote_level(line);
        while depth < level {
            html.push_str("<blockquote type=\"cite\">");
            (depth, first) = (depth + 1, true);
        }
        while depth > level {
            html.push_str("</blockquote>");
            (depth, first) = (depth - 1, true);
        }
        if !std::mem::take(&mut first) {
            html.push_str("<br>");
        }
        html.push_str(&spaces(&linked(rest)));
    }
    html.push_str(&"</blockquote>".repeat(depth));
    html
}

/// How many `>` a line starts with, and what follows them.
pub(crate) fn quote_level(line: &str) -> (usize, &str) {
    let (mut level, mut rest) = (0, line);
    while let Some(after) = rest.trim_start_matches(' ').strip_prefix('>') {
        // `>From` is a line some servers mark, not a quote.
        if level == 0 && after.starts_with("From ") {
            break;
        }
        (level, rest) = (level + 1, after);
    }
    if level > 0 { (level.min(20), rest.strip_prefix(' ').unwrap_or(rest)) } else { (0, line) }
}

/// Keeps runs of spaces, which tables drawn in text depend on: all but the last of a run become no-break spaces.
fn spaces(html: &str) -> String {
    let mut kept = String::with_capacity(html.len());
    let mut chars = html.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\t' => kept.push_str("&nbsp;&nbsp;&nbsp; "),
            ' ' if kept.is_empty() || matches!(chars.peek(), Some(' ' | '\t')) => kept.push_str("&nbsp;"),
            c => kept.push(c),
        }
    }
    kept
}

/// `text` escaped, with its web and mail addresses as links.
pub fn linked(text: &str) -> String {
    let mut html = String::with_capacity(text.len() + 16);
    let mut done = 0;
    for (start, end, target) in links(text) {
        html.push_str(&escape(&text[done..start]));
        html.push_str(&format!("<a href=\"{}\">{}</a>", escape(&target), escape(&text[start..end])));
        done = end;
    }
    html.push_str(&escape(&text[done..]));
    html
}

/// The web and mail addresses in `text`: where each starts and ends, and what it links to.
pub(crate) fn links(text: &str) -> Vec<(usize, usize, String)> {
    let mut found = Vec::new();
    let mut at = 0;
    for word in text.split_inclusive(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"')) {
        let start = at;
        at += word.len();
        let word = word.trim_end_matches(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"'));
        // The address may stand behind a bracket or a label: `(https://…)`, `strona:https://…`.
        let lower = word.to_ascii_lowercase();
        let web = ["https://", "http://", "www."].iter().filter_map(|scheme| lower.find(scheme)).min();
        let (from, target) = if let Some(web) = web.filter(|web| *web == 0 || !word[..*web].ends_with(|c: char| c.is_alphanumeric())) {
            (web, None)
        } else if word.contains('@') {
            (word.len() - word.trim_start_matches(['(', '[', '{', '\'', '„', ',', ';', ':']).len(), Some("mailto:"))
        } else {
            continue;
        };
        let address = trimmed(&word[from..]);
        let link = match target {
            Some(mailto) => {
                let bare = address.strip_prefix("mailto:").unwrap_or(address);
                if !crate::address::valid(bare) || !bare.rsplit('@').next().is_some_and(|domain| domain.contains('.')) {
                    continue;
                }
                format!("{mailto}{bare}")
            }
            None if address.len() < 8 => continue,
            None if address.to_ascii_lowercase().starts_with("www.") => format!("http://{address}"),
            None => address.to_string(),
        };
        found.push((start + from, start + from + address.len(), link));
    }
    found
}

/// Without the punctuation of the sentence around it; a closing bracket stays when the address opened it.
fn trimmed(address: &str) -> &str {
    let mut address = address;
    while let Some(last) = address.chars().next_back() {
        let unopened = |open: char, close: char| last == close && address.matches(open).count() < address.matches(close).count();
        if matches!(last, '.' | ',' | ';' | ':' | '!' | '?' | '\'' | '”' | '’' | '…' | '*') || unopened('(', ')') || unopened('[', ']') || unopened('{', '}') {
            address = &address[..address.len() - last.len_utf8()];
        } else {
            break;
        }
    }
    address
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_keep_their_points_and_numbers() {
        let html = "<p>Plan:</p><ol start=\"3\"><li>Ściany</li><LI><p>Drzwi</p><ul><li>białe<li> <li>ciche</ul></li><li>Okna</li></ol><ul><li><b>Koniec</b></li></ul><p>a &lt;li&gt; b</p>";
        assert_eq!(to_text(html).lines().filter(|line| !line.is_empty()).collect::<Vec<_>>(), ["Plan:", "3. Ściany", "4. Drzwi", "- białe", "- ciche", "5. Okna", "- Koniec", "a <li> b"]);
        assert_eq!(snippet("Plan:\n- białe\n- ciche"), "Plan: białe ciche");
        for broken in ["<li", "<ol start=x><li>a", "</ol></ul><li>ą<", "<ol start=4294967295><li>a<li>b"] {
            to_text(broken);
        }
    }

    #[test]
    fn takes_out_everything_active() {
        let dirty = r#"<html><head><title>T</title><script>alert(1)</script><style>p{color:red}</style></head><body onload="x()">
            <p onclick="x()">Hi <a href="javascript:x()">bad</a> <a href="https://a.pl" target="_blank">good</a></p><iframe src="https://b"></iframe>
            <form action="https://c"><input name="password"><button>Go</button></form><img src="x" onerror="x()"><object data="x">o</object><svg onload=x()><script>1</script></svg></body></html>"#;
        let clean = clean(dirty).html;
        for bad in ["script", "onload", "onclick", "onerror", "javascript", "iframe", "<form", "<input", "<object", "<svg", "alert", "<title"] {
            assert!(!clean.contains(bad), "{bad} in {clean}");
        }
        assert!(clean.contains(r#"<a href="https://a.pl">good</a>"#), "{clean}");
        assert!(clean.contains("<style>p{color:red}</style>"), "{clean}");
    }

    #[test]
    fn tells_what_loads_from_the_network() {
        assert!(clean(r#"<img src="https://t.example/pixel.gif">"#).remote);
        assert!(clean(r#"<table><tr><td background="http://t.example/bg.png">x</td></tr></table>"#).remote);
        assert!(clean(r#"<div style="background:url('https://t.example/bg.png')">x</div>"#).remote);
        assert!(clean(r#"<style>@import "https://t.example/a.css";</style>x"#).remote);
        let own = clean(r#"<img src="cid:logo@x"><img src="data:image/png;base64,AA=="><a href="https://a.pl">x</a>"#);
        assert!(!own.remote && own.html.contains("cid:logo@x") && own.html.contains("data:image/png"), "{}", own.html);
        assert!(!clean(r#"<img src="data:text/html,x">"#).html.contains("data:"));
    }

    #[test]
    fn a_body_keeps_its_look_as_a_div() {
        let page = clean(r##"<html dir="rtl"><body bgcolor="#112233" text=white class="m" style="margin:0"><p>x</p></body></html>"##);
        assert!(page.html.contains(r##"<div style="background-color:#112233;color:white;margin:0" class="m" dir="rtl"><p>x</p></div>"##), "{}", page.html);
        assert!(page.styled && !page.dark);
        assert!(!clean("<p>Hello <b>there</b></p>").styled);
        assert!(clean(r#"<meta name="color-scheme" content="light dark"><p style="color:#111">x</p>"#).dark);
    }

    #[test]
    fn outlook_comments_and_broken_markup_do_not_leak_or_hang() {
        let page = clean("<!--[if mso]><table><tr><td>secret</td></tr></table><![endif]--><p>shown</p><!-- open");
        assert_eq!(page.html, "<p>shown</p>");
        for broken in ["<body", "<body =", "<body a=\"b", "<body = = x>y", "<", "<!--", "<!-->", "<style>", "<b><i></b></i>", "<html dir="] {
            clean(broken);
            to_text(broken);
        }
    }

    #[test]
    fn html_reads_as_text() {
        let html = "<html><head><title>No</title><style>p{}</style></head><body><p>Dzie&#324; dobry,</p><p>w&nbsp;za&lstrok;&#261;czniku &lt;faktura&gt;.<br>Pozdrawiam</p><ul><li>raz</li><li>dwa</li></ul></body></html>";
        let text = to_text(html);
        for line in ["Dzień dobry,", "<faktura>.", "Pozdrawiam", "raz", "dwa"] {
            assert!(text.contains(line), "{line:?} in {text:?}");
        }
        assert!(!text.contains("No") && !text.contains("p{}"), "{text:?}");
        assert!(text.lines().count() >= 5, "{text:?}");
    }

    #[test]
    fn a_snippet_is_the_messages_own_words() {
        let padded = "Twoje zamówienie \u{200c}\u{a0}\u{200c}\u{a0}\u{34f} jest\n\n-----\n\nw drodze";
        assert_eq!(snippet(padded), "Twoje zamówienie jest w drodze");
        assert_eq!(snippet("Zgoda!\n\nOn Mon, 7 Dec 2026, Jan <jan@example.com> wrote:\n> Może być jutro?\n"), "Zgoda!");
        let long = snippet(&"słowo ".repeat(100));
        assert!(long.ends_with("słowo słowo…") && (390..=401).contains(&long.chars().count()));
        assert_eq!(snippet(&"x".repeat(1000)), format!("{}…", "x".repeat(400)));
    }

    #[test]
    fn finds_where_the_quoted_message_starts() {
        let cases = [
            ("Tak.\n\nW dniu 7.12.2026 o 10:00, Jan pisze:\n> Czy tak?\n>\n> Jan\n", "Tak."),
            ("Tak.\n\nOn Mon, 7 Dec 2026 at 10:00, Jan Kowalski\n<jan@example.com> wrote:\n\n> Czy?\n", "Tak."),
            ("Tak.\n\n-----Original Message-----\nFrom: Jan\n\nCzy?", "Tak."),
            ("Odpowiadam niżej.\n> Pytanie?\nOdpowiedź.", "Odpowiadam niżej.\n> Pytanie?\nOdpowiedź."),
            ("> sam cytat", "> sam cytat"),
            ("Bez cytatu.", "Bez cytatu."),
        ];
        for (text, own) in cases {
            let (shown, quote) = split_quote(text);
            assert_eq!(shown, own);
            assert!(quote.is_empty() || text.ends_with(quote));
        }
    }

    #[test]
    fn text_becomes_html_with_links_and_quotes() {
        assert_eq!(from_text("a < b\nc"), "a &lt; b<br>c");
        assert_eq!(from_text("tak\n> nie\n>> może\ndobrze"), "tak<blockquote type=\"cite\">nie<blockquote type=\"cite\">może</blockquote></blockquote>dobrze");
        assert_eq!(from_text("  wcięcie   tu"), "&nbsp; wcięcie&nbsp;&nbsp; tu");
    }

    #[test]
    fn links_end_where_the_sentence_goes_on() {
        let html = linked("Zobacz https://pl.wikipedia.org/wiki/Mail_(protokół), www.example.com. albo (https://a.pl/x?y=1&z=2) i jan@example.com!");
        assert!(html.contains(r#"<a href="https://pl.wikipedia.org/wiki/Mail_(protokół)">"#), "{html}");
        assert!(html.contains(r#"<a href="http://www.example.com">www.example.com</a>. albo (<a href="https://a.pl/x?y=1&amp;z=2">"#), "{html}");
        assert!(html.contains(r#"<a href="mailto:jan@example.com">jan@example.com</a>!"#), "{html}");
        assert_eq!(linked("user@localhost @ me"), "user@localhost @ me");
    }
}
