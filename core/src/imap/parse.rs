//! Reads what an IMAP server sends into a tree. It knows the syntax only: lists, strings, literals and atoms. Servers
//! bend the grammar in many ways, so what does not fit is kept as an atom and never fails the response around it.

use std::borrow::Cow;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Value {
    Nil,
    /// `EXISTS`, `\Seen`, `42`, `BODY[1.2]<0>`.
    Atom(String),
    /// A quoted string or a literal.
    Text(Vec<u8>),
    List(Vec<Value>),
}

impl Value {
    pub fn atom(&self) -> Option<&str> {
        match self {
            Value::Atom(atom) => Some(atom),
            _ => None,
        }
    }

    pub fn is(&self, atom: &str) -> bool {
        self.atom().is_some_and(|own| own.eq_ignore_ascii_case(atom))
    }

    /// An atom or a string; None for NIL and lists. Bytes outside UTF-8 become the replacement character.
    pub fn text(&self) -> Option<Cow<'_, str>> {
        match self {
            Value::Atom(atom) => Some(Cow::Borrowed(atom)),
            Value::Text(bytes) => Some(String::from_utf8_lossy(bytes)),
            _ => None,
        }
    }

    pub fn bytes(&self) -> Option<&[u8]> {
        match self {
            Value::Atom(atom) => Some(atom.as_bytes()),
            Value::Text(bytes) => Some(bytes),
            _ => None,
        }
    }

    pub fn list(&self) -> &[Value] {
        match self {
            Value::List(values) => values,
            _ => &[],
        }
    }

    pub fn number(&self) -> Option<u64> {
        self.text()?.parse().ok()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Ok,
    No,
    Bad,
    Bye,
    Preauth,
}

/// The bracketed code of a status line: its name in capitals and what follows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Code {
    pub name: String,
    pub values: Vec<Value>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Status {
    /// None for an untagged status, `* OK …`.
    pub tag: Option<String>,
    pub kind: Kind,
    pub code: Option<Code>,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Response {
    Status(Status),
    /// `+ …`: the server waits for the rest of the command.
    Continue(String),
    /// Everything else after `* `.
    Data(Vec<Value>),
}

/// How deep lists may nest. A real message structure stays under 20; a hostile one must not overflow the stack.
const DEPTH: usize = 100;

/// Parses one whole response, its literals included in place.
pub fn response(bytes: &[u8]) -> Response {
    let line = bytes.strip_suffix(b"\n").unwrap_or(bytes);
    let line = line.strip_suffix(b"\r").unwrap_or(line);
    if let Some(rest) = line.strip_prefix(b"+") {
        return Response::Continue(String::from_utf8_lossy(rest).trim().to_string());
    }
    let space = line.iter().position(|byte| *byte == b' ').unwrap_or(line.len());
    let (tag, rest) = (&line[..space], line.get(space + 1..).unwrap_or_default());
    let tag = (tag != b"*").then(|| String::from_utf8_lossy(tag).to_string());
    if let Some((kind, rest)) = kind(rest) {
        let (code, text) = code(rest);
        return Response::Status(Status { tag, kind, code, text });
    }
    Response::Data(values(rest))
}

/// Whether a line is a status line, whose text may end in `{5}` without a literal behind it.
pub fn is_status(line: &[u8]) -> bool {
    !line.starts_with(b"* ") || kind(&line[2..]).is_some()
}

fn kind(rest: &[u8]) -> Option<(Kind, &[u8])> {
    let end = rest.iter().position(|byte| matches!(byte, b' ' | b'\r' | b'\n')).unwrap_or(rest.len());
    let kind = match rest[..end].to_ascii_uppercase().as_slice() {
        b"OK" => Kind::Ok,
        b"NO" => Kind::No,
        b"BAD" => Kind::Bad,
        b"BYE" => Kind::Bye,
        b"PREAUTH" => Kind::Preauth,
        _ => return None,
    };
    Some((kind, rest.get(end + 1..).unwrap_or_default()))
}

fn code(rest: &[u8]) -> (Option<Code>, String) {
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).trim().to_string();
    let Some(inner) = rest.strip_prefix(b"[") else { return (None, text(rest)) };
    let mut quoted = false;
    let end = inner.iter().position(|byte| {
        quoted ^= *byte == b'"';
        *byte == b']' && !quoted
    });
    let Some(end) = end else { return (None, text(rest)) };
    let mut inside = values(&inner[..end]);
    if inside.is_empty() {
        return (None, text(&inner[end + 1..]));
    }
    let name = inside.remove(0).text().unwrap_or_default().to_ascii_uppercase();
    (Some(Code { name, values: inside }), text(&inner[end + 1..]))
}

