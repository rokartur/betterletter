//! What leaves: the drafts that replies and forwards start from, and a draft as the message that goes out.

use std::borrow::Cow;
use std::path::{Path, PathBuf};

use mail_builder::MessageBuilder;
use mail_builder::headers::address::Address as Header;
use mail_builder::headers::content_type::ContentType;
use mail_builder::headers::raw::Raw;
use mail_builder::mime::{BodyPart, MimePart};

use crate::address::{self, Address, ascii_domain};
use crate::error::{Error, Reason, Result};
use crate::marks::{self, Block, QUOTE, rich, rich_with};
use crate::mime::Body;
use crate::model::{Account, Attached, Card, Draft, Kind, Message, Priority, Quote, Seal};
use crate::{html, ics};

/// An answer to `source`. `intro` stands over the quoted text: `On 7 December 2026 at 10:00, Jan wrote:`.
pub fn reply(source: &Message, body: &Body, account: &Account, all: bool, intro: String) -> Draft {
    // Answering one's own message goes on with the people it went to.
    let own = account.is_me(&source.from.email);
    let mut to = if own {
        source.to.clone()
    } else if source.reply_to.is_empty() {
        vec![source.from.clone()]
    } else {
        source.reply_to.clone()
    };
    to.retain(|address| address::valid(&address.email));
    let mut cc = Vec::new();
    if all {
        cc.extend(source.to.iter().chain(&source.cc).filter(|address| address::valid(&address.email)).cloned());
    }
    let mut seen: Vec<String> = Vec::new();
    let mut first = |address: &Address| {
        let email = address.email.to_lowercase();
        !seen.contains(&email) && {
            seen.push(email);
            true
        }
    };
    to.retain(|address| first(address) && (to_me_only(source, account) || !account.is_me(&address.email)));
    cc.retain(|address| first(address) && !account.is_me(&address.email));
    if to.is_empty() {
        // The sender hides behind the user's own address, or everyone is: the first of the others takes the place.
        to = if cc.is_empty() { vec![source.from.clone()] } else { vec![cc.remove(0)] };
    }
    Draft { to, cc, subject: prefixed(&source.subject, "Re: ", ANSWERS), kind: Kind::Reply, ..answer(source, account, quote(body, intro, false)) }
}

/// Whether nobody but the user is in the conversation, as with notes to oneself.
fn to_me_only(source: &Message, account: &Account) -> bool {
    std::iter::once(&source.from).chain(&source.to).chain(&source.cc).all(|address| account.is_me(&address.email))
}

/// `source` for someone else. `intro` lists who wrote it, when and to whom.
pub fn forward(source: &Message, body: &Body, account: &Account, intro: String) -> Draft {
    Draft { subject: prefixed(&source.subject, "Fwd: ", FORWARDS), kind: Kind::Forward, ..answer(source, account, quote(body, intro, true)) }
}

fn answer(source: &Message, account: &Account, quote: Quote) -> Draft {
    let identities = account.identities();
    let met = |address: &&Address| std::iter::once(&source.from).chain(&source.to).chain(&source.cc).chain(&source.bcc).any(|own| own.same(&address.email));
    let from = identities.iter().find(met).or(identities.first()).cloned().unwrap_or_default();
    // A made-up id is only this app's name for a message that has none.
    let id = Some(source.message_id.clone()).filter(|id| !id.ends_with("@no-id.invalid"));
    // What was said in secret is not repeated in the open.
    let encrypt = (source.seal == Seal::Encrypted).then_some(true);
    Draft {
        account: account.id,
        from,
        quote: Some(quote),
        source: Some(source.id),
        references: source.references.iter().cloned().chain(id.clone()).collect(),
        in_reply_to: id,
        encrypt,
        ..Draft::default()
    }
}

pub fn quote(body: &Body, intro: String, forward: bool) -> Quote {
    let html = match &body.html {
        Some(html) => html::clean(html).html,
        None => html::from_text(&body.text),
    };
    // A forward takes the pictures inside the text along as files; an answer leaves them.
    Quote { intro, html: if forward { html } else { without_attached_images(&html) }, text: body.text.clone(), flat: false }
}

/// Drops `<img src="cid:…">` from cleaned HTML.
fn without_attached_images(html: &str) -> String {
    let (mut kept, mut rest) = (String::with_capacity(html.len()), html);
    while let Some(start) = rest.find("<img") {
        let end = rest[start..].find('>').map_or(rest.len(), |end| start + end + 1);
        kept.push_str(&rest[..start]);
        if !rest[start..end].contains("src=\"cid:") {
            kept.push_str(&rest[start..end]);
        }
        rest = &rest[end..];
    }
    kept + rest
}

/// What answers and forwards put before a subject, in the languages mail comes in.
const ANSWERS: &[&str] = &["re", "odp", "aw", "antw", "sv", "vs", "rif", "res"];
const FORWARDS: &[&str] = &["fwd", "fw", "pd", "wg", "tr", "przek", "przekaz", "rv", "enc"];

