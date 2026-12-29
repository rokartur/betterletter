//! What is inside a message: its headers, the text to show, and its attachments. Decoding of characters and names is
//! mail-parser's.

use mail_parser::{HeaderName, MessageParser, MessagePart, PartKind};
use serde::{Deserialize, Serialize};

use crate::address::Address;
use crate::html;
use crate::imap::structure::Part;
use crate::model::Priority;

/// The header fields the engine fetches for every message.
pub const FIELDS: &str = "DATE SUBJECT FROM SENDER REPLY-TO TO CC BCC MESSAGE-ID IN-REPLY-TO REFERENCES LIST-UNSUBSCRIBE LIST-UNSUBSCRIBE-POST X-MICROSOFT-ORIGINAL-MESSAGE-ID \
LIST-ID PRECEDENCE AUTO-SUBMITTED X-PRIORITY IMPORTANCE X-SPAM-FLAG X-SPAM-STATUS X-SPAM";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Headers {
    /// Without angle brackets; empty when the message has none.
    pub message_id: String,
    /// The Message-ID the sender gave, when Outlook.com put its own in its place.
    pub original_id: Option<String>,
    pub in_reply_to: Vec<String>,
    pub references: Vec<String>,
    pub subject: String,
    pub from: Address,
    pub reply_to: Vec<Address>,
    pub to: Vec<Address>,
    pub cc: Vec<Address>,
    pub bcc: Vec<Address>,
    pub date: Option<i64>,
    pub unsubscribe: Option<Unsubscribe>,
    /// The name of the mailing list, without angle brackets.
    pub list: String,
    /// Sent to many at once.
    pub bulk: bool,
    /// A machine wrote it, so no machine should answer.
    pub automatic: bool,
    pub priority: Priority,
    /// What the provider's own junk filter thinks, when it says so.
    pub spam: Option<bool>,
}

/// How to leave the list a message came from (RFC 2369 and 8058).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Unsubscribe {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mailto: Option<String>,
    /// A POST to `url` is enough; no page has to be opened.
    #[serde(default)]
    pub one_click: bool,
}

/// Reads a header block, alone or with the body behind it.
pub fn headers(bytes: &[u8]) -> Headers {
    let Some(message) = MessageParser::new().parse_headers(bytes) else { return Headers::default() };
    let addresses = |list: Option<mail_parser::AddressList<'_>>| list.map(|list| list.mailboxes().filter_map(mailbox).collect::<Vec<_>>()).unwrap_or_default();
    let ids = |list: Option<mail_parser::TextList<'_>>| list.map(|list| list.iter().map(str::to_string).collect::<Vec<_>>()).unwrap_or_default();
    let raw = |name: &'static str| message.headers().get(HeaderName::from(name)).map(|header| String::from_utf8_lossy(header.raw_value()).replace(['\r', '\n', '\t'], " ").trim().to_string());
    let from = addresses(message.from()).into_iter().next().or_else(|| addresses(message.sender()).into_iter().next());
    let unsubscribe = raw("List-Unsubscribe").map(|value| {
        let targets: Vec<&str> = value.split('<').skip(1).filter_map(|rest| rest.split('>').next()).map(str::trim).collect();
        let find = |start: &str| targets.iter().find(|target| target.to_ascii_lowercase().starts_with(start)).map(|target| target.replace(' ', ""));
        let url = find("https:").or_else(|| find("http:"));
        let one_click = url.as_ref().is_some_and(|url| url.starts_with("https:")) && raw("List-Unsubscribe-Post").is_some_and(|post| post.eq_ignore_ascii_case("List-Unsubscribe=One-Click"));
        Unsubscribe { url, mailto: find("mailto:"), one_click }
    });
    let word = |name: &'static str| raw(name).map(|value| value.trim().to_ascii_lowercase());
    let precedence = word("Precedence").unwrap_or_default();
    let automatic = word("Auto-Submitted").is_some_and(|value| !value.starts_with("no"));
    let urgency = word("X-Priority").and_then(|value| value.chars().next()).and_then(|first| first.to_digit(10));
    let priority = match (urgency, word("Importance").as_deref()) {
        (Some(1 | 2), _) | (_, Some("high")) => Priority::High,
        (Some(4 | 5), _) | (_, Some("low")) => Priority::Low,
        _ => Priority::Normal,
    };
    let verdict = |value: String| value.starts_with("yes") || value.starts_with("true");
    Headers {
        list: raw("List-Id").map(|value| value.rsplit_once('<').map_or(value.clone(), |(_, id)| id.trim_end_matches(['>', ' ']).to_string())).unwrap_or_default(),
        bulk: matches!(precedence.as_str(), "bulk" | "list" | "junk"),
        automatic,
        priority,
        spam: word("X-Spam-Flag").or_else(|| word("X-Spam-Status")).or_else(|| word("X-Spam")).map(verdict),
        message_id: message.message_id().unwrap_or_default().trim().to_string(),
        original_id: raw("X-Microsoft-Original-Message-ID").map(|id| id.trim_matches(['<', '>', ' ']).to_string()).filter(|id| !id.is_empty()),
        in_reply_to: ids(message.in_reply_to()),
        references: ids(message.references()),
        subject: message.subject().map(one_line).unwrap_or_default(),
        from: from.unwrap_or_default(),
        reply_to: addresses(message.reply_to()),
        to: addresses(message.to()),
        cc: addresses(message.cc()),
        bcc: addresses(message.bcc()),
        // A date from a broken clock in 1970 or 2090 stays; the list sorts by arrival when the two are far apart.
        date: message.date().filter(|date| date.is_valid()).map(|date| date.to_timestamp()),
        unsubscribe: unsubscribe.filter(|unsubscribe| unsubscribe.url.is_some() || unsubscribe.mailto.is_some()),
    }
}

