//! What a web page says about itself: its title, a line or two and a picture, for the card under a link in a message.

use std::borrow::Cow;

use mail_parser::decoders::charsets::charset_decoder;
use url::Url;

use crate::error::Result;
use crate::{html, http};

/// The most of a page that is read. What is looked for stands in its head, which scripts make long on some sites.
const MOST: usize = 1 << 20;
const TITLE: usize = 200;
const TEXT: usize = 300;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct About {
    pub title: String,
    pub text: String,
    /// The name of the site, or its host.
    pub site: String,
    /// Where its picture is.
    pub picture: Option<String>,
}

/// Asks the page at `address`. None when it is no page, or one that does not even say its title.
pub fn read(address: &str) -> Result<Option<About>> {
    // Nothing of what is looked for comes after the head, and a picture is its own.
    let enough = |kind: &str, bytes: &[u8]| !is_page(kind) || bytes.windows(6).any(|part| part.eq_ignore_ascii_case(b"</head"));
    let (found, kind, bytes) = http::beginning(address, MOST, enough)?;
    if kind.trim_start().to_ascii_lowercase().starts_with("image/") {
        let path = Url::parse(&found).ok().and_then(|url| url.path_segments().and_then(|mut parts| parts.next_back().map(str::to_string))).unwrap_or_default();
        let name = percent_encoding::percent_decode_str(&path).decode_utf8_lossy().into_owned();
        let site = host(&found);
        return Ok(Some(About { title: if name.is_empty() { site.clone() } else { name }, text: String::new(), site, picture: Some(found) }));
    }
    Ok(is_page(&kind).then(|| about(&decoded(&bytes, &kind), &found)).filter(|about| !about.title.is_empty()))
}

/// Whether a server calls what it sends a page; one that does not say so at all sends one most of the time.
fn is_page(kind: &str) -> bool {
    let kind = kind.split(';').next().unwrap_or_default().trim().to_ascii_lowercase();
    matches!(kind.as_str(), "" | "text/html" | "application/xhtml+xml")
}

/// The host of an address as people read it: `example.org` for `https://www.example.org/a?b`.
pub fn host(address: &str) -> String {
    let rest = address.split_once("://").map_or(address, |(_, rest)| rest);
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host = host.rsplit('@').next().unwrap_or_default().to_lowercase();
    host.strip_prefix("www.").map_or(host.clone(), str::to_string)
}

/// A page in the charset its server names, or else the one it names itself.
fn decoded<'a>(bytes: &'a [u8], kind: &str) -> Cow<'a, str> {
    let named = |text: &str| {
        let lower = text.to_ascii_lowercase();
        let name = lower.split_once("charset")?.1.trim_start().strip_prefix('=')?.trim_start_matches([' ', '"', '\'']).to_string();
        Some(name.split(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ':'))).next()?.to_string())
    };
    let charset = named(kind).or_else(|| named(&String::from_utf8_lossy(&bytes[..bytes.len().min(2048)]))).unwrap_or_default();
    match charset_decoder(charset.as_bytes()) {
        Some(decode) => decode(bytes).into(),
        None => String::from_utf8_lossy(bytes),
    }
}

fn about(page: &str, address: &str) -> About {
    let mut title = None;
    let mut said: Vec<(String, String)> = Vec::new();
    let mut base = Url::parse(address).ok();
    let mut rest = page;
    while let Some(at) = rest.find('<') {
        rest = &rest[at..];
        if let Some(comment) = rest.strip_prefix("<!--") {
            rest = comment.split_once("-->").map_or("", |(_, rest)| rest);
            continue;
        }
        let Some(end) = tag_end(rest) else { break };
        let tag = &rest[1..end];
        rest = &rest[end + 1..];
        let (name, attributes) = tag.split_at(tag.find(|c: char| c.is_whitespace() || c == '/').unwrap_or(tag.len()));
        let name = name.to_ascii_lowercase();
        let attribute = |wanted: &str| html::raw_attributes(attributes).into_iter().find(|(name, _)| name == wanted).map(|(_, value)| words(value));
        match name.as_str() {
            "meta" => {
                if let (Some(name), Some(value)) = (attribute("property").or_else(|| attribute("name")), attribute("content").filter(|value| !value.is_empty())) {
                    said.push((name.to_ascii_lowercase(), value));
                }
            }
            "link" => {
                let kinds = attribute("rel").unwrap_or_default().to_ascii_lowercase();
                if let (Some(kind), Some(address)) = (kinds.split_whitespace().find(|kind| matches!(*kind, "image_src" | "apple-touch-icon" | "apple-touch-icon-precomposed")), attribute("href")) {
                    said.push((kind.to_string(), address));
                }
            }
            "base" => base = attribute("href").and_then(|href| base.as_ref()?.join(&href).ok()).or(base),
            // A drawing in the page has titles of its own.
            "title" | "script" | "style" | "svg" | "template" => {
                let end = after(rest, &name);
                if name == "title" && title.is_none() {
                    title = Some(words(&rest[..end])).filter(|title| !title.is_empty());
                }
                rest = &rest[end..];
            }
            _ => {}
        }
    }
    let first = |names: &[&str]| names.iter().find_map(|name| said.iter().find(|(own, _)| own == name)).map(|(_, value)| value.clone());
    let picture = first(&["og:image:secure_url", "og:image", "og:image:url", "twitter:image", "twitter:image:src", "image_src", "apple-touch-icon", "apple-touch-icon-precomposed"]);
    About {
        title: short(first(&["og:title", "twitter:title"]).or(title).unwrap_or_default(), TITLE),
        text: short(first(&["og:description", "twitter:description", "description"]).unwrap_or_default(), TEXT),
        site: short(first(&["og:site_name"]).unwrap_or_else(|| host(address)), TITLE),
        picture: picture.and_then(|picture| base?.join(&picture).ok()).filter(|url| matches!(url.scheme(), "http" | "https")).map(String::from),
    }
}