/// A subject without the `Re:` and `Fwd:` before it, however many.
pub fn bare(subject: &str) -> &str {
    let mut subject = subject.trim();
    while let Some((own, rest)) = subject.split_once(':') {
        let own = own.split(['[', '(']).next().unwrap_or_default().trim().to_lowercase();
        if !ANSWERS.contains(&own.as_str()) && !FORWARDS.contains(&own.as_str()) {
            break;
        }
        subject = rest.trim_start();
    }
    subject
}

/// `subject` behind `prefix`, unless it already has one of the `known` ones in some language.
fn prefixed(subject: &str, prefix: &str, known: &[&str]) -> String {
    let subject = subject.trim();
    let has = subject.split_once(':').is_some_and(|(own, _)| {
        // `Re[2]:` and `RE (3):` count too.
        let own = own.split(['[', '(']).next().unwrap_or_default().trim().to_lowercase();
        known.contains(&own.as_str())
    });
    if has { subject.to_string() } else { format!("{prefix}{subject}") }
}

/// `source` sent on as it is: `original` holds its bytes.
pub fn redirect(source: &Message, account: &Account, to: Vec<Address>, original: PathBuf) -> Draft {
    let from = account.identities().into_iter().next().unwrap_or_default();
    Draft { account: account.id, from, to, subject: source.subject.clone(), kind: Kind::Redirect, source: Some(source.id), original: Some(original), ..Draft::default() }
}

/// A draft another client left in the Drafts folder, taken over with its words, their looks and what it quotes.
pub fn reopen(message: &Message, body: &Body, account: &Account) -> Draft {
    let from = account.identities().into_iter().find(|own| own.same(&message.from.email)).unwrap_or_else(|| Address::new(&*account.name, &*account.email));
    let (text, quote) = match &body.html {
        Some(html) => marks::from_draft(html),
        None => (marks::strip(body.text.trim_end()), None),
    };
    // It is there already, with the words it begins with.
    let quote = quote.map(|html| Quote { intro: String::new(), text: html::to_text(&html), html, flat: true });
    Draft {
        account: account.id,
        from,
        to: message.to.clone(),
        cc: message.cc.clone(),
        bcc: message.bcc.clone(),
        subject: message.subject.clone(),
        text,
        quote,
        plain: body.html.is_none(),
        in_reply_to: message.references.last().cloned(),
        references: message.references.clone(),
        encrypt: (message.seal == Seal::Encrypted).then_some(true),
        ..Draft::default()
    }
}

/// A draft from a `mailto:` link (RFC 6068).
pub fn mailto(link: &str, account: &Account) -> Option<Draft> {
    let rest = link.trim().get(..7).filter(|scheme| scheme.eq_ignore_ascii_case("mailto:")).map(|_| &link.trim()[7..])?;
    let (to, fields) = rest.split_once('?').unwrap_or((rest, ""));
    let decode = |text: &str| percent_encoding::percent_decode_str(text).decode_utf8_lossy().into_owned();
    let mut draft = Draft { account: account.id, from: Address::new(&*account.name, &*account.email), to: address::parse_list(&decode(to)).0, ..Draft::default() };
    for (name, value) in fields.split('&').filter_map(|field| field.split_once('=')) {
        let value = decode(value);
        match name.to_ascii_lowercase().as_str() {
            "to" => draft.to.extend(address::parse_list(&value).0),
            "cc" => draft.cc.extend(address::parse_list(&value).0),
            "bcc" => draft.bcc.extend(address::parse_list(&value).0),
            "subject" => draft.subject = value.replace(['\r', '\n'], " "),
            "body" => draft.text = marks::strip(&value.replace("\r\n", "\n")),
            // A link that names a file to attach would send it without the user having chosen it.
            _ => {}
        }
    }
    Some(draft)
}

/// A new Message-ID in the sender's domain; this computer's name stays out of it.
pub fn message_id(from: &Address) -> String {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).expect("the system has random numbers");
    let id: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    format!("{id}@{}", address::split(&from.email).map_or("betterletter.invalid".into(), |(_, domain)| ascii_domain(domain)))
}