/// The value of the first header called `name` in a header block, on one line and with its encoded words read.
pub fn header(block: &str, name: &str) -> Option<String> {
    let mut lines = block.lines().skip_while(|line| !line.split_once(':').is_some_and(|(own, _)| own.trim_end().eq_ignore_ascii_case(name)));
    let mut value = lines.next()?.split_once(':')?.1.trim().to_string();
    for line in lines.take_while(|line| line.starts_with([' ', '\t'])) {
        value.push(' ');
        value += line.trim();
    }
    if !value.contains("=?") {
        return Some(value);
    }
    // Any header reads like a subject.
    Some(headers(format!("Subject: {value}\r\n\r\n").as_bytes()).subject)
}

fn mailbox(mailbox: mail_parser::Mailbox<'_>) -> Option<Address> {
    let (name, email) = (one_line(mailbox.name().unwrap_or_default()), mailbox.address().unwrap_or_default().trim().to_string());
    // `undisclosed-recipients:;` is a group with nobody in it.
    (!name.is_empty() || !email.is_empty()).then(|| {
        // A name that only repeats the address says nothing.
        let name = if name.trim_matches(['\'', '"']).eq_ignore_ascii_case(&email) { String::new() } else { name.trim_matches('\'').to_string() };
        Address { name, email }
    })
}

/// Header text on one line: folding, tabs and stray control characters become spaces.
fn one_line(text: &str) -> String {
    text.split(|c: char| c.is_whitespace() || c.is_control()).filter(|word| !word.is_empty()).collect::<Vec<_>>().join(" ")
}

/// A file in a message.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attachment {
    pub section: String,
    pub name: String,
    pub mime: String,
    /// In bytes as decoded, estimated from the encoded size until the file is here.
    pub size: u64,
    pub encoding: String,
    pub cid: Option<String>,
    /// Shown inside the text, so not listed under it.
    pub inline: bool,
}

/// Which parts of a message are read and which are files.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Layout {
    /// The parts that make up the text, in order.
    pub text: Vec<Part>,
    pub attachments: Vec<Attachment>,
}

pub fn layout(root: &Part) -> Layout {
    let mut layout = Layout::default();
    place(root, false, &mut layout);
    // Without HTML that names it, an inline image has nowhere to show but among the files.
    if !layout.text.iter().any(|part| part.mime == "text/html") {
        layout.attachments.iter_mut().for_each(|attachment| attachment.inline = false);
    }
    layout
}

