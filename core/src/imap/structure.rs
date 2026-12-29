//! BODYSTRUCTURE: the parts of a message, known before any of them is fetched.

use serde::{Deserialize, Serialize};

use super::parse::Value;

/// A part of a message. A multipart has `children` and no content of its own.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Part {
    /// What FETCH calls the part, such as `1.2`; empty for a multipart at the top.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub section: String,
    /// In lower case, such as `text/html`.
    pub mime: String,
    /// Content-Type parameters, names in lower case.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub params: Vec<(String, String)>,
    /// Content-ID without its angle brackets.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub encoding: String,
    /// In bytes as encoded.
    #[serde(default)]
    pub size: u64,
    /// `inline` or `attachment`, in lower case.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disposition: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub disposition_params: Vec<(String, String)>,
    /// The subject of an attached message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<Part>,
}

impl Part {
    pub fn param(&self, name: &str) -> Option<&str> {
        self.params.iter().find(|(own, _)| own == name).map(|(_, value)| value.as_str())
    }

    pub fn is_multipart(&self) -> bool {
        self.mime.starts_with("multipart/")
    }

    /// Every part that holds content, in order.
    pub fn leaves(&self) -> Vec<&Part> {
        if self.is_multipart() { self.children.iter().flat_map(Part::leaves).collect() } else { vec![self] }
    }

    /// The Content-Type and Content-Disposition as a header would write them, for a parser that decodes names in all
    /// their spellings (RFC 2047 and 2231).
    pub fn header(&self) -> String {
        let params = |params: &[(String, String)]| params.iter().map(|(name, value)| format!("; {name}=\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\""))).collect::<String>();
        // An extended value, `name*=UTF-8''…`, loses its meaning in quotes.
        let params = |list: &[(String, String)]| {
            let (extended, plain): (Vec<_>, Vec<_>) = list.iter().cloned().partition(|(name, _)| name.ends_with('*'));
            params(&plain) + &extended.iter().map(|(name, value)| format!("; {name}={value}")).collect::<String>()
        };
        let mut header = format!("Content-Type: {}{}\r\n", self.mime, params(&self.params));
        if let Some(disposition) = &self.disposition {
            header += &format!("Content-Disposition: {disposition}{}\r\n", params(&self.disposition_params));
        }
        if !self.encoding.is_empty() {
            header += &format!("Content-Transfer-Encoding: {}\r\n", self.encoding);
        }
        header.replace(['\0'], "")
    }
}

/// How deep multiparts may nest before the rest is ignored.
const DEPTH: usize = 40;

/// The parts in a BODYSTRUCTURE's value; None when it is not one.
pub fn parse(value: &Value) -> Option<Part> {
    part(value, "", 0)
}

fn part(value: &Value, section: &str, depth: usize) -> Option<Part> {
    let fields = value.list();
    if fields.is_empty() || depth > DEPTH {
        return None;
    }
    if matches!(fields[0], Value::List(_)) {
        return Some(multipart(fields, section, depth));
    }
    let word = |at: usize| fields.get(at).and_then(Value::text).unwrap_or_default().trim().to_ascii_lowercase();
    let mime = format!("{}/{}", word(0), word(1));
    // A message that is not a multipart has its one part at `1`.
    let section = if section.is_empty() { "1".to_string() } else { section.to_string() };
    // What follows the size depends on the type: lines for text, an envelope and a structure for an attached message.
    let extensions = match mime.as_str() {
        "message/rfc822" | "message/global" if matches!(fields.get(7), Some(Value::List(_))) => 10,
        mime if mime.starts_with("text/") => 8,
        _ => 7,
    };
    let subject = (extensions == 10).then(|| fields[7].list().get(1).and_then(Value::text).map(|subject| subject.to_string())).flatten();
    let (disposition, disposition_params) = disposition(fields.get(extensions + 1));
    Some(Part {
        section,
        mime,
        params: params(fields.get(2)),
        id: fields.get(3).and_then(Value::text).map(|id| id.trim().trim_matches(['<', '>']).to_string()).filter(|id| !id.is_empty()),
        encoding: word(5),
        size: fields.get(6).and_then(Value::number).unwrap_or(0),
        disposition,
        disposition_params,
        subject,
        children: Vec::new(),
    })
}