/// The message as sent, or with `bcc` as filed among the sent ones and in the drafts, where the hidden recipients show.
pub fn build(draft: &Draft, id: &str, date: i64, bcc: bool) -> Result<Vec<u8>> {
    if draft.kind == Kind::Redirect {
        return resent(draft, id, date, bcc);
    }
    let list = |addresses: &[Address]| Header::new_list(addresses.iter().map(header).collect());
    let mut message = MessageBuilder::new().header("Date", Raw::new(written(date))).from(header(&draft.from));
    if !draft.reply_to.is_empty() {
        message = message.reply_to(list(&draft.reply_to));
    }
    // Every program looks at another one of these.
    if let Some((number, word)) = match draft.priority {
        Priority::High => Some(("1", "High")),
        Priority::Normal => None,
        Priority::Low => Some(("5", "Low")),
    } {
        message = message.header("X-Priority", Raw::new(number)).header("Importance", Raw::new(word));
    }
    if draft.automatic {
        // The first is the standard (RFC 3834); Exchange listens to the second.
        message = message.header("Auto-Submitted", Raw::new(if draft.kind == Kind::Reply { "auto-replied" } else { "auto-generated" })).header("X-Auto-Response-Suppress", Raw::new("All"));
    }
    message = match (draft.to.is_empty(), draft.cc.is_empty()) {
        (false, _) => message.to(list(&draft.to)),
        // Some servers refuse a message that names nobody.
        (true, true) if !draft.bcc.is_empty() => message.to(Header::new_group(Some("undisclosed-recipients"), Vec::new())),
        _ => message,
    };
    if !draft.cc.is_empty() {
        message = message.cc(list(&draft.cc));
    }
    if bcc && !draft.bcc.is_empty() {
        message = message.bcc(list(&draft.bcc));
    }
    message = message.subject(draft.subject.trim()).message_id(id);
    if let Some(parent) = &draft.in_reply_to {
        message = message.in_reply_to(parent.as_str());
    }
    if !draft.references.is_empty() {
        // The first names the thread, the last ones the place in it; hundreds between them only grow the header.
        let start = draft.references.len().saturating_sub(20).max(1);
        let ids: Vec<&str> = draft.references[..1].iter().chain(&draft.references[start.min(draft.references.len())..]).map(String::as_str).collect();
        message = message.references(ids);
    }
    let (text, mut html) = (plain(draft), page(draft));
    let mut inside = Vec::new();
    let mut beside = Vec::new();
    for file in &draft.files {
        let bytes = std::fs::read(&file.path).map_err(|error| Error::file(Path::new(&file.name), error))?;
        // A message inside a message may not be base64, and this one may hold anything.
        let mime = if file.mime.is_empty() || file.mime == "message/rfc822" || !file.mime.contains('/') { "application/octet-stream" } else { &file.mime };
        let part = MimePart::new(mime.to_string(), BodyPart::Binary(Cow::Owned(bytes)));
        match &file.cid {
            Some(cid) if html.contains(&format!("cid:{cid}\"")) => {
                // The text names its own pictures 1, 2, 3; those of a whole thread need names that differ.
                let whole = if cid.contains('@') { cid.clone() } else { format!("{cid}.{id}") };
                html = html.replace(&format!("cid:{cid}\""), &format!("cid:{whole}\""));
                inside.push(part.header("Content-Disposition", ContentType::new("inline").attribute("filename", file.name.clone())).cid(whole));
            }
            _ => beside.push(part.attachment(file.name.clone())),
        }
    }
    let text = MimePart::new("text/plain", BodyPart::Text(text.into()));
    let mut ways = vec![text];
    if !draft.plain {
        let html = MimePart::new("text/html", BodyPart::Text(html.into()));
        ways.push(if inside.is_empty() { html } else { MimePart::new("multipart/related", std::iter::once(html).chain(inside).collect::<Vec<_>>()) });
    }
    // Calendars read an answer only where it is another way to say the same as the words (RFC 6047).
    if let Some(calendar) = &draft.calendar {
        let kind = ContentType::new("text/calendar").attribute("charset", "utf-8").attribute("method", ics::method_of(calendar).unwrap_or("PUBLISH").to_string());
        ways.push(MimePart::new(kind, BodyPart::Text(calendar.as_str().into())));
    }
    let words = if ways.len() == 1 { ways.remove(0) } else { MimePart::new("multipart/alternative", ways) };
    let body = if beside.is_empty() { words } else { MimePart::new("multipart/mixed", std::iter::once(words).chain(beside).collect::<Vec<_>>()) };
    let mut raw = Vec::new();
    message.body(body).serialize(&mut raw);
    Ok(raw)
}

/// A date the way a header has it.
fn written(date: i64) -> String {
    jiff::Timestamp::from_second(date).unwrap_or_default().to_zoned_datetime(jiff::tz::TimeZone::system()).strftime("%a, %d %b %Y %H:%M:%S %z").to_string()
}