fn place(part: &Part, related: bool, layout: &mut Layout) {
    match part.mime.as_str() {
        "multipart/alternative" => {
            // The last alternative is the richest; the first of the kinds a reader shows wins, HTML before text.
            let shows = |part: &Part, mime: &str| part.leaves().iter().any(|leaf| leaf.mime == mime && leaf.disposition.as_deref() != Some("attachment"));
            let chosen = part.children.iter().rposition(|child| shows(child, "text/html")).or_else(|| part.children.iter().rposition(|child| shows(child, "text/plain")));
            for (at, child) in part.children.iter().enumerate() {
                if Some(at) == chosen {
                    place(child, related, layout);
                } else if chosen.is_none() || child.leaves().iter().any(|leaf| !leaf.mime.starts_with("text/") || leaf.mime == "text/calendar") {
                    // Apple Mail puts the files of a rich alternative beside the text; an invitation is an alternative too.
                    child
                        .leaves()
                        .into_iter()
                        .filter(|leaf| !matches!(leaf.mime.as_str(), "text/plain" | "text/html" | "text/watch-html" | "text/x-amp-html" | "text/enriched"))
                        .for_each(|leaf| layout.attachments.push(attachment(leaf, related)));
                }
            }
        }
        "multipart/related" => part.children.iter().enumerate().for_each(|(at, child)| place(child, at > 0 || related, layout)),
        "multipart/signed" => {
            part.children
                .iter()
                .filter(|child| !matches!(child.mime.as_str(), "application/pgp-signature" | "application/pkcs7-signature" | "application/x-pkcs7-signature"))
                .for_each(|child| place(child, related, layout));
        }
        _ if part.is_multipart() => part.children.iter().for_each(|child| place(child, false, layout)),
        "text/plain" | "text/html" if part.disposition.as_deref() != Some("attachment") && (!related || !named(part)) => layout.text.push(part.clone()),
        // A signature the way old clients attach it says nothing to a reader.
        "application/pgp-signature" => {}
        _ => layout.attachments.push(attachment(part, related)),
    }
}

/// Whether the part has a file name: an inline text file is still a file when it is named and stands among others.
fn named(part: &Part) -> bool {
    part.params.iter().chain(&part.disposition_params).any(|(name, _)| name.starts_with("name") || name.starts_with("filename"))
}

fn attachment(part: &Part, related: bool) -> Attachment {
    let image = part.mime.starts_with("image/");
    let inline = part.id.is_some() && image && (related || part.disposition.as_deref() == Some("inline"));
    let size = if part.encoding == "base64" { part.size / 4 * 3 } else { part.size };
    Attachment { section: part.section.clone(), name: file_name(part), mime: part.mime.clone(), size, encoding: part.encoding.clone(), cid: part.id.clone(), inline }
}

/// The attachment's own name made safe for a disk, or one made from its type.
fn file_name(part: &Part) -> String {
    let header = part.header() + "\r\n";
    let own = MessageParser::new()
        .parse(header.as_bytes())
        .and_then(|message| message.attachment_name().map(str::to_string))
        .or_else(|| part.subject.as_ref().map(|subject| format!("{}.eml", headers(format!("Subject: {subject}\r\n\r\n").as_bytes()).subject)));
    let own = own.map(|name| safe_name(&name)).filter(|name| !name.is_empty() && name != ".eml");
    own.unwrap_or_else(|| {
        let extension = match part.mime.as_str() {
            "text/calendar" => return "invite.ics".into(),
            "message/rfc822" => "eml",
            "text/plain" => "txt",
            "image/jpeg" => "jpg",
            "image/svg+xml" => "svg",
            "application/pkcs7-mime" | "application/x-pkcs7-mime" => "p7m",
            "message/delivery-status" => return "delivery-status.txt".into(),
            mime => mime.rsplit('/').next().filter(|subtype| subtype.len() <= 5 && subtype.chars().all(|c| c.is_ascii_alphanumeric())).unwrap_or("bin"),
        };
        format!("{}.{extension}", if part.mime.starts_with("image/") { "image" } else { "attachment" })
    })
}

