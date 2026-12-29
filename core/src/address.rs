use std::fmt;

use serde::{Deserialize, Serialize};

/// A mailbox: `Jan Kowalski <jan@example.com>`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Address {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    pub email: String,
}

impl Address {
    pub fn new(name: impl Into<String>, email: impl Into<String>) -> Address {
        Address { name: name.into(), email: email.into() }
    }

    /// The name, or the address when there is none.
    pub fn display(&self) -> &str {
        if self.name.trim().is_empty() { &self.email } else { &self.name }
    }

    /// The first name for a list of several people: `Jan` for `Jan Kowalski`, `jan` for `jan@example.com`.
    pub fn short(&self) -> &str {
        let name = self.name.trim();
        if name.is_empty() {
            return self.email.split('@').next().unwrap_or(&self.email);
        }
        // `Kowalski, Jan` puts the first name last.
        let first = name.split_once(',').map_or(name, |(_, first)| first.trim());
        first.split_whitespace().next().filter(|first| first.chars().count() > 1).unwrap_or(name)
    }

    pub fn same(&self, other: &str) -> bool {
        self.email.eq_ignore_ascii_case(other)
    }
}

/// As a header writes it, but in Unicode: the name is quoted when it holds a character with a meaning of its own.
impl fmt::Display for Address {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = self.name.trim();
        if name.is_empty() {
            return f.write_str(&self.email);
        }
        if name.contains(['"', '\\', ',', ';', ':', '<', '>', '(', ')', '@', '[', ']']) {
            write!(f, "\"{}\" <{}>", name.replace('\\', "\\\\").replace('"', "\\\""), self.email)
        } else {
            write!(f, "{name} <{}>", self.email)
        }
    }
}

/// The local part and the domain of an address someone can write to, or None.
pub fn split(email: &str) -> Option<(&str, &str)> {
    let (local, domain) = email.rsplit_once('@')?;
    let plain = |text: &str| !text.is_empty() && !text.chars().any(|c| c.is_whitespace() || c.is_control() || matches!(c, '<' | '>' | ',' | ';' | '"' | '(' | ')' | '@'));
    let host = domain.split('.').all(|label| !label.is_empty() && !label.starts_with('-') && !label.ends_with('-'));
    // `user@localhost` is a real address on a test server, so one label is enough.
    (plain(local) && plain(domain) && host && !local.starts_with('.') && !local.ends_with('.')).then_some((local, domain))
}

pub fn valid(email: &str) -> bool {
    split(email).is_some()
}

/// The domain as DNS and SMTP know it: lower case, and punycode for `żółw.pl`.
pub fn ascii_domain(domain: &str) -> String {
    match url::Host::parse(domain) {
        Ok(host) => host.to_string(),
        Err(_) => domain.to_ascii_lowercase(),
    }
}

/// Reads what someone typed or pasted into a recipient field: addresses separated by commas, semicolons or lines, each
/// with an optional name. What is not an address comes back as text in the second list.
pub fn parse_list(text: &str) -> (Vec<Address>, Vec<String>) {
    let (mut found, mut rest) = (Vec::new(), Vec::new());
    for entry in entries(text) {
        let entry = entry.trim();
        if entry.is_empty() {
            continue;
        }
        match parse(entry) {
            Some(address) => found.push(address),
            // Addresses pasted from a column or a sentence have only spaces between them.
            None if entry.split_whitespace().count() > 1 && entry.split_whitespace().all(valid) => found.extend(entry.split_whitespace().map(|email| Address::new("", email))),
            None => rest.push(entry.to_string()),
        }
    }
    (found, rest)
}

/// One address: `jan@example.com`, `Jan <jan@example.com>`, `"Kowalski, Jan" <jan@example.com>`, `mailto:jan@example.com`,
/// and with the name beside it.
pub fn parse(text: &str) -> Option<Address> {
    let text = text.trim();
    if let Some(open) = text.rfind('<') {
        let email = text[open + 1..].strip_suffix('>')?.trim();
        return valid(email).then(|| Address::new(unquote(&text[..open]), email));
    }
    let email = text.strip_prefix("mailto:").unwrap_or(text);
    if valid(email) {
        return Some(Address::new("", email));
    }
    // `Jan Kowalski jan@example.com` from a signature, `jan@example.com (Jan Kowalski)` from an old list. Other words
    // before an address are a sentence and no name.
    let (name, email) = match text.strip_suffix(')').and_then(|text| text.split_once('(')) {
        Some((email, name)) => (name, email.trim_end()),
        None => text.rsplit_once(char::is_whitespace).filter(|(name, _)| name.split_whitespace().all(|word| word.starts_with(char::is_uppercase)))?,
    };
    (valid(email) && !name.contains('@')).then(|| Address::new(name.trim(), email))
}