/// Someone else's message as it came, with a note on top of who sends it on to whom (RFC 5322, 3.6.6).
fn resent(draft: &Draft, id: &str, date: i64, bcc: bool) -> Result<Vec<u8>> {
    let path = draft.original.as_deref().ok_or_else(|| Error::Refused(Reason::MessageGone.into()))?;
    let original = std::fs::read(path).map_err(|error| Error::file(path, error))?;
    let list = |addresses: &[Address]| Header::new_list(addresses.iter().map(header).collect());
    let mut message = MessageBuilder::new().header("Resent-Date", Raw::new(written(date))).header("Resent-From", header(&draft.from)).header("Resent-Message-ID", Raw::new(format!("<{id}>")));
    for (name, addresses) in [("Resent-To", &draft.to), ("Resent-Cc", &draft.cc), ("Resent-Bcc", &draft.bcc)] {
        if !addresses.is_empty() && (bcc || name != "Resent-Bcc") {
            message = message.header(name, list(addresses));
        }
    }
    let mut note = Vec::new();
    message.serialize(&mut note);
    // The builder writes headers of its own under these, which the original has already.
    let note = String::from_utf8_lossy(&note);
    let mut raw = Vec::with_capacity(original.len() + 1024);
    let mut ours = false;
    for line in note.split_inclusive('\n') {
        ours = if line.starts_with([' ', '\t']) { ours } else { line.starts_with("Resent-") };
        if ours {
            raw.extend(line.as_bytes());
        }
    }
    // What the last server wrote for itself: another one that finds its own name in it sees a loop.
    let mut rest = &original[..];
    let mut dropped = false;
    while let Some(end) = rest.iter().position(|byte| *byte == b'\n').map(|at| at + 1) {
        let line = &rest[..end];
        if matches!(line, b"\r\n" | b"\n") {
            break;
        }
        if !matches!(line[0], b' ' | b'\t') {
            let name = line.split(|byte| *byte == b':').next().unwrap_or_default().to_ascii_lowercase();
            dropped = matches!(&name[..], b"return-path" | b"delivered-to" | b"x-original-to") || line.starts_with(b"From ");
        }
        if !dropped {
            raw.extend(line);
        }
        rest = &rest[end..];
    }
    raw.extend(rest);
    Ok(raw)
}

fn header(address: &Address) -> Header<'static> {
    let email = address::split(&address.email).map_or_else(|| address.email.clone(), |(local, domain)| format!("{local}@{}", ascii_domain(domain)));
    Header::new_address(Some(address.name.trim().to_string()).filter(|name| !name.is_empty()), email)
}

/// The text part: what was typed, and the quoted message with `>` before its lines.
fn plain(draft: &Draft) -> String {
    let typed = |text: &str| marks::bare(text.trim_end());
    let mut text = typed(&draft.text);
    if let Some(quote) = &draft.quote {
        text += &if quote.intro.is_empty() { "\n".to_string() } else { format!("\n\n{}\n", quote.intro) };
        if draft.kind == Kind::Forward || quote.flat {
            text += &format!("\n{}", quote.text);
        } else {
            for line in quote.text.trim_end().lines() {
                text += if line.is_empty() || line.starts_with('>') { ">" } else { "> " };
                text += line;
                text.push('\n');
            }
        }
    }
    if !draft.below.trim().is_empty() {
        text = format!("{}\n\n{}", text.trim_end(), typed(&draft.below));
    }
    text.replace('\n', "\r\n")
}

fn page(draft: &Draft) -> String {
    let mut left: Vec<&Card> = draft.cards.iter().collect();
    let own = rich_with(draft.text.trim_end(), |block| cards_under(block, &mut left).into_iter().map(card).collect());
    let quote = draft.quote.as_ref().map(|quote| {
        let intro = html::from_text(&quote.intro);
        if quote.intro.is_empty() && quote.flat {
            format!("<br>{}", quote.html)
        } else if draft.kind == Kind::Forward || quote.flat {
            format!("<br><div class=\"gmail_quote\"><div dir=\"auto\" class=\"gmail_attr\">{intro}</div><br>{}</div>", quote.html)
        } else {
            format!(
                "<br><div class=\"gmail_quote\"><div dir=\"auto\" class=\"gmail_attr\">{intro}</div><blockquote class=\"gmail_quote\" type=\"cite\" style=\"{QUOTE}\">{}</blockquote></div>",
                quote.html
            )
        }
    });
    // Without a font Outlook sets the text in Times.
    let set = |html: &str| format!("<div dir=\"auto\" style=\"font-family:Helvetica,Arial,sans-serif;font-size:14px;line-height:1.5\">{html}</div>");
    let below = if draft.below.trim().is_empty() { String::new() } else { format!("<br>{}", set(&rich(draft.below.trim()))) };
    format!("<!DOCTYPE html><html><head><meta charset=\"utf-8\"></head><body>{}{}{below}</body></html>", set(&own), quote.unwrap_or_default())
}

/// The cards of `left` whose links are in this part of the text, which goes before them. Each stands there once.
pub fn cards_under<'a>(block: &Block, left: &mut Vec<&'a Card>) -> Vec<&'a Card> {
    let links = block.links();
    let (here, rest) = left.iter().partition(|card| links.contains(&card.url));
    *left = rest;
    here
}