/// A name that stays in its folder on every system: no separators, no control or invisible direction marks, not hidden.
pub fn safe_name(name: &str) -> String {
    let name: String = name
        .chars()
        .map(|c| if matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') { '_' } else { c })
        .filter(|c| !c.is_control() && !matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
        .collect();
    let name = name.trim().trim_start_matches('.').trim_end_matches(['.', ' ']);
    if name.len() <= 200 {
        return name.to_string();
    }
    // Long names lose their middle, never the extension.
    let (stem, extension) = name.rsplit_once('.').filter(|(_, extension)| extension.len() <= 10).unwrap_or((name, ""));
    let mut cut = 180.min(stem.len());
    while !stem.is_char_boundary(cut) {
        cut -= 1;
    }
    if extension.is_empty() { stem[..cut].to_string() } else { format!("{}.{extension}", &stem[..cut]) }
}

/// The text of a part, from the bytes the server sent for its section.
pub fn text(part: &Part, bytes: &[u8]) -> String {
    // Mail that names no charset, or claims to be ASCII, is UTF-8 far more often than anything else.
    let unnamed = part.param("charset").is_none_or(|charset| matches!(charset.to_ascii_lowercase().as_str(), "" | "us-ascii" | "ascii" | "ansi_x3.4-1968" | "unknown-8bit" | "x-unknown" | "default"));
    let utf8 = unnamed.then(|| String::from_utf8(decode(&part.encoding, bytes)).ok()).flatten();
    let text = utf8.unwrap_or_else(|| {
        let mut raw = part.header().into_bytes();
        raw.extend(b"\r\n");
        raw.extend(bytes);
        MessageParser::new().parse(&raw).and_then(|message| message.root_part().text().map(|text| text.into_owned())).unwrap_or_else(|| String::from_utf8_lossy(bytes).into_owned())
    });
    let text = text.trim_start_matches('\u{feff}').replace("\r\n", "\n").replace('\r', "\n");
    if part.mime == "text/plain" && part.param("format").is_some_and(|format| format.eq_ignore_ascii_case("flowed")) {
        return unflow(&text, part.param("delsp").is_some_and(|delsp| delsp.eq_ignore_ascii_case("yes")));
    }
    text
}

/// Joins the soft line breaks of `format=flowed` (RFC 3676).
fn unflow(text: &str, delete_space: bool) -> String {
    let mut lines: Vec<String> = Vec::new();
    // The quote depth of a line that goes on in the next one.
    let mut open: Option<usize> = None;
    for line in text.lines() {
        let depth = line.bytes().take_while(|byte| *byte == b'>').count();
        let content = line[depth..].strip_prefix(' ').unwrap_or(&line[depth..]);
        let soft = content.ends_with(' ') && content != "-- ";
        let content = if soft && delete_space { &content[..content.len() - 1] } else { content };
        match lines.last_mut().filter(|_| open == Some(depth) && content != "-- ") {
            Some(last) => last.push_str(content),
            None => lines.push(if depth > 0 { format!("{} {content}", ">".repeat(depth)) } else { content.to_string() }),
        }
        open = soft.then_some(depth);
    }
    lines.iter().map(|line| line.trim_end()).collect::<Vec<_>>().join("\n")
}

/// The bytes of a file, from what the server sent for its section.
pub fn decode(encoding: &str, bytes: &[u8]) -> Vec<u8> {
    let encoding = match encoding.to_ascii_lowercase().as_str() {
        "base64" => mail_parser::Encoding::Base64,
        "quoted-printable" => mail_parser::Encoding::QuotedPrintable,
        _ => return bytes.to_vec(),
    };
    encoding.decode(bytes).into_owned()
}

/// What a reader shows of a message.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Body {
    /// None when the message is plain text.
    pub html: Option<String>,
    /// The words of the message, whichever way they came.
    pub text: String,
}

/// Puts the text parts of a message together; `get` answers the bytes of a section.
pub fn body(layout: &Layout, mut get: impl FnMut(&str) -> Option<Vec<u8>>) -> Body {
    let parts: Vec<(bool, String)> = layout.text.iter().filter_map(|part| Some((part.mime == "text/html", text(part, &get(&part.section)?)))).filter(|(_, text)| !text.trim().is_empty()).collect();
    if !parts.iter().any(|(html, _)| *html) {
        return Body { html: None, text: parts.into_iter().map(|(_, text)| text.trim_end().to_string()).collect::<Vec<_>>().join("\n\n") };
    }
    // Mailing lists add their footer as a text part behind an HTML one: a paragraph of its own.
    let paragraph = |text: &str| {
        let text = html::from_text(text);
        if text.contains("<blockquote") { format!("<div>{text}</div>") } else { format!("<p>{text}</p>") }
    };
    let whole = parts.iter().map(|(is_html, text)| if *is_html { text.clone() } else { paragraph(text) }).collect::<Vec<_>>().join("\n");
    Body { text: html::to_text(&whole), html: Some(whole) }
}

/// A whole message in memory: a file someone attached, a draft, or one from a server whose structure made no sense.
pub struct Whole {
    message: mail_parser::Message<'static>,
    pub structure: Part,
}

impl Whole {
    pub fn parse(raw: Vec<u8>) -> Option<Whole> {
        let message = MessageParser::new().parse_owned(raw)?;
        let root = part(&message.root().root_part(), "");
        // A message without a Content-Type is text.
        let structure = if root.mime.is_empty() { Part { mime: "text/plain".into(), ..root } } else { root };
        Some(Whole { message, structure })
    }

    pub fn headers(&self) -> Headers {
        headers(self.message.raw())
    }

    fn find(&self, section: &str) -> Option<MessagePart<'_>> {
        let mut part = self.message.root().root_part();
        if part.is_multipart() {
            for number in section.split('.') {
                part = part.children().nth(number.parse::<usize>().ok()?.checked_sub(1)?)?;
            }
        }
        Some(part)
    }

    /// The still encoded bytes of a section, as IMAP would send them.
    pub fn section(&self, section: &str) -> Option<Vec<u8>> {
        Some(self.find(section)?.raw_body().to_vec())
    }

    /// The message with `note` in the place of each file, the name of the file for `{name}`; everything else stays as it
    /// was, byte for byte. None when there is no file or nothing but one.
    pub fn without_files(&self, note: &str) -> Option<Vec<u8>> {
        let raw = self.message.raw();
        if !self.structure.is_multipart() {
            return None;
        }
        let mut places: Vec<(usize, usize, String)> = layout(&self.structure)
            .attachments
            .iter()
            .filter(|file| !file.inline)
            .filter_map(|file| self.find(&file.section).map(|part| (part.offset_header() as usize, part.offset_end() as usize, note.replace("{name}", &file.name))))
            .collect();
        places.sort_unstable();
        let mut bare = Vec::with_capacity(raw.len() / 4);
        let mut from = 0;
        for (start, end, note) in &places {
            bare.extend(raw.get(from..*start)?);
            let note = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, note);
            bare.extend(format!("Content-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: base64\r\n\r\n{note}").into_bytes());
            from = *end;
        }
        bare.extend(raw.get(from..)?);
        (!places.is_empty()).then_some(bare)
    }

    pub fn body(&self) -> Body {
        body(&layout(&self.structure), |section| self.section(section))
    }

    /// The files with their contents.
    pub fn attachments(&self) -> Vec<(Attachment, Vec<u8>)> {
        let found = layout(&self.structure).attachments;
        found
            .into_iter()
            .map(|mut attachment| {
                let bytes = decode(&attachment.encoding, &self.section(&attachment.section).unwrap_or_default());
                attachment.size = bytes.len() as u64;
                (attachment, bytes)
            })
            .collect()
    }
}