fn unquote(name: &str) -> String {
    let name = name.trim();
    let Some(quoted) = name.strip_prefix('"').and_then(|name| name.strip_suffix('"')) else { return name.to_string() };
    let mut text = String::with_capacity(quoted.len());
    let mut chars = quoted.chars();
    while let Some(c) = chars.next() {
        text.extend(if c == '\\' { chars.next() } else { Some(c) });
    }
    text
}

/// Splits at commas, semicolons and line ends that are outside quotes and angle brackets.
fn entries(text: &str) -> Vec<&str> {
    let (mut entries, mut start, mut quoted, mut angle, mut escaped) = (Vec::new(), 0, false, false, false);
    for (at, c) in text.char_indices() {
        if std::mem::take(&mut escaped) {
            continue;
        }
        match c {
            '\\' if quoted => escaped = true,
            '"' => quoted = !quoted,
            '<' if !quoted => angle = true,
            '>' if !quoted => angle = false,
            '\n' | '\r' => {
                entries.push(&text[start..at]);
                (start, quoted, angle) = (at + 1, false, false);
            }
            ',' | ';' if !quoted && !angle => {
                entries.push(&text[start..at]);
                start = at + 1;
            }
            _ => {}
        }
    }
    entries.push(&text[start..]);
    entries
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_people_paste_into_a_recipient_field() {
        let (found, rest) = parse_list("jan@example.com; \"Kowalski, Anna\" <anna@example.com>,\nPiotr Nowak <piotr@example.com>, nobody, mailto:ola@example.com");
        let shown: Vec<String> = found.iter().map(Address::to_string).collect();
        assert_eq!(shown, ["jan@example.com", "\"Kowalski, Anna\" <anna@example.com>", "Piotr Nowak <piotr@example.com>", "ola@example.com"]);
        assert_eq!(rest, ["nobody"]);
        assert_eq!(parse_list("a@example.com b@example.com").0.len(), 2);
        let (found, rest) = parse_list("Jan Kowalski jan@example.com, ola@example.com (Ola Nowak), write to me@example.com");
        assert_eq!(found, [Address::new("Jan Kowalski", "jan@example.com"), Address::new("Ola Nowak", "ola@example.com")]);
        assert_eq!(rest, ["write to me@example.com"]);
    }

    #[test]
    fn tells_an_address_from_text() {
        for good in ["a@b.pl", "first.last+tag@sub.example.com", "user@localhost", "józek@żółw.pl", "o'neil@example.com"] {
            assert!(valid(good), "{good}");
        }
        for bad in ["", "a", "@b.pl", "a@", "a@b..pl", "a b@c.pl", "a@-b.pl", ".a@b.pl", "a@b@c.pl"] {
            assert!(!valid(bad), "{bad}");
        }
    }

    #[test]
    fn a_name_survives_being_written_and_read_again() {
        for name in ["Jan \"Janek\" Kowalski", "Kowalski, Jan", "Żółć Gęślą", "back\\slash"] {
            let address = Address::new(name, "jan@example.com");
            assert_eq!(parse(&address.to_string()), Some(address));
        }
    }

    #[test]
    fn a_short_name_is_the_first_name() {
        assert_eq!(Address::new("Jan Kowalski", "j@example.com").short(), "Jan");
        assert_eq!(Address::new("Kowalski, Jan", "j@example.com").short(), "Jan");
        assert_eq!(Address::new("", "jan.kowalski@example.com").short(), "jan.kowalski");
        assert_eq!(Address::new("X Corp", "x@example.com").short(), "X Corp");
    }

    #[test]
    fn a_unicode_domain_becomes_punycode() {
        assert_eq!(ascii_domain("Żółw.PL"), "xn--w-uga1v8h.pl");
        assert_eq!(ascii_domain("Example.com"), "example.com");
    }
}