/// How wide a card is, and the picture beside its words.
pub const CARD: u32 = 420;
pub const CARD_PICTURE: u32 = 72;

/// A card as HTML every client draws: a table, with its sizes also where Outlook looks for them. It is light in dark
/// mail programs too, which know what to do with a whole box and not with one of their own background and our letters.
fn card(card: &Card) -> String {
    let url = html::escape(&card.url);
    let picture = card.picture.as_ref().map(|picture| (picture, format!("src=\"cid:{}\" alt=\"\"", html::escape(&picture.cid))));
    let (over, beside) = match &picture {
        Some((picture, source)) if picture.is_wide() => (
            format!("<tr><td style=\"padding:0\"><a href=\"{url}\"><img {source} width=\"{CARD}\" style=\"display:block;width:100%;height:auto;border:0;border-radius:9px 9px 0 0\"></a></td></tr>"),
            String::new(),
        ),
        Some((picture, source)) => {
            let largest = picture.width.max(picture.height).max(1);
            let (width, height) = ((picture.width * CARD_PICTURE / largest).max(1), (picture.height * CARD_PICTURE / largest).max(1));
            let image = format!("<img {source} width=\"{width}\" height=\"{height}\" style=\"display:block;border:0;border-radius:6px\">");
            (String::new(), format!("<td width=\"{width}\" valign=\"top\" style=\"padding:12px 0 12px 12px\"><a href=\"{url}\">{image}</a></td>"))
        }
        None => Default::default(),
    };
    let line = |text: &str, look: &str| if text.is_empty() { String::new() } else { format!("<div style=\"{look}\">{}</div>", html::escape(text)) };
    let words = format!(
        "<td valign=\"top\" style=\"padding:10px 14px 12px;font-family:Helvetica,Arial,sans-serif;font-size:13px;line-height:1.4;color:#59636e\"><a href=\"{url}\" style=\"color:#1f2328;font-size:14px;font-weight:bold;text-decoration:none\">{}</a>{}{}</td>",
        html::escape(&card.title),
        line(&card.text, "margin-top:2px"),
        line(&card.site, "margin-top:4px;font-size:12px"),
    );
    format!(
        "<table role=\"presentation\" width=\"{CARD}\" cellpadding=\"0\" cellspacing=\"0\" border=\"0\" style=\"width:100%;max-width:{CARD}px;margin:8px 0;border:1px solid #d8dce1;border-radius:10px;border-collapse:separate;background-color:#f6f7f8\">{over}<tr>{beside}{words}</tr></table>"
    )
}

/// The MIME type a file name promises.
pub fn mime_of(name: &str) -> &'static str {
    let extension = name.rsplit_once('.').map(|(_, extension)| extension.to_ascii_lowercase()).unwrap_or_default();
    match extension.as_str() {
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "heic" => "image/heic",
        "svg" => "image/svg+xml",
        "tif" | "tiff" => "image/tiff",
        "bmp" => "image/bmp",
        "pdf" => "application/pdf",
        "txt" | "log" => "text/plain",
        "md" => "text/markdown",
        "csv" => "text/csv",
        "html" | "htm" => "text/html",
        "ics" => "text/calendar",
        "vcf" => "text/vcard",
        "json" => "application/json",
        "xml" => "application/xml",
        "zip" => "application/zip",
        "gz" | "tgz" => "application/gzip",
        "7z" => "application/x-7z-compressed",
        "rar" => "application/vnd.rar",
        "tar" => "application/x-tar",
        "doc" => "application/msword",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xls" => "application/vnd.ms-excel",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "ppt" => "application/vnd.ms-powerpoint",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        "odt" => "application/vnd.oasis.opendocument.text",
        "ods" => "application/vnd.oasis.opendocument.spreadsheet",
        "rtf" => "application/rtf",
        "mp3" => "audio/mpeg",
        "m4a" => "audio/mp4",
        "wav" => "audio/wav",
        "mp4" => "video/mp4",
        "mov" => "video/quicktime",
        "webm" => "video/webm",
        "eml" => "message/rfc822",
        _ => "application/octet-stream",
    }
}