/// mail-parser's part as BODYSTRUCTURE would describe it.
fn part(parsed: &MessagePart<'_>, section: &str) -> Part {
    let mut mime = parsed.content_type().map(|own| format!("{}/{}", own.ctype(), own.subtype().unwrap_or("plain")).to_ascii_lowercase()).unwrap_or_default();
    if mime.is_empty() || !mime.starts_with("multipart/") && parsed.is_multipart() {
        mime = match parsed.kind() {
            PartKind::Multipart => "multipart/mixed".into(),
            PartKind::Html => "text/html".into(),
            PartKind::Message(_) => "message/rfc822".into(),
            _ => "text/plain".into(),
        };
    }
    let attributes =
        |own: Option<mail_parser::ContentType<'_>>| own.map(|own| own.attributes().map(|(name, value)| (name.to_ascii_lowercase(), value.to_string())).collect::<Vec<_>>()).unwrap_or_default();
    let children: Vec<Part> = parsed.children().enumerate().map(|(at, child)| part(&child, &if section.is_empty() { (at + 1).to_string() } else { format!("{section}.{}", at + 1) })).collect();
    let multipart = parsed.is_multipart();
    Part {
        section: if section.is_empty() && !multipart { "1".into() } else { section.into() },
        mime,
        params: attributes(parsed.content_type()),
        id: parsed.content_id().map(|id| id.trim_matches(['<', '>']).to_string()),
        encoding: match parsed.encoding() {
            mail_parser::Encoding::Base64 => "base64".into(),
            mail_parser::Encoding::QuotedPrintable => "quoted-printable".into(),
            _ => String::new(),
        },
        size: if multipart { 0 } else { parsed.raw_body().len() as u64 },
        disposition: parsed.content_disposition().map(|own| own.ctype().to_ascii_lowercase()),
        disposition_params: attributes(parsed.content_disposition()),
        subject: parsed.nested().and_then(|nested| nested.headers().subject()).map(str::to_string),
        children,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::imap::parse::values;
    use crate::imap::structure;

    fn structure(text: &str) -> Part {
        structure::parse(&values(text.as_bytes())[0]).unwrap()
    }

    fn sections(layout: &Layout) -> (Vec<&str>, Vec<(&str, &str, bool)>) {
        (layout.text.iter().map(|part| part.section.as_str()).collect(), layout.attachments.iter().map(|file| (file.section.as_str(), file.name.as_str(), file.inline)).collect())
    }

    #[test]
    fn reads_the_headers_a_list_and_a_reply_need() {
        let headers = headers(
            b"Date: Mon, 7 Dec 2026 10:00:00 +0100\r\nFrom: =?UTF-8?B?xbt1a293c2tpLCBKYW4=?= <jan@example.com>\r\nTo: \"Anna Nowak\" <anna@example.com>, Zesp=?ISO-8859-2?Q?=F3=B3?= <team@example.com>\r\nCc: undisclosed-recipients:;\r\nSubject: =?windows-1250?Q?Zam=F3wienie_=B9?=\r\n =?windows-1250?Q?_nr_5?=\r\nMessage-ID: <a@example.com>\r\nIn-Reply-To: <b@example.com>\r\nReferences: <c@example.com>\r\n <b@example.com>\r\nList-Unsubscribe: <mailto:off@list.example>,\r\n <https://list.example/off?u=1>\r\nList-Unsubscribe-Post: List-Unsubscribe=One-Click\r\n\r\n",
        );
        assert_eq!(headers.from, Address::new("Żukowski, Jan", "jan@example.com"));
        assert_eq!(headers.to[0], Address::new("Anna Nowak", "anna@example.com"));
        assert_eq!(headers.to.len(), 2);
        assert!(headers.cc.is_empty());
        assert_eq!(headers.subject, "Zamówienie ą nr 5");
        assert_eq!((headers.message_id.as_str(), headers.in_reply_to.as_slice()), ("a@example.com", ["b@example.com".to_string()].as_slice()));
        assert_eq!(headers.references, ["c@example.com", "b@example.com"]);
        assert_eq!(headers.date, Some(1_796_634_000));
        assert_eq!(headers.unsubscribe, Some(Unsubscribe { url: Some("https://list.example/off?u=1".into()), mailto: Some("mailto:off@list.example".into()), one_click: true }));
    }

    #[test]
    fn a_message_goes_on_without_its_files() {
        let raw = "Subject: x\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"b\"\r\n\r\n--b\r\nContent-Type: text/plain\r\n\r\nCzesc\r\n--b\r\nContent-Type: application/pdf; name=\"plan.pdf\"\r\nContent-Disposition: attachment; filename=\"plan.pdf\"\r\nContent-Transfer-Encoding: base64\r\n\r\nJVBERi0=\r\n--b--\r\n";
        let whole = Whole::parse(raw.as_bytes().to_vec()).unwrap();
        let bare = whole.without_files("[{name} usunięty]").unwrap();
        let bare = Whole::parse(bare).unwrap();
        assert!(bare.attachments().is_empty());
        assert_eq!(bare.body().text, "Czesc\n\n[plan.pdf usunięty]");
        assert_eq!(bare.headers().subject, "x");
        assert!(bare.without_files("x").is_none());
        assert!(Whole::parse(b"Content-Type: application/pdf\r\n\r\nx".to_vec()).unwrap().without_files("x").is_none());
    }

    #[test]
    fn reads_what_rules_and_categories_ask_for() {
        let own =
            headers(b"From: a@example.com\r\nList-Id: Rust users <users.rust.example>\r\nPrecedence: list\r\nAuto-Submitted: auto-generated\r\nX-Priority: 1 (Highest)\r\nX-Spam-Flag: YES\r\n\r\n");
        assert_eq!((own.list.as_str(), own.bulk, own.automatic, own.priority, own.spam), ("users.rust.example", true, true, Priority::High, Some(true)));
        let own = headers(b"From: a@example.com\r\nImportance: Low\r\nAuto-Submitted: no\r\nX-Spam-Status: No, score=-2\r\n\r\n");
        assert_eq!((own.bulk, own.automatic, own.priority, own.spam), (false, false, Priority::Low, Some(false)));
        let block = "Subject: x\r\nX-Long: one\r\n two\r\nX-Coded: =?utf-8?Q?=C5=9Aroda?=\r\n";
        assert_eq!(header(block, "x-long").as_deref(), Some("one two"));
        assert_eq!(header(block, "X-Coded").as_deref(), Some("Środa"));
        assert_eq!(header(block, "X-None"), None);
    }

    #[test]
    fn headers_in_raw_utf8_and_empty_ones_read_too() {
        let raw = headers("From: Józef <j@example.com>\r\nSubject: Zażółć gęślą\r\n\r\n".as_bytes());
        assert_eq!((raw.from.name.as_str(), raw.subject.as_str()), ("Józef", "Zażółć gęślą"));
        assert_eq!(headers(b""), Headers::default());
        assert_eq!(headers(b"From: jan@example.com\r\n\r\n").from.email, "jan@example.com");
        // The name some clients write is the address again.
        assert_eq!(headers(b"From: 'jan@example.com' <jan@example.com>\r\n\r\n").from.name, "");
    }

    #[test]
    fn a_newsletter_shows_its_html_and_hides_its_logo() {
        let layout = layout(&structure(
            r#"((("text" "plain" ("charset" "utf-8") NIL NIL "7bit" 1 1)("text" "html" ("charset" "utf-8") NIL NIL "7bit" 1 1) "alternative")("image" "png" ("name" "logo.png") "<logo@x>" NIL "base64" 400 NIL ("inline" NIL) NIL) "related")"#,
        ));
        assert_eq!(sections(&layout), (vec!["1.2"], vec![("2", "logo.png", true)]));
        assert_eq!(layout.attachments[0].size, 300);
    }

    #[test]
    fn files_beside_the_text_are_attachments_whatever_their_headers_say() {
        let layout = layout(&structure(
            r#"((("text" "plain" NIL NIL NIL "7bit" 1 1)(("text" "html" NIL NIL NIL "7bit" 1 1)("application" "pdf" ("name" "=?UTF-8?Q?Faktura_=C5=82=C4=85czna.pdf?=") NIL NIL "base64" 4 NIL ("inline" ("filename*0*" "UTF-8''Faktura%20" "filename*1*" "%C5%82%C4%85czna.pdf")) NIL)("text" "html" NIL NIL NIL "7bit" 1 1) "mixed") "alternative")("text" "plain" ("name" "notes.txt") NIL NIL "7bit" 1 1 NIL ("attachment" ("filename" "../../etc/notes.txt")) NIL)("text" "calendar" ("method" "REQUEST") NIL NIL "7bit" 1 1)("application" "octet-stream" NIL NIL NIL "base64" 4) "mixed")"#,
        ));
        assert_eq!(
            sections(&layout),
            (vec!["1.2.1", "1.2.3"], vec![("1.2.2", "Faktura łączna.pdf", false), ("2", "_.._etc_notes.txt", false), ("3", "invite.ics", false), ("4", "attachment.bin", false)])
        );
    }

    #[test]
    fn signed_and_forwarded_messages() {
        let signed = layout(&structure(r#"(("text" "plain" NIL NIL NIL "7bit" 1 1)("application" "pgp-signature" ("name" "signature.asc") NIL NIL "7bit" 1) "signed")"#));
        assert_eq!(sections(&signed), (vec!["1"], vec![]));
        let forwarded = layout(&structure(
            r#"(("text" "plain" NIL NIL NIL "7bit" 5 1)("message" "rfc822" NIL NIL NIL "7bit" 800 (NIL "=?UTF-8?Q?Um=C3=B3wienie/2?=" NIL NIL NIL NIL NIL NIL NIL NIL) ("text" "plain" NIL NIL NIL "7bit" 3 1) 20) "mixed")"#,
        ));
        assert_eq!(sections(&forwarded), (vec!["1"], vec![("2", "Umówienie_2.eml", false)]));
    }

    #[test]
    fn text_decodes_from_the_charsets_mail_still_uses() {
        let part = |charset: &str, encoding: &str| Part { mime: "text/plain".into(), params: vec![("charset".into(), charset.into())], encoding: encoding.into(), ..Part::default() };
        assert_eq!(text(&part("iso-8859-2", "8bit"), b"za\xbf\xf3\xb3\xe6"), "zażółć");
        assert_eq!(text(&part("windows-1250", "quoted-printable"), b"za=BF=F3=B3=E6 =\r\ndalej"), "zażółć dalej");
        assert_eq!(text(&part("utf-8", "base64"), b"emHFvMOzxYLEhw==\r\n"), "zażółć");
        assert_eq!(text(&part("koi8-r", "8bit"), b"\xf0\xd2\xc9\xd7\xc5\xd4"), "Привет");
        assert_eq!(text(&part("gb18030", "base64"), b"xOO6ww=="), "你好");
        assert_eq!(text(&part("iso-2022-jp", "7bit"), b"\x1b$B$3$s\x1b(B"), "こん");
        assert_eq!(text(&part("us-ascii", "8bit"), "zażółć".as_bytes()), "zażółć");
        assert_eq!(text(&Part { mime: "text/plain".into(), ..Part::default() }, "zażółć".as_bytes()), "zażółć");
    }

    #[test]
    fn flowed_text_joins_its_soft_breaks() {
        let part = Part { mime: "text/plain".into(), params: vec![("format".into(), "flowed".into())], ..Part::default() };
        assert_eq!(text(&part, b"To jest \r\njeden akapit.\r\n\r\n> cytat \r\n> dalej\r\n>> inny\r\n-- \r\nJan\r\n"), "To jest jeden akapit.\n\n> cytat dalej\n>> inny\n--\nJan");
    }

    #[test]
    fn a_whole_message_reads_like_one_in_parts() {
        let raw = b"From: jan@example.com\r\nSubject: Zdj\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=b\r\n\r\n--b\r\nContent-Type: multipart/alternative; boundary=c\r\n\r\n--c\r\nContent-Type: text/plain\r\n\r\nplain\r\n--c\r\nContent-Type: text/html; charset=utf-8\r\nContent-Transfer-Encoding: quoted-printable\r\n\r\n<p>rich =C5=82</p>\r\n--c--\r\n--b\r\nContent-Type: image/png\r\nContent-Disposition: attachment; filename=\"a.png\"\r\nContent-Transfer-Encoding: base64\r\n\r\nAAEC\r\n--b--\r\n";
        let whole = Whole::parse(raw.to_vec()).unwrap();
        let body = whole.body();
        assert_eq!((body.html.as_deref().map(str::trim), body.text.as_str()), (Some("<p>rich ł</p>"), "rich ł"));
        let files = whole.attachments();
        assert_eq!((files[0].0.name.as_str(), files[0].1.as_slice()), ("a.png", [0, 1, 2].as_slice()));
        let plain = Whole::parse(b"Subject: x\r\n\r\nHello\r\n".to_vec()).unwrap();
        assert_eq!((plain.body(), plain.structure.section.as_str()), (Body { html: None, text: "Hello".into() }, "1"));
    }

    #[test]
    fn a_file_name_cannot_leave_its_folder() {
        for (name, safe) in [("../a.txt", "_a.txt"), (".bashrc", "bashrc"), ("a/b\\c.txt", "a_b_c.txt"), ("invoice\u{202e}fdp.exe", "invoicefdp.exe"), ("..", ""), ("a\r\nb", "ab")] {
            assert_eq!(safe_name(name), safe);
        }
        let long = safe_name(&format!("{}.pdf", "ż".repeat(300)));
        assert!(long.len() <= 200 && long.ends_with(".pdf"));
    }
}