/// Where the tag that opens `text` ends, whatever stands in its quotes.
fn tag_end(text: &str) -> Option<usize> {
    let mut quote = None;
    for (at, c) in text.char_indices() {
        match (quote, c) {
            (None, '>') => return Some(at),
            (None, '"' | '\'') => quote = Some(c),
            (Some(open), c) if open == c => quote = None,
            _ => {}
        }
    }
    None
}

/// Where `</name` stands, or the end when nobody closed it.
fn after(text: &str, name: &str) -> usize {
    text.match_indices("</").map(|(at, _)| at).find(|at| text.get(at + 2..at + 2 + name.len()).is_some_and(|own| own.eq_ignore_ascii_case(name))).unwrap_or(text.len())
}

/// Text out of HTML on one line, with its `&…;` read.
fn words(html: &str) -> String {
    // What looks like a tag here is only text.
    let text = mail_parser::decoders::html::html_to_text(&html.replace('<', "&lt;").replace('>', "&gt;"));
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// No more than `most` letters, cut between two words.
fn short(text: String, most: usize) -> String {
    let Some((end, next)) = text.char_indices().nth(most) else { return text };
    let cut = text[..end + next.len_utf8()].rfind(' ').filter(|at| *at > end / 2).unwrap_or(end);
    format!("{}…", text[..cut].trim_end_matches([' ', ',', ';', ':', '-', '–']))
}

#[cfg(test)]
mod tests {
    use std::io::{Read as _, Write as _};
    use std::net::TcpListener;

    use super::*;

    #[test]
    fn a_page_is_known_by_what_it_says_of_itself() {
        let page = r#"<!DOCTYPE html><html><head>
            <!-- <meta property="og:title" content="Old"> -->
            <script>var a = "<title>No</title>";</script>
            <title>Długi
              tytuł &mdash; Example</title>
            <meta name=description content='Opis &quot;strony&quot;'>
            <meta property="og:title" content="Tytu&#322; &amp; <b>reszta</b>" />
            <META PROPERTY="og:image" CONTENT="/zdjecia/a.jpg?w=1&amp;h=2"><meta property="og:site_name" content="Example">
            </head><body><svg><title>Rysunek</title></svg>"#;
        assert_eq!(
            about(page, "https://www.example.org/a/b"),
            About { title: "Tytuł & <b>reszta</b>".into(), text: "Opis \"strony\"".into(), site: "Example".into(), picture: Some("https://www.example.org/zdjecia/a.jpg?w=1&h=2".into()) }
        );
        // Without any of the names made for it, its title and its icon say what they can.
        let plain = "<title>Długi\n tytuł &mdash; Example</title><link rel='apple-touch-icon' href=ikona.png>";
        let read = about(plain, "http://www.example.org/a/b");
        assert_eq!((read.title.as_str(), read.site.as_str(), read.picture.as_deref()), ("Długi tytuł — Example", "example.org", Some("http://www.example.org/a/ikona.png")));
        assert_eq!(about("<p>nothing", "https://example.org").title, "");
        assert_eq!(about("<title", "x").picture, None);
    }

    #[test]
    fn long_words_are_cut_between_two_of_them() {
        assert_eq!(short("jeden dwa trzy".into(), 9), "jeden dwa…");
        assert_eq!(short("jeden, dwa".into(), 7), "jeden…");
        assert_eq!(short("żółć".into(), 4), "żółć");
        assert_eq!(short("żółćżółć".into(), 4), "żółć…");
    }

    /// A server that gives one answer after another.
    fn serve(answers: Vec<Vec<u8>>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for answer in answers {
                let (mut stream, _) = listener.accept().unwrap();
                let mut asked = [0; 4096];
                let _ = stream.read(&mut asked);
                let _ = stream.write_all(&answer);
            }
        });
        address
    }

    fn answer(head: &str, body: &[u8]) -> Vec<u8> {
        [format!("HTTP/1.1 {head}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).as_bytes(), body].concat()
    }

    #[test]
    fn a_page_is_read_where_it_moved_to_and_in_its_own_letters() {
        let page = b"<html><head><meta charset=\"iso-8859-2\"><title>Za\xbf\xf3\xb3\xe6</title><meta property=og:image content=\"b.png\"></head>";
        let address = serve(vec![answer("302 Found\r\nLocation: /dalej/strona", b""), answer("200 OK\r\nContent-Type: text/html", page)]);
        let read = read(&format!("{address}/a")).unwrap().unwrap();
        assert_eq!(read.title, "Zażółć");
        assert_eq!(read.picture, Some(format!("{address}/dalej/b.png")));
        assert!(read.site.starts_with("127.0.0.1"));
    }

    #[test]
    fn a_picture_shows_itself_and_other_files_say_nothing() {
        let address = serve(vec![answer("200 OK\r\nContent-Type: image/png", b"png"), answer("200 OK\r\nContent-Type: application/pdf", b"pdf"), answer("404 Not Found", b"")]);
        let picture = read(&format!("{address}/a/nowy%20plan.png")).unwrap().unwrap();
        assert_eq!((picture.title.as_str(), picture.picture), ("nowy plan.png", Some(format!("{address}/a/nowy%20plan.png"))));
        assert_eq!(read(&format!("{address}/plan.pdf")).unwrap(), None);
        assert!(read(&address).is_err());
    }
}