impl Attached {
    /// The file at `path` as an attachment.
    pub fn of(path: &std::path::Path) -> std::io::Result<Attached> {
        let name = crate::mime::safe_name(&path.file_name().unwrap_or_default().to_string_lossy());
        let details = std::fs::metadata(path)?;
        if !details.is_file() {
            return Err(std::io::Error::new(std::io::ErrorKind::IsADirectory, "a folder cannot be attached"));
        }
        Ok(Attached { mime: mime_of(&name).into(), name, size: details.len(), path: path.to_path_buf(), cid: None })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mime::Whole;
    use crate::model::CardPicture;

    fn account() -> Account {
        Account { id: 1, email: "me@example.com".into(), name: "Me Myself".into(), aliases: vec![Address::new("", "alias@example.org")], ..Account::default() }
    }

    fn message(from: &str, to: &[&str], cc: &[&str]) -> Message {
        let list = |list: &[&str]| list.iter().map(|email| Address::new("", *email)).collect();
        Message { id: 7, from: Address::new("Jan", from), to: list(to), cc: list(cc), subject: "Plan".into(), message_id: "b@x".into(), references: vec!["a@x".into()], ..Message::default() }
    }

    fn emails(list: &[Address]) -> Vec<&str> {
        list.iter().map(|address| address.email.as_str()).collect()
    }

    #[test]
    fn a_reply_goes_to_the_right_people_from_the_address_it_came_to() {
        let source = message("jan@example.com", &["alias@example.org", "Ola@example.com"], &["me@example.com", "jan@example.com", "ewa@example.com"]);
        let one = reply(&source, &Body::default(), &account(), false, String::new());
        assert_eq!((emails(&one.to), one.cc.len(), one.from.clone()), (vec!["jan@example.com"], 0, Address::new("Me Myself", "me@example.com")));
        let all = reply(&source, &Body::default(), &account(), true, String::new());
        assert_eq!((emails(&all.to), emails(&all.cc)), (vec!["jan@example.com"], vec!["Ola@example.com", "ewa@example.com"]));
        assert_eq!((all.subject.as_str(), all.in_reply_to.as_deref(), all.references.as_slice()), ("Re: Plan", Some("b@x"), ["a@x".to_string(), "b@x".to_string()].as_slice()));
        let alias = reply(&message("jan@example.com", &["alias@example.org"], &[]), &Body::default(), &account(), true, String::new());
        assert_eq!((alias.from.email.as_str(), alias.cc.len()), ("alias@example.org", 0));
        // To one's own message the answer goes where that one went; to a note to oneself, to oneself.
        assert_eq!(emails(&reply(&message("me@example.com", &["jan@example.com"], &[]), &Body::default(), &account(), false, String::new()).to), ["jan@example.com"]);
        assert_eq!(emails(&reply(&message("me@example.com", &["me@example.com"], &[]), &Body::default(), &account(), true, String::new()).to), ["me@example.com"]);
        let list = Message { reply_to: vec![Address::new("", "list@example.com")], ..message("jan@example.com", &["list@example.com"], &[]) };
        assert_eq!(emails(&reply(&list, &Body::default(), &account(), true, String::new()).to), ["list@example.com"]);
    }

    #[test]
    fn a_subject_gets_one_prefix() {
        let re = |subject: &str| prefixed(subject, "Re: ", &["re", "odp"]);
        assert_eq!([re("Plan"), re("RE: Plan"), re("Odp: Plan"), re("Re[2]: Plan"), re("Temat: Plan")], ["Re: Plan", "RE: Plan", "Odp: Plan", "Re[2]: Plan", "Re: Temat: Plan"]);
    }

    #[test]
    fn a_built_message_reads_back_the_same() {
        let folder = std::env::temp_dir().join(format!("betterletter-compose-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("Zażółć.pdf");
        std::fs::write(&path, [0, 1, 2, 255]).unwrap();
        let mut draft = reply(
            &message("jan@example.com", &["me@example.com"], &[]),
            &Body { html: Some("<p>Stare <img src=\"cid:x\"><script>x</script></p>".into()), text: "Stare\n> starsze".into() },
            &account(),
            false,
            "Jan napisał(a):".into(),
        );
        draft.to[0].name = "Żukowski, Jan".into();
        draft.bcc = vec![Address::new("", "ukryty@żółw.pl")];
        draft.subject = "Zażółć gęślą jaźń, czyli bardzo długi temat, który nie mieści się w jednym wierszu".into();
        draft.text = "Tak.\n.\nKoniec".into();
        draft.files = vec![Attached::of(&path).unwrap()];
        let sent = build(&draft, "id@example.com", 1_796_634_000, false).unwrap();
        assert!(!String::from_utf8_lossy(&sent).contains("ukryty"), "the hidden recipient is in no header");
        let whole = Whole::parse(sent).unwrap();
        let headers = whole.headers();
        assert_eq!((&headers.subject, &headers.to, &headers.message_id, headers.date), (&draft.subject, &draft.to, &"id@example.com".to_string(), Some(1_796_634_000)));
        assert_eq!((headers.in_reply_to, headers.references), (vec!["b@x".to_string()], vec!["a@x".to_string(), "b@x".to_string()]));
        let body = whole.body();
        assert!(body.text.starts_with("Tak.\n.\nKoniec") && body.text.contains("Stare"), "{}", body.text);
        assert!(!body.html.unwrap().contains("cid:"));
        let files = whole.attachments();
        assert_eq!((files.len(), files[0].0.name.as_str(), files[0].0.mime.as_str(), files[0].1.as_slice()), (1, "Zażółć.pdf", "application/pdf", [0, 1, 2, 255].as_slice()));
        let filed = Whole::parse(build(&draft, "id@example.com", 0, true).unwrap()).unwrap();
        assert_eq!(filed.headers().bcc[0].email, "ukryty@xn--w-uga1v8h.pl");
        assert_eq!(plain(&draft), "Tak.\r\n.\r\nKoniec\r\n\r\nJan napisał(a):\r\n> Stare\r\n>> starsze\r\n");
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_forward_carries_the_pictures_of_its_text() {
        let folder = std::env::temp_dir().join(format!("betterletter-forward-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("logo.png");
        std::fs::write(&path, [1]).unwrap();
        let mut draft =
            forward(&message("jan@example.com", &["me@example.com"], &[]), &Body { html: Some("<p>Logo <img src=\"cid:logo@x\"></p>".into()), text: "Logo".into() }, &account(), "Od: Jan".into());
        assert_eq!((draft.subject.as_str(), draft.to.len()), ("Fwd: Plan", 0));
        draft.to = vec![Address::new("", "ola@example.com")];
        draft.files = vec![Attached { cid: Some("logo@x".into()), ..Attached::of(&path).unwrap() }];
        let whole = Whole::parse(build(&draft, "id@x", 0, false).unwrap()).unwrap();
        let files = whole.attachments();
        assert!(files[0].0.inline && files[0].0.cid.as_deref() == Some("logo@x"));
        assert!(whole.body().html.unwrap().contains("cid:logo@x"));
        // One of its own beside it, by the short name the text has for it, and one nothing shows.
        draft.text = marks::from_html("<img src=\"cid:1\" alt=\"plan\"> 1");
        draft.files.push(Attached { cid: Some("1".into()), name: "plan ó.png".into(), ..Attached::of(&path).unwrap() });
        draft.files.push(Attached { cid: Some("2".into()), ..Attached::of(&path).unwrap() });
        let whole = Whole::parse(build(&draft, "id@x", 0, false).unwrap()).unwrap();
        let files: Vec<_> = whole.attachments().into_iter().map(|(file, ..)| (file.name, file.inline, file.cid.unwrap_or_default())).collect();
        assert_eq!(files, [("logo.png".into(), true, "logo@x".into()), ("plan ó.png".into(), true, "1.id@x".into()), ("logo.png".into(), false, String::new())]);
        let page = whole.body().html.unwrap();
        assert!(page.contains("src=\"cid:1.id@x\"") && page.contains("cid:logo@x"), "{page}");
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_preview_stands_under_the_line_of_its_link() {
        let folder = std::env::temp_dir().join(format!("betterletter-card-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("card.jpg");
        std::fs::write(&path, [1]).unwrap();
        let of = |url: &str, title: &str, size: Option<(u32, u32)>| Card {
            url: url.into(),
            title: title.into(),
            site: "a.pl".into(),
            picture: size.map(|(width, height)| CardPicture { cid: "card-1".into(), width, height }),
            ..Card::default()
        };
        let draft = Draft {
            to: vec![Address::new("", "ola@example.com")],
            text: marks::typed("Raz https://a.pl/x\nDwa\n- [c](c.pl)\n- d\nKoniec https://a.pl/x\n"),
            files: vec![Attached { cid: Some("card-1".into()), ..Attached::of(&path).unwrap() }],
            cards: vec![of("https://c.pl", "Lista", None), of("https://a.pl/x", "Tytuł <b>", Some((840, 440))), of("https://nowhere.pl", "Nie ma", None)],
            ..Draft::default()
        };
        let whole = Whole::parse(build(&draft, "id@x", 0, false).unwrap()).unwrap();
        let html = whole.body().html.unwrap();
        let places: Vec<usize> = ["Raz", "Tytuł &lt;b&gt;", "Dwa", ">d</li>", "Lista", "Koniec"].iter().map(|part| html.find(part).unwrap_or_else(|| panic!("{part} in {html}"))).collect();
        assert!(places.is_sorted(), "{places:?} {html}");
        assert_eq!((html.matches("<table").count(), html.contains("Nie ma"), html.contains("src=\"cid:card-1.id@x\" alt=\"\" width=\"420\"")), (2, false, true), "{html}");
        assert!(whole.attachments()[0].0.inline);
        assert!(!plain(&draft).contains("Tytuł"), "the words alone need no card");
        assert!(card(&of("https://a.pl", "Logo", Some((200, 400)))).contains("width=\"36\" height=\"72\""));
        // What has no looks has no cards, and no picture of one.
        let bare = Whole::parse(build(&Draft { plain: true, files: Vec::new(), ..draft }, "id@x", 0, false).unwrap()).unwrap();
        assert!(bare.body().html.is_none());
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn what_a_message_asks_for_is_in_its_headers() {
        let draft =
            Draft { to: vec![Address::new("", "ola@example.com")], text: "**x**".into(), priority: Priority::High, reply_to: vec![Address::new("Biuro", "biuro@example.com")], ..Draft::default() };
        let sent = |draft: &Draft| String::from_utf8(build(draft, "id@x", 0, false).unwrap()).unwrap();
        let text = sent(&draft);
        assert!(text.contains("X-Priority: 1\r\n") && text.contains("Importance: High\r\n") && text.contains("Reply-To: \"Biuro\" <biuro@example.com>\r\n"), "{text}");
        assert!(!sent(&Draft { priority: Priority::Normal, ..draft.clone() }).contains("Priority"));
        assert!(sent(&Draft { priority: Priority::Low, ..draft.clone() }).contains("X-Priority: 5\r\n"));
        // What is typed is only that, and text alone brings no HTML.
        let plain = Whole::parse(sent(&Draft { plain: true, ..draft }).into_bytes()).unwrap().body();
        assert_eq!((plain.text.trim(), plain.html), ("**x**", None));
    }

    #[test]
    fn what_stands_under_the_quote_stays_there() {
        let quote = Quote { intro: "Jan:".into(), html: "<p>Stare</p>".into(), text: "Stare".into(), flat: false };
        let draft = Draft { to: vec![Address::new("", "ola@example.com")], text: "Nowe".into(), below: marks::typed("-- \n**Ola**"), quote: Some(quote), ..Draft::default() };
        let body = |draft: &Draft| Whole::parse(build(draft, "id@x", 0, false).unwrap()).unwrap().body();
        let own = body(&draft);
        assert_eq!(plain(&draft), "Nowe\r\n\r\nJan:\r\n> Stare\r\n\r\n-- \r\n*Ola*");
        let html = own.html.unwrap();
        assert!(html.find("Nowe") < html.find("Stare") && html.find("</blockquote>") < html.find("<b>Ola</b>"), "{html}");
        // A quote that is not set in keeps its lines and its looks as they are.
        let flat = Draft { quote: draft.quote.clone().map(|quote| Quote { flat: true, ..quote }), ..draft };
        assert!(plain(&flat).contains("Jan:\r\n\r\nStare") && !body(&flat).html.unwrap().contains("<blockquote"));
    }

    #[test]
    fn a_draft_of_another_program_goes_on_with_its_looks_and_its_quote() {
        let source = Message { subject: "Re: Plan".into(), references: vec!["a@x".into(), "b@x".into()], ..message("alias@example.org", &["jan@example.com"], &[]) };
        let html = "<div>Tak, <b>pasuje</b>.</div><br><div class=\"gmail_quote\"><div>Jan:</div><blockquote class=\"gmail_quote\"><table><tr><td>Stare</td></tr></table></blockquote></div>";
        let draft = reopen(&source, &Body { html: Some(html.into()), text: "Tak, pasuje.\n\nJan:\n> Stare".into() }, &account());
        assert_eq!((draft.from.email.as_str(), draft.in_reply_to.as_deref(), draft.plain), ("alias@example.org", Some("b@x"), false));
        assert_eq!(draft.text, marks::typed("Tak, **pasuje**."));
        let page = Whole::parse(build(&draft, "id@x", 0, false).unwrap()).unwrap().body().html.unwrap();
        assert!(page.contains("<b>pasuje</b>.</div></div><br><div class=\"gmail_quote\"><div>Jan:</div><blockquote class=\"gmail_quote\"><table>"), "{page}");
        assert_eq!(plain(&draft), "Tak, *pasuje*.\r\n\r\nJan:\r\nStare");
        // Saved and opened once more nothing is added to it.
        let again = reopen(&source, &Body { html: Some(page), text: String::new() }, &account());
        assert_eq!((again.text, again.quote.map(|quote| quote.html)), (draft.text, draft.quote.map(|quote| quote.html)));
        // One without looks stays without them, whatever its words look like.
        let bare = reopen(&source, &Body { html: None, text: "**Tak**\n> Stare\n".into() }, &account());
        assert_eq!((bare.text.as_str(), bare.plain, bare.quote), ("**Tak**\n> Stare", true, None));
    }

    #[test]
    fn a_mail_link_fills_a_draft() {
        let draft = mailto("mailto:jan@example.com,ola%40example.com?subject=Cze%C5%9B%C4%87%20Jan&body=raz%0D%0Adwa&cc=x@example.com&attach=/etc/passwd", &account()).unwrap();
        assert_eq!((emails(&draft.to), emails(&draft.cc)), (vec!["jan@example.com", "ola@example.com"], vec!["x@example.com"]));
        assert_eq!((draft.subject.as_str(), draft.text.as_str(), draft.files.len()), ("Cześć Jan", "raz\ndwa", 0));
        assert!(mailto("https://example.com", &account()).is_none());
        assert!(mailto("mailto:", &account()).unwrap().to.is_empty());
    }
}