/// The values in `bytes`, up to its end.
pub fn values(bytes: &[u8]) -> Vec<Value> {
    Reader { bytes, at: 0 }.values(0)
}

/// The length a line announces for the literal after it: `{42}` or `{42+}` at its end.
pub fn literal_length(line: &[u8]) -> Option<usize> {
    let line = line.strip_suffix(b"\n").unwrap_or(line);
    let line = line.strip_suffix(b"\r").unwrap_or(line).strip_suffix(b"}")?;
    let line = line.strip_suffix(b"+").unwrap_or(line);
    let open = line.iter().rposition(|byte| *byte == b'{')?;
    std::str::from_utf8(&line[open + 1..]).ok()?.parse().ok()
}

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl Reader<'_> {
    fn values(&mut self, depth: usize) -> Vec<Value> {
        let mut values = Vec::new();
        while let Some(byte) = self.bytes.get(self.at) {
            match byte {
                b' ' | b'\r' | b'\n' => self.at += 1,
                b')' => {
                    self.at += 1;
                    if depth > 0 {
                        break;
                    }
                }
                b'(' => {
                    self.at += 1;
                    // Past the limit the list's values join the one around it.
                    if depth < DEPTH {
                        values.push(Value::List(self.values(depth + 1)));
                    }
                }
                b'"' => values.push(self.quoted()),
                b'{' => values.push(self.literal().unwrap_or_else(|| self.atom())),
                // A literal8, `~{42}`.
                b'~' if self.bytes.get(self.at + 1) == Some(&b'{') => self.at += 1,
                _ => values.push(self.atom()),
            }
        }
        values
    }

    fn quoted(&mut self) -> Value {
        self.at += 1;
        let mut text = Vec::new();
        while let Some(byte) = self.bytes.get(self.at) {
            self.at += 1;
            match byte {
                b'"' => break,
                b'\\' => {
                    text.extend(self.bytes.get(self.at));
                    self.at += 1;
                }
                byte => text.push(*byte),
            }
        }
        Value::Text(text)
    }

    fn literal(&mut self) -> Option<Value> {
        let line = self.at + self.bytes[self.at..].iter().position(|byte| *byte == b'\n')?;
        let length = literal_length(&self.bytes[self.at..=line])?;
        // Only when the braces start here: `{` inside an atom does not reach this.
        let text = self.bytes.get(line + 1..line + 1 + length)?.to_vec();
        self.at = line + 1 + length;
        Some(Value::Text(text))
    }

    fn atom(&mut self) -> Value {
        let start = self.at;
        while let Some(byte) = self.bytes.get(self.at) {
            match byte {
                b' ' | b'(' | b')' | b'"' | b'\r' | b'\n' if self.at > start => break,
                // `BODY[HEADER.FIELDS (DATE FROM)]` is one atom.
                b'[' => {
                    let rest = &self.bytes[self.at..];
                    let line = rest.iter().position(|byte| *byte == b'\n').unwrap_or(rest.len());
                    self.at += rest[..line].iter().position(|byte| *byte == b']').unwrap_or(0) + 1;
                }
                _ => self.at += 1,
            }
        }
        let atom = String::from_utf8_lossy(&self.bytes[start..self.at]).to_string();
        if atom.eq_ignore_ascii_case("nil") { Value::Nil } else { Value::Atom(atom) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn atom(text: &str) -> Value {
        Value::Atom(text.into())
    }

    fn text(text: &str) -> Value {
        Value::Text(text.into())
    }

    #[test]
    fn reads_a_fetch_with_a_literal_in_the_middle() {
        let bytes = b"* 12 FETCH (UID 345 FLAGS (\\Seen $Forwarded) BODY[HEADER.FIELDS (DATE FROM)] {14}\r\nSubject: (a\"\r\n RFC822.SIZE 42)\r\n";
        let Response::Data(values) = response(bytes) else { panic!() };
        assert_eq!(values[..2], [atom("12"), atom("FETCH")]);
        let list = values[2].list();
        assert_eq!(list[..2], [atom("UID"), atom("345")]);
        assert_eq!(list[3], Value::List(vec![atom("\\Seen"), atom("$Forwarded")]));
        assert_eq!(list[4], atom("BODY[HEADER.FIELDS (DATE FROM)]"));
        assert_eq!(list[5], text("Subject: (a\"\r\n"));
        assert_eq!(list[7].number(), Some(42));
    }

    #[test]
    fn reads_status_lines_with_their_codes() {
        let status = |line: &str| match response(line.as_bytes()) {
            Response::Status(status) => status,
            other => panic!("{other:?}"),
        };
        let copied = status("A7 OK [COPYUID 38505 304,319:320 3956:3958] Done\r\n");
        assert_eq!((copied.tag.as_deref(), copied.kind, copied.text.as_str()), (Some("A7"), Kind::Ok, "Done"));
        let code = copied.code.unwrap();
        assert_eq!((code.name.as_str(), code.values), ("COPYUID", vec![atom("38505"), atom("304,319:320"), atom("3956:3958")]));
        let flags = status("* OK [PERMANENTFLAGS (\\Deleted \\*)] Limited\r\n").code.unwrap();
        assert_eq!(flags.values, [Value::List(vec![atom("\\Deleted"), atom("\\*")])]);
        let no = status("A2 NO [AUTHENTICATIONFAILED] Invalid credentials (Failure)\r\n");
        assert_eq!((no.kind, no.code.unwrap().name.as_str(), no.text.as_str()), (Kind::No, "AUTHENTICATIONFAILED", "Invalid credentials (Failure)"));
        assert_eq!(status("* BYE\r\n").kind, Kind::Bye);
        assert_eq!(status("A1 OK\r\n").text, "");
        assert_eq!(response(b"+ idling\r\n"), Response::Continue("idling".into()));
        assert_eq!(response(b"+\r\n"), Response::Continue("".into()));
    }

    #[test]
    fn nil_quotes_and_escapes() {
        assert_eq!(values(br#"(NIL "a \"b\" \\" nil "") "/""#), [Value::List(vec![Value::Nil, text(r#"a "b" \"#), Value::Nil, text("")]), text("/")]);
    }

    #[test]
    fn a_broken_response_never_loops_or_panics() {
        for line in ["* (", "* )", "* \"abc", "* {5}\r\nab", "* {99999999999999999999}\r\n", "* [", "* ((((", "* a[b c", "*", "", "+", "* ~{3}\r\nabc", "* OK [", "* OK []", "* OK [A \"]"] {
            response(line.as_bytes());
        }
        let deep = format!("* {}", "(".repeat(100_000));
        response(deep.as_bytes());
        // Every prefix of a real answer, as a cut connection leaves it.
        let whole = b"* 1 FETCH (UID 1 BODY[] {3}\r\nabc BODYSTRUCTURE ((\"TEXT\" \"PLAIN\" NIL)) FLAGS (\\Seen))\r\n";
        for end in 0..whole.len() {
            response(&whole[..end]);
        }
    }

    #[test]
    fn a_literal_length_is_only_at_the_end_of_a_line() {
        assert_eq!(literal_length(b"* 1 FETCH (BODY[] {42}\r\n"), Some(42));
        assert_eq!(literal_length(b"{42+}\r\n"), Some(42));
        assert_eq!(literal_length(b"* OK {42} more\r\n"), None);
        assert_eq!(literal_length(b"{x}\r\n"), None);
        assert!(is_status(b"* OK text {5}\r\n") && is_status(b"A1 NO {5}\r\n") && !is_status(b"* LIST () NIL {5}\r\n"));
    }
}