fn multipart(fields: &[Value], section: &str, depth: usize) -> Part {
    let count = fields.iter().take_while(|field| matches!(field, Value::List(_))).count();
    let child = |at: usize| if section.is_empty() { (at + 1).to_string() } else { format!("{section}.{}", at + 1) };
    let children = fields[..count].iter().enumerate().filter_map(|(at, field)| part(field, &child(at), depth + 1)).collect();
    let subtype = fields.get(count).and_then(Value::text).unwrap_or_default().to_ascii_lowercase();
    let (disposition, disposition_params) = disposition(fields.get(count + 2));
    Part {
        section: section.to_string(),
        mime: format!("multipart/{}", if subtype.is_empty() { "mixed" } else { &subtype }),
        params: params(fields.get(count + 1)),
        disposition,
        disposition_params,
        children,
        ..Part::default()
    }
}

fn params(value: Option<&Value>) -> Vec<(String, String)> {
    let values = value.map(Value::list).unwrap_or_default();
    values.as_chunks().0.iter().filter_map(|[name, value]| Some((name.text()?.to_ascii_lowercase(), value.text()?.to_string()))).collect()
}

fn disposition(value: Option<&Value>) -> (Option<String>, Vec<(String, String)>) {
    match value {
        Some(Value::List(fields)) => (fields.first().and_then(Value::text).map(|kind| kind.to_ascii_lowercase()), params(fields.get(1))),
        // Some servers send the bare word.
        Some(value) => (value.text().map(|kind| kind.to_ascii_lowercase()).filter(|kind| kind == "inline" || kind == "attachment"), Vec::new()),
        None => (None, Vec::new()),
    }
}

#[cfg(test)]
mod tests {
    use super::super::parse::values;
    use super::*;

    fn structure(text: &str) -> Part {
        parse(&values(text.as_bytes())[0]).unwrap()
    }

    #[test]
    fn numbers_the_parts_of_a_newsletter_with_an_attachment() {
        let part = structure(
            r#"((("text" "plain" ("charset" "utf-8") NIL NIL "quoted-printable" 120 4 NIL NIL NIL NIL)("text" "html" ("charset" "utf-8") NIL NIL "base64" 4096 60 NIL NIL NIL NIL) "alternative" ("boundary" "b2") NIL NIL NIL)("image" "png" ("name" "logo.png") "<logo@x>" NIL "base64" 900 NIL ("inline" ("filename" "logo.png")) NIL NIL) "related" ("boundary" "b1") NIL NIL NIL)"#,
        );
        assert_eq!(part.mime, "multipart/related");
        let leaves: Vec<_> = part.leaves().into_iter().map(|part| (part.section.as_str(), part.mime.as_str(), part.size)).collect();
        assert_eq!(leaves, [("1.1", "text/plain", 120), ("1.2", "text/html", 4096), ("2", "image/png", 900)]);
        let image = part.leaves()[2];
        assert_eq!((image.id.as_deref(), image.disposition.as_deref(), image.disposition_params[0].1.as_str()), (Some("logo@x"), Some("inline"), "logo.png"));
    }

    #[test]
    fn a_single_part_is_section_one() {
        let part = structure(r#"("TEXT" "PLAIN" ("CHARSET" "ISO-8859-2" "FORMAT" "flowed") NIL NIL "8BIT" 42 2)"#);
        assert_eq!((part.section.as_str(), part.mime.as_str(), part.param("charset"), part.encoding.as_str()), ("1", "text/plain", Some("ISO-8859-2"), "8bit"));
    }

    #[test]
    fn an_attached_message_is_one_part_with_its_subject() {
        let part = structure(
            r#"(("text" "plain" NIL NIL NIL "7bit" 5 1)("message" "rfc822" NIL NIL NIL "7bit" 800 ("Mon, 7 Dec 2026 10:00:00 +0100" "Faktura" NIL NIL NIL NIL NIL NIL NIL "<a@b>") ("text" "plain" NIL NIL NIL "7bit" 3 1) 20 NIL ("attachment" ("filename" "f.eml")) NIL) "mixed")"#,
        );
        let attached = part.leaves()[1];
        assert_eq!((attached.section.as_str(), attached.mime.as_str(), attached.subject.as_deref()), ("2", "message/rfc822", Some("Faktura")));
        assert_eq!(attached.disposition_params, [("filename".to_string(), "f.eml".to_string())]);
    }

    #[test]
    fn nonsense_is_none_or_harmless() {
        assert_eq!(parse(&Value::Nil), None);
        assert_eq!(parse(&Value::List(vec![])), None);
        structure("(NIL)");
        structure("((NIL) NIL)");
        structure(&format!("{}{}", "(".repeat(90), ")".repeat(90)).replacen("()", r#"("a" "b")"#, 1));
    }
}
