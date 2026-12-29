//! An IMAP client (RFC 3501 and 9051) for one connection. It blocks; the sync engine gives each connection a thread.

pub mod parse;
pub mod structure;
pub mod utf7;

use std::collections::HashSet;
use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;

use crate::error::{Error, Reason, Result, Said};
use crate::net::{Accepted, Closer, REPLY_TIMEOUT, Stream};
use crate::provider::{Security, Server};
use crate::query::Query;
use parse::{Code, Kind, Response, Status, Value};
use structure::Part;

/// What proves the user's identity to a mail server.
#[derive(Clone, PartialEq, Eq)]
pub enum Secret {
    Password(String),
    /// An OAuth access token, sent as XOAUTH2.
    Token(String),
}

/// A command under construction: its text and the literals between.
struct Command(Vec<Piece>);

enum Piece {
    Text(String),
    Literal(Vec<u8>),
}

impl Command {
    fn new(text: impl Into<String>) -> Command {
        Command(vec![Piece::Text(text.into())])
    }

    fn raw(mut self, text: &str) -> Command {
        match self.0.last_mut() {
            Some(Piece::Text(own)) => own.push_str(text),
            _ => self.0.push(Piece::Text(text.into())),
        }
        self
    }

    /// A string argument after a space: quoted when it can be, else a literal.
    fn string(self, text: &str) -> Command {
        let command = self.raw(" ");
        if text.bytes().all(|byte| (b' '..=b'~').contains(&byte)) && text.len() < 1000 {
            command.raw(&format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\"")))
        } else {
            command.literal(text.as_bytes().to_vec())
        }
    }

    fn literal(mut self, bytes: Vec<u8>) -> Command {
        self.0.push(Piece::Literal(bytes));
        self
    }
}

/// A finished command: its own code and the codes of the untagged lines before it.
#[derive(Debug, Default)]
struct Done {
    codes: Vec<Code>,
}

impl Done {
    fn code(&self, name: &str) -> Option<&Code> {
        self.codes.iter().find(|code| code.name == name)
    }

    fn number(&self, name: &str) -> Option<u64> {
        self.code(name)?.values.first()?.number()
    }
}

/// A folder as LIST names it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listed {
    /// As the server spells it, modified UTF-7 included.
    pub path: String,
    pub delimiter: Option<char>,
    /// `\Sent`, `\HasChildren`, in the server's case.
    pub attributes: Vec<String>,
}

impl Listed {
    pub fn has(&self, attribute: &str) -> bool {
        self.attributes.iter().any(|own| own.eq_ignore_ascii_case(attribute))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FolderStatus {
    pub messages: u32,
    pub unseen: u32,
    pub uid_next: u32,
    pub uid_validity: u32,
    pub modseq: Option<u64>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Selected {
    pub path: String,
    pub messages: u32,
    pub uid_next: u32,
    pub uid_validity: u32,
    /// None when the folder keeps no change counter.
    pub modseq: Option<u64>,
    pub read_only: bool,
    /// The flags the folder can keep; empty when the server did not say.
    pub permanent_flags: Vec<String>,
}

impl Selected {
    /// Whether a STORE of keyword `flag` lasts.
    pub fn keeps(&self, flag: &str) -> bool {
        self.permanent_flags.is_empty() || self.permanent_flags.iter().any(|own| own == "\\*" || own.eq_ignore_ascii_case(flag))
    }
}

/// What a FETCH answered about one message; only what was asked for is set.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Fetched {
    pub uid: u32,
    pub flags: Option<Vec<String>>,
    pub internal_date: Option<i64>,
    pub size: Option<u64>,
    pub modseq: Option<u64>,
    pub structure: Option<Part>,
    /// The bodies by section, `BODY[1.2]` under `1.2`.
    pub sections: Vec<(String, Vec<u8>)>,
    pub google_thread: Option<u64>,
}

impl Fetched {
    pub fn section(&self, name: &str) -> Option<&[u8]> {
        self.sections.iter().find(|(own, _)| own.eq_ignore_ascii_case(name)).map(|(_, bytes)| bytes.as_slice())
    }
}

pub struct Client {
    stream: BufReader<Stream>,
    tag: u32,
    capabilities: HashSet<String>,
    pub selected: Option<Selected>,
    /// The response being read; a read that timed out goes on where it stopped.
    pending: Vec<u8>,
    line_start: usize,
    literal_left: usize,
    trace: bool,
}

/// The longest response taken in: a message with its attachments. Past it the server is broken or hostile.
const LONGEST: usize = 512 << 20;

impl Client {
    /// Connects and reads the greeting; the connection is encrypted when this returns unless `server` is `Plain`.
    pub fn connect(server: &Server, accepted: &Accepted) -> Result<Client> {
        let mut client = Client::over(Stream::connect(server, accepted)?);
        client.greeting()?;
        if server.security == Security::StartTls {
            if !client.can("STARTTLS") {
                return Err(Error::Refused(Reason::NoEncryption(server.host.clone(), server.port).into()));
            }
            client.run(Command::new("STARTTLS"))?;
            // Whatever came with the answer was not encrypted, so none of it counts.
            let stream = client.stream.into_inner().secure(&server.host, accepted)?;
            client = Client::over(stream);
            client.ask_capabilities()?;
        }
        Ok(client)
    }

    fn over(stream: Stream) -> Client {
        Client {
            stream: BufReader::with_capacity(64 << 10, stream),
            tag: 0,
            capabilities: HashSet::new(),
            selected: None,
            pending: Vec::new(),
            line_start: 0,
            literal_left: 0,
            trace: std::env::var_os("BETTERLETTER_TRACE").is_some(),
        }
    }

    pub fn closer(&self) -> Result<Closer> {
        self.stream.get_ref().closer()
    }

    pub fn can(&self, capability: &str) -> bool {
        self.capabilities.contains(&capability.to_ascii_uppercase())
    }

    fn greeting(&mut self) -> Result<()> {
        match self.response()? {
            Response::Status(Status { kind: Kind::Ok | Kind::Preauth, code, .. }) => {
                if !self.learn(code.as_ref()) {
                    self.ask_capabilities()?;
                }
                Ok(())
            }
            Response::Status(Status { text, .. }) => Err(hung_up(text)),
            _ => Err(Error::Protocol(Reason::NotMail("IMAP".into()).into())),
        }
    }

    /// Takes the capabilities out of a code; false when it carries none.
    fn learn(&mut self, code: Option<&Code>) -> bool {
        let Some(code) = code.filter(|code| code.name == "CAPABILITY") else { return false };
        self.capabilities = code.values.iter().filter_map(Value::text).map(|name| name.to_ascii_uppercase()).collect();
        true
    }

    fn ask_capabilities(&mut self) -> Result<()> {
        let mut names = HashSet::new();
        self.each(Command::new("CAPABILITY"), &mut |values| {
            if values.first().is_some_and(|name| name.is("CAPABILITY")) {
                names.extend(values[1..].iter().filter_map(Value::text).map(|name| name.to_ascii_uppercase()));
            }
        })?;
        self.capabilities = names;
        Ok(())
    }

    /// Signs in and learns what the server can do for a signed-in user.
    pub fn sign_in(&mut self, user: &str, secret: &Secret) -> Result<()> {
        let done = match secret {
            Secret::Token(token) => self.authenticate("XOAUTH2", format!("user={user}\x01auth=Bearer {token}\x01\x01").as_bytes()),
            Secret::Password(password) if self.can("AUTH=PLAIN") => self.authenticate("PLAIN", format!("\0{user}\0{password}").as_bytes()),
            Secret::Password(_) if self.can("LOGINDISABLED") => Err(Error::Refused(Reason::NoPasswords.into())),
            Secret::Password(password) => self.run(Command::new("LOGIN").string(user).string(password)),
        };
        let done = done.map_err(|error| match error {
            Error::Refused(text) => Error::SignIn(text),
            other => other,
        })?;
        let known = done.codes.iter().any(|code| self.learn(Some(code)));
        if !known {
            self.ask_capabilities()?;
        }
        // Some servers, NetEase's among them, open no folder for a client that did not say its name.
        if self.can("ID") {
            let _ = self.run(Command::new(format!("ID (\"name\" \"BetterLetter\" \"version\" \"{}\")", env!("CARGO_PKG_VERSION"))));
        }
        Ok(())
    }

    fn authenticate(&mut self, mechanism: &str, answer: &[u8]) -> Result<Done> {
        let answer = BASE64.encode(answer);
        let at_once = self.can("SASL-IR");
        let tag = self.next_tag();
        let line = if at_once { format!("{tag} AUTHENTICATE {mechanism} {answer}\r\n") } else { format!("{tag} AUTHENTICATE {mechanism}\r\n") };
        self.note(">", &format!("{tag} AUTHENTICATE {mechanism} …"));
        self.write(line.as_bytes())?;
        let (mut done, mut sent) = (Done::default(), at_once);
        loop {
            match self.response()? {
                // After the answer a second `+` carries the reason of an OAuth refusal; an empty line asks for the NO.
                Response::Continue(_) if sent => self.write(b"\r\n")?,
                Response::Continue(_) => {
                    self.write(format!("{answer}\r\n").as_bytes())?;
                    sent = true;
                }
                Response::Status(status) => {
                    if self.settle(&tag, status, &mut done)? {
                        return Ok(done);
                    }
                }
                Response::Data(values) => {
                    if values.first().is_some_and(|name| name.is("CAPABILITY")) {
                        done.codes.push(Code { name: "CAPABILITY".into(), values: values[1..].to_vec() });
                    }
                }
            }
        }
    }

    fn next_tag(&mut self) -> String {
        self.tag += 1;
        format!("P{}", self.tag)
    }

    fn note(&self, direction: &str, text: &str) {
        if self.trace {
            let text: String = text.chars().take(400).collect();
            eprintln!("imap {direction} {}", text.trim_end().escape_debug());
        }
    }

    fn write(&mut self, bytes: &[u8]) -> Result<()> {
        self.stream.get_mut().write_all(bytes)?;
        self.stream.get_mut().flush()?;
        Ok(())
    }

    /// Books a status line; true when it ends command `tag` well.
    fn settle(&mut self, tag: &str, status: Status, done: &mut Done) -> Result<bool> {
        let Status { tag: own, kind, code, text } = status;
        let refused = || Said::from(if text.is_empty() { code.as_ref().map(|code| code.name.clone()).unwrap_or_default() } else { text.clone() });
        if own.as_deref() == Some(tag) {
            return match kind {
                Kind::Ok => {
                    done.codes.extend(code);
                    Ok(true)
                }
                _ if passes(code.as_ref(), &text) => Err(Error::Offline(refused())),
                _ => Err(Error::Refused(refused())),
            };
        }
        if kind == Kind::Bye {
            return Err(hung_up(text));
        }
        // An untagged BAD without a tagged answer behind it would wait forever; the read's timeout ends that.
        done.codes.extend(code);
        Ok(false)
    }

    fn run(&mut self, command: Command) -> Result<Done> {
        self.each(command, &mut |_| {})
    }

    /// Runs a command and hands `each` every untagged answer as it comes, so a long one is not held whole.
    fn each(&mut self, command: Command, each: &mut dyn FnMut(Vec<Value>)) -> Result<Done> {
        let tag = self.next_tag();
        let mut line = format!("{tag} ").into_bytes();
        let mut done = Done::default();
        for piece in command.0 {
            match piece {
                Piece::Text(text) => {
                    let secret = text.starts_with("LOGIN");
                    self.note(">", &if secret { format!("{tag} LOGIN …") } else { format!("{tag} {text}") });
                    line.extend(text.into_bytes());
                }
                Piece::Literal(bytes) => {
                    let at_once = self.can("LITERAL+") || (self.can("LITERAL-") && bytes.len() <= 4096);
                    line.extend(format!("{{{}{}}}\r\n", bytes.len(), if at_once { "+" } else { "" }).into_bytes());
                    if !at_once {
                        self.write(&std::mem::take(&mut line))?;
                        self.wait_to_go_on(&tag, &mut done, each)?;
                    }
                    line.extend(bytes);
                }
            }
        }
        line.extend(b"\r\n");
        self.write(&line)?;
        loop {
            match self.response()? {
                Response::Data(values) => each(values),
                Response::Status(status) => {
                    if self.settle(&tag, status, &mut done)? {
                        return Ok(done);
                    }
                }
                Response::Continue(_) => {}
            }
        }
    }

    /// Reads up to the `+` that lets a literal follow. A refusal ends the command instead.
    fn wait_to_go_on(&mut self, tag: &str, done: &mut Done, each: &mut dyn FnMut(Vec<Value>)) -> Result<()> {
        loop {
            match self.response()? {
                Response::Continue(_) => return Ok(()),
                Response::Data(values) => each(values),
                Response::Status(status) => {
                    if self.settle(tag, status, done)? {
                        return Err(Error::Protocol(Reason::Garbled("it came before the command was over".into()).into()));
                    }
                }
            }
        }
    }

    /// Reads one response. After a timeout the next call goes on with the same one.
    fn response(&mut self) -> Result<Response> {
        loop {
            if self.literal_left > 0 {
                let before = self.pending.len();
                let read = (&mut self.stream).take(self.literal_left as u64).read_to_end(&mut self.pending);
                self.literal_left -= self.pending.len() - before;
                read?;
                if self.literal_left > 0 {
                    return Err(std::io::Error::from(std::io::ErrorKind::UnexpectedEof).into());
                }
                self.line_start = self.pending.len();
            }
            self.stream.read_until(b'\n', &mut self.pending)?;
            if !self.pending.ends_with(b"\n") {
                return Err(std::io::Error::from(std::io::ErrorKind::UnexpectedEof).into());
            }
            let line = &self.pending[self.line_start..];
            if let Some(length) = parse::literal_length(line).filter(|_| !parse::is_status(&self.pending)) {
                if length.saturating_add(self.pending.len()) > LONGEST {
                    return Err(Error::Protocol(Reason::Garbled(format!("{length} bytes at once")).into()));
                }
                self.literal_left = length;
                self.line_start = self.pending.len();
                continue;
            }
            self.line_start = 0;
            let bytes = std::mem::take(&mut self.pending);
            if self.trace {
                self.note("<", &String::from_utf8_lossy(&bytes[..bytes.len().min(600)]));
            }
            // Blank lines between responses mean nothing.
            if bytes.iter().all(u8::is_ascii_whitespace) {
                continue;
            }
            return Ok(parse::response(&bytes));
        }
    }

    /// Every folder the user sees, with special-use attributes where the server knows them.
    pub fn list(&mut self) -> Result<Vec<Listed>> {
        let command = if self.can("SPECIAL-USE") && self.can("LIST-EXTENDED") { "LIST \"\" \"*\" RETURN (SPECIAL-USE)" } else { "LIST \"\" \"*\"" };
        let mut folders = Vec::new();
        self.each(Command::new(command), &mut |values| folders.extend(listed(&values)))?;
        // Old servers list a folder twice when two namespaces overlap.
        let mut seen = HashSet::new();
        folders.retain(|folder: &Listed| seen.insert(folder.path.clone()));
        Ok(folders)
    }

    /// The prefix and delimiter of the user's own folders, such as `INBOX.` and `.`.
    pub fn namespace(&mut self) -> Result<(String, Option<char>)> {
        if !self.can("NAMESPACE") {
            return Ok((String::new(), None));
        }
        let mut own = (String::new(), None);
        self.each(Command::new("NAMESPACE"), &mut |values| {
            if let Some(first) = values.get(1).and_then(|own| own.list().first()).filter(|_| values[0].is("NAMESPACE")) {
                let fields = first.list();
                own = (fields.first().and_then(Value::text).unwrap_or_default().to_string(), delimiter(fields.get(1)));
            }
        })?;
        Ok(own)
    }

    pub fn status(&mut self, path: &str) -> Result<FolderStatus> {
        let items = if self.can("CONDSTORE") { "MESSAGES UNSEEN UIDNEXT UIDVALIDITY HIGHESTMODSEQ" } else { "MESSAGES UNSEEN UIDNEXT UIDVALIDITY" };
        let mut status = FolderStatus::default();
        self.each(Command::new("STATUS").string(path).raw(&format!(" ({items})")), &mut |values| {
            let Some(list) = values.last().filter(|_| values[0].is("STATUS")).map(Value::list) else { return };
            for [name, value] in list.as_chunks().0 {
                let number = value.number().unwrap_or(0);
                match name.atom().unwrap_or_default().to_ascii_uppercase().as_str() {
                    "MESSAGES" => status.messages = number as u32,
                    "UNSEEN" => status.unseen = number as u32,
                    "UIDNEXT" => status.uid_next = number as u32,
                    "UIDVALIDITY" => status.uid_validity = number as u32,
                    "HIGHESTMODSEQ" => status.modseq = Some(number).filter(|modseq| *modseq > 0),
                    _ => {}
                }
            }
        })?;
        Ok(status)
    }

    /// Opens a folder; a folder already open is opened again, which brings its counters up to date.
    pub fn select(&mut self, path: &str) -> Result<Selected> {
        let mut selected = Selected { path: path.to_string(), ..Selected::default() };
        let command = Command::new("SELECT").string(path).raw(if self.can("CONDSTORE") { " (CONDSTORE)" } else { "" });
        self.selected = None;
        let done = self.each(command, &mut |values| {
            if values.get(1).is_some_and(|name| name.is("EXISTS")) {
                selected.messages = values[0].number().unwrap_or(0) as u32;
            }
        })?;
        selected.uid_next = done.number("UIDNEXT").unwrap_or(0) as u32;
        selected.uid_validity = done.number("UIDVALIDITY").unwrap_or(0) as u32;
        selected.modseq = done.number("HIGHESTMODSEQ").filter(|modseq| *modseq > 0);
        selected.read_only = done.code("READ-ONLY").is_some();
        selected.permanent_flags =
            done.code("PERMANENTFLAGS").and_then(|code| code.values.first()).map(|flags| flags.list().iter().filter_map(Value::text).map(|flag| flag.to_string()).collect()).unwrap_or_default();
        self.selected = Some(selected.clone());
        Ok(selected)
    }

    /// Opens `path` unless it is open.
    pub fn enter(&mut self, path: &str) -> Result<Selected> {
        match &self.selected {
            Some(selected) if selected.path == path => Ok(selected.clone()),
            _ => self.select(path),
        }
    }

    /// The UIDs that match `criteria`, ascending.
    pub fn search(&mut self, criteria: &str) -> Result<Vec<u32>> {
        // Ranges in place of a hundred thousand numbers.
        let short = if self.can("ESEARCH") { "RETURN (ALL) " } else { "" };
        self.find(Command::new(format!("UID SEARCH {short}{criteria}")))
    }

    /// The UIDs of messages whose header `name` holds `value`.
    pub fn search_header(&mut self, name: &str, value: &str) -> Result<Vec<u32>> {
        self.find(Command::new(format!("UID SEARCH HEADER {name}")).string(value))
    }

    /// The UIDs of messages that fit `query`; Gmail gets its own query language.
    pub fn search_query(&mut self, query: &Query) -> Result<Vec<u32>> {
        let gmail = self.can("X-GM-EXT-1");
        let pieces = if gmail { vec![("X-GM-RAW".to_string(), Some(query.gmail()))] } else { query.criteria() };
        if pieces.is_empty() {
            return Ok(Vec::new());
        }
        let ascii = pieces.iter().all(|(_, text)| text.as_ref().is_none_or(|text| text.is_ascii()));
        let mut command = Command::new(format!("UID SEARCH{}", if ascii { "" } else { " CHARSET UTF-8" }));
        for (key, text) in pieces {
            command = command.raw(&format!(" {key}"));
            if let Some(text) = text {
                command = command.string(&text);
            }
        }
        self.find(command)
    }

    fn find(&mut self, command: Command) -> Result<Vec<u32>> {
        let mut uids: Vec<u32> = Vec::new();
        self.each(command, &mut |values| match values.first() {
            Some(name) if name.is("SEARCH") => uids.extend(values[1..].iter().filter_map(Value::number).map(|uid| uid as u32)),
            Some(name) if name.is("ESEARCH") => {
                if let Some(at) = values.iter().position(|value| value.is("ALL")) {
                    uids.extend(values.get(at + 1).and_then(Value::text).map(|set| expand(&set)).unwrap_or_default());
                }
            }
            _ => {}
        })?;
        uids.sort_unstable();
        uids.dedup();
        Ok(uids)
    }

    /// Fetches `items` of the messages in `set`, one answer at a time.
    pub fn fetch(&mut self, set: &str, items: &str, each: &mut dyn FnMut(Fetched)) -> Result<()> {
        self.each(Command::new(format!("UID FETCH {set} {items}")), &mut |values| {
            // An answer without a UID is a flag change the server mentions on its own.
            if let Some(fetched) = fetched(&values).filter(|fetched| fetched.uid > 0) {
                each(fetched);
            }
        })?;
        Ok(())
    }

    /// One section of one message, its MIME encoding still on; `""` is the whole message.
    pub fn section(&mut self, uid: u32, section: &str) -> Result<Option<Vec<u8>>> {
        let mut found = None;
        self.fetch(&uid.to_string(), &format!("(UID BODY.PEEK[{section}])"), &mut |fetched| {
            if fetched.uid == uid {
                found = fetched.sections.into_iter().next().map(|(_, bytes)| bytes);
            }
        })?;
        Ok(found)
    }

    /// Adds or removes `flags` on `uids`.
    pub fn store(&mut self, uids: &[u32], add: bool, flags: &[&str]) -> Result<()> {
        for set in sets(uids) {
            self.run(Command::new(format!("UID STORE {set} {}FLAGS.SILENT ({})", if add { '+' } else { '-' }, flags.join(" "))))?;
        }
        Ok(())
    }

    /// Moves `uids` to `path`; what comes back pairs the old UIDs with the new ones, as far as the server says.
    pub fn move_to(&mut self, uids: &[u32], path: &str) -> Result<Vec<(u32, u32)>> {
        let mut moved = Vec::new();
        for set in sets(uids) {
            if self.can("MOVE") {
                let done = self.run(Command::new(format!("UID MOVE {set}")).string(path))?;
                moved.extend(copied(&done));
            } else {
                let done = self.run(Command::new(format!("UID COPY {set}")).string(path))?;
                moved.extend(copied(&done));
                self.run(Command::new(format!("UID STORE {set} +FLAGS.SILENT (\\Deleted)")))?;
                self.expunge(&set)?;
            }
        }
        Ok(moved)
    }

    /// Copies `uids` to `path`; what comes back pairs their UIDs with those of the copies.
    pub fn copy_to(&mut self, uids: &[u32], path: &str) -> Result<Vec<(u32, u32)>> {
        let mut made = Vec::new();
        for set in sets(uids) {
            made.extend(copied(&self.run(Command::new(format!("UID COPY {set}")).string(path))?));
        }
        Ok(made)
    }

    /// Storage used and allowed for the mailbox, in bytes, where the server counts it (RFC 9208).
    pub fn quota(&mut self) -> Result<Option<(u64, u64)>> {
        if !self.can("QUOTA") {
            return Ok(None);
        }
        let mut found = None;
        self.each(Command::new("GETQUOTAROOT INBOX"), &mut |values| {
            if let [name, _, resources, ..] = &values[..]
                && name.is("QUOTA")
            {
                for resource in resources.list().chunks(3) {
                    if let [kind, used, limit] = resource
                        && kind.is("STORAGE")
                    {
                        found = used.number().zip(limit.number()).map(|(used, limit)| (used * 1024, limit * 1024));
                    }
                }
            }
        })?;
        Ok(found)
    }

    /// Deletes `uids` for good.
    pub fn delete(&mut self, uids: &[u32]) -> Result<()> {
        for set in sets(uids) {
            self.run(Command::new(format!("UID STORE {set} +FLAGS.SILENT (\\Deleted)")))?;
            self.expunge(&set)?;
        }
        Ok(())
    }

    pub fn mark_all_read(&mut self) -> Result<()> {
        self.run(Command::new("UID STORE 1:* +FLAGS.SILENT (\\Seen)")).map(|_| ())
    }

    /// Deletes everything in the open folder.
    pub fn empty(&mut self) -> Result<()> {
        self.run(Command::new("UID STORE 1:* +FLAGS.SILENT (\\Deleted)"))?;
        self.run(Command::new("EXPUNGE")).map(|_| ())
    }

    /// Without UIDPLUS the server can only drop every message marked as deleted, which is what the mark asks for anyway.
    fn expunge(&mut self, set: &str) -> Result<()> {
        self.run(Command::new(if self.can("UIDPLUS") { format!("UID EXPUNGE {set}") } else { "EXPUNGE".to_string() }))?;
        Ok(())
    }

    /// Files `message` in `path`; its UID there when the server says it.
    pub fn append(&mut self, path: &str, flags: &[&str], date: i64, message: Vec<u8>) -> Result<Option<u32>> {
        let command = Command::new("APPEND").string(path).raw(&format!(" ({}) \"{}\" ", flags.join(" "), internal_date(date))).literal(message);
        let done = self.run(command)?;
        Ok(done.code("APPENDUID").and_then(|code| code.values.get(1)).and_then(Value::number).map(|uid| uid as u32))
    }

    /// Creates a folder and subscribes to it, since other clients show only subscribed ones.
    pub fn create(&mut self, path: &str) -> Result<()> {
        self.run(Command::new("CREATE").string(path))?;
        let _ = self.run(Command::new("SUBSCRIBE").string(path));
        Ok(())
    }

    pub fn rename(&mut self, from: &str, to: &str) -> Result<()> {
        self.selected = None;
        self.run(Command::new("RENAME").string(from).string(to))?;
        let _ = self.run(Command::new("UNSUBSCRIBE").string(from));
        let _ = self.run(Command::new("SUBSCRIBE").string(to));
        Ok(())
    }

    pub fn remove(&mut self, path: &str) -> Result<()> {
        // Some servers refuse to delete the folder that is open.
        if self.selected.take().is_some_and(|selected| selected.path == path) && self.can("UNSELECT") {
            let _ = self.run(Command::new("UNSELECT"));
        }
        self.run(Command::new("DELETE").string(path))?;
        let _ = self.run(Command::new("UNSUBSCRIBE").string(path));
        Ok(())
    }

    pub fn noop(&mut self) -> Result<()> {
        self.run(Command::new("NOOP")).map(|_| ())
    }

    /// Waits up to `wait` for the open folder to change; true when it did.
    pub fn idle(&mut self, wait: Duration) -> Result<bool> {
        let tag = self.next_tag();
        self.note(">", &format!("{tag} IDLE"));
        self.write(format!("{tag} IDLE\r\n").as_bytes())?;
        let (mut done, mut changed) = (Done::default(), false);
        self.wait_to_go_on(&tag, &mut done, &mut |values| changed |= is_change(&values))?;
        self.stream.get_ref().set_timeout(wait)?;
        while !changed {
            // The timeout is the end of the wait, not a failure; what was read of a line stays in `pending`.
            let read = self.response();
            match read {
                Ok(Response::Data(values)) => changed |= is_change(&values),
                Ok(Response::Status(Status { kind: Kind::Bye, text, .. })) => return Err(hung_up(text)),
                Ok(_) => {}
                Err(Error::Offline(_)) if self.is_quiet() => break,
                Err(error) => return Err(error),
            }
        }
        self.stream.get_ref().set_timeout(REPLY_TIMEOUT)?;
        self.write(b"DONE\r\n")?;
        loop {
            match self.response()? {
                Response::Data(values) => changed |= is_change(&values),
                Response::Status(status) => {
                    if self.settle(&tag, status, &mut done)? {
                        return Ok(changed);
                    }
                }
                Response::Continue(_) => {}
            }
        }
    }

    /// Whether the connection is still up after a read ended without data: a timeout, not an end.
    fn is_quiet(&mut self) -> bool {
        let stream = self.stream.get_ref();
        if stream.set_timeout(Duration::from_millis(1)).is_err() {
            return false;
        }
        // `fill_buf` answers an empty slice at the end of the stream, and an error of the timeout's kind while it is quiet.
        match self.stream.fill_buf() {
            Ok(bytes) => !bytes.is_empty(),
            Err(error) => matches!(error.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut),
        }
    }

    pub fn sign_out(mut self) {
        let _ = self.stream.get_ref().set_timeout(Duration::from_secs(2));
        let _ = self.run(Command::new("LOGOUT"));
    }
}

/// Whether a refusal is about the server's own state, so that the same command works later: a backend that is down, or
/// too many connections, which Gmail and Outlook answer in plain words where the password would be at fault otherwise.
fn passes(code: Option<&Code>, text: &str) -> bool {
    let text = text.to_ascii_lowercase();
    code.is_some_and(|code| matches!(code.name.as_str(), "UNAVAILABLE" | "INUSE" | "SERVERBUG" | "CONTACTADMIN" | "THROTTLED"))
        || ["too many simultaneous", "too many connections", "maximum number of connections", "authenticated but not connected", "try again later", "temporary"]
            .iter()
            .any(|words| text.contains(words))
}

/// The server said goodbye, most of them with a reason.
fn hung_up(text: String) -> Error {
    Error::Offline(if text.trim().is_empty() { Reason::HungUp.into() } else { text.into() })
}

/// `* 5 EXISTS`, `* 3 EXPUNGE`, `* 3 FETCH (FLAGS …)`, `* VANISHED …`. Servers also send `RECENT`, which changes nothing.
fn is_change(values: &[Value]) -> bool {
    values.iter().take(2).any(|value| ["EXISTS", "EXPUNGE", "FETCH", "VANISHED"].iter().any(|name| value.is(name)))
}

fn delimiter(value: Option<&Value>) -> Option<char> {
    value.and_then(Value::text)?.chars().next()
}

fn listed(values: &[Value]) -> Option<Listed> {
    let [name, attributes, separator, path, ..] = values else { return None };
    if !name.is("LIST") && !name.is("XLIST") {
        return None;
    }
    let attributes = attributes.list().iter().filter_map(Value::text).map(|attribute| attribute.to_string()).collect();
    // An all-digit or odd folder name can come as an atom.
    Some(Listed { path: path.text()?.to_string(), delimiter: delimiter(Some(separator)), attributes })
}

fn fetched(values: &[Value]) -> Option<Fetched> {
    if !values.get(1)?.is("FETCH") {
        return None;
    }
    let mut fetched = Fetched::default();
    for pair in values.get(2)?.list().chunks(2) {
        let [name, value] = pair else { break };
        let name = name.atom().unwrap_or_default();
        match name.to_ascii_uppercase().as_str() {
            "UID" => fetched.uid = value.number().unwrap_or(0) as u32,
            "FLAGS" => fetched.flags = Some(value.list().iter().filter_map(Value::text).map(|flag| flag.to_string()).collect()),
            "INTERNALDATE" => fetched.internal_date = value.text().and_then(|date| parse_internal_date(&date)),
            "RFC822.SIZE" => fetched.size = value.number(),
            "MODSEQ" => fetched.modseq = value.list().first().and_then(Value::number),
            "BODYSTRUCTURE" => fetched.structure = structure::parse(value),
            "X-GM-THRID" => fetched.google_thread = value.number(),
            _ => {
                // `BODY[1.2]<0>`; NIL is a part that is not there.
                let section = name.get(..5).filter(|start| start.eq_ignore_ascii_case("BODY[")).and_then(|_| Some(&name[5..name.rfind(']')?]));
                if let Some((section, bytes)) = section.zip(value.bytes()) {
                    fetched.sections.push((section.to_string(), bytes.to_vec()));
                }
            }
        }
    }
    Some(fetched)
}

fn copied(done: &Done) -> Vec<(u32, u32)> {
    let Some(code) = done.code("COPYUID") else { return Vec::new() };
    let uids = |at: usize| code.values.get(at).and_then(Value::text).map(|set| expand(&set)).unwrap_or_default();
    let (from, to) = (uids(1), uids(2));
    // Lists of different lengths pair nothing for certain.
    if from.len() == to.len() { from.into_iter().zip(to).collect() } else { Vec::new() }
}

/// The numbers in `1:3,7`. A hostile range is cut at a million.
fn expand(set: &str) -> Vec<u32> {
    let mut uids = Vec::new();
    for range in set.split(',') {
        let mut ends = range.split(':').filter_map(|end| end.parse::<u32>().ok());
        let Some(first) = ends.next() else { continue };
        let last = ends.next().unwrap_or(first);
        uids.extend((first.min(last)..=first.max(last)).take(1_000_000));
    }
    uids
}

/// `uids` as sequence sets, `1:3,7`, each short enough for one command line.
pub fn sets(uids: &[u32]) -> Vec<String> {
    let mut uids = uids.to_vec();
    uids.sort_unstable();
    uids.dedup();
    let (mut sets, mut set) = (Vec::new(), String::new());
    let mut at = 0;
    while at < uids.len() {
        let start = uids[at];
        while at + 1 < uids.len() && uids[at + 1] == uids[at] + 1 {
            at += 1;
        }
        let range = if uids[at] == start { start.to_string() } else { format!("{start}:{}", uids[at]) };
        if set.len() + range.len() > 4000 {
            sets.push(std::mem::take(&mut set));
        }
        if !set.is_empty() {
            set.push(',');
        }
        set.push_str(&range);
        at += 1;
    }
    if !set.is_empty() {
        sets.push(set);
    }
    sets
}

const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

/// ` 7-Dec-2026 10:11:12 +0100` as seconds since 1970.
fn parse_internal_date(text: &str) -> Option<i64> {
    let mut words = text.split_whitespace();
    let mut day = words.next()?.split('-');
    let (date, month, year) = (day.next()?.parse().ok()?, day.next()?, day.next()?.parse().ok()?);
    let month = MONTHS.iter().position(|name| name.eq_ignore_ascii_case(month))? as i8 + 1;
    let mut time = words.next()?.split(':').map(|part| part.parse::<i8>().ok());
    let time = (time.next()??, time.next()??, time.next()??);
    let zone = words.next().unwrap_or("+0000");
    let offset: i32 = zone.get(1..).and_then(|zone| zone.parse().ok()).unwrap_or(0);
    let seconds = (offset / 100 * 3600 + offset % 100 * 60) * if zone.starts_with('-') { -1 } else { 1 };
    let moment = jiff::civil::DateTime::new(year, month, date, time.0, time.1, time.2.min(59), 0).ok()?;
    Some(moment.to_zoned_datetime(jiff::tz::TimeZone::UTC).ok()?.timestamp().as_second() - i64::from(seconds))
}

pub(crate) fn internal_date(seconds: i64) -> String {
    let moment = jiff::Timestamp::from_second(seconds).unwrap_or_default().to_zoned_datetime(jiff::tz::TimeZone::UTC);
    format!("{:02}-{}-{:04} {:02}:{:02}:{:02} +0000", moment.day(), MONTHS[moment.month() as usize - 1], moment.year(), moment.hour(), moment.minute(), moment.second())
}

#[cfg(test)]
mod tests {
    use std::net::{TcpListener, TcpStream};
    use std::thread::JoinHandle;

    use super::*;

    #[test]
    fn sets_are_ranges_and_fit_a_command_line() {
        assert_eq!(sets(&[5, 1, 2, 3, 9, 8]), ["1:3,5,8:9"]);
        assert!(sets(&[]).is_empty());
        let odd: Vec<u32> = (0..4000).map(|n| n * 2 + 1).collect();
        let sets = sets(&odd);
        assert!(sets.len() > 1 && sets.iter().all(|set| set.len() <= 4000));
        assert_eq!(sets.iter().flat_map(|set| expand(set)).collect::<Vec<_>>(), odd);
    }

    #[test]
    fn internal_dates_go_both_ways() {
        assert_eq!(parse_internal_date(" 7-Dec-2026 10:11:12 +0100"), parse_internal_date("07-Dec-2026 09:11:12 +0000"));
        let seconds = parse_internal_date("07-Dec-2026 09:11:12 +0000").unwrap();
        assert_eq!(internal_date(seconds), "07-Dec-2026 09:11:12 +0000");
        assert_eq!(parse_internal_date("soon"), None);
        assert_eq!(parse_internal_date("99-Foo-2026 1:2:3 +0000"), None);
    }

    /// A server that expects each line and sends its answer. `expected` ends where the client's own words vary.
    fn script(steps: Vec<(&'static str, &'static str)>) -> (Client, JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let mut stream = BufReader::new(listener.accept().unwrap().0);
            for (expected, answer) in steps {
                if !expected.is_empty() {
                    let mut line = String::new();
                    stream.read_line(&mut line).unwrap();
                    assert!(line.starts_with(expected), "expected {expected:?}, got {line:?}");
                }
                stream.get_mut().write_all(answer.as_bytes()).unwrap();
            }
            // Holds the connection until the client is done with it.
            let _ = stream.read_line(&mut String::new());
        });
        let stream = Stream::Plain(TcpStream::connect(address).unwrap());
        stream.set_timeout(Duration::from_secs(5)).unwrap();
        (Client::over(stream), server)
    }

    #[test]
    fn signs_in_lists_selects_and_fetches() {
        let (mut client, server) = script(vec![
            ("", "* OK [CAPABILITY IMAP4rev1 AUTH=PLAIN SASL-IR] ready\r\n"),
            // "\0jan\0hasło"
            ("P1 AUTHENTICATE PLAIN AGphbgBoYXPFgm8=\r\n", "P1 OK [CAPABILITY IMAP4rev1 CONDSTORE MOVE UIDPLUS] hi\r\n"),
            ("P2 LIST \"\" \"*\"\r\n", "* LIST (\\HasNoChildren) \"/\" INBOX\r\n* LIST (\\Sent) \"/\" \"Sent Messages\"\r\n* LIST () \"/\" {9}\r\nWa&AXw-ne\r\nP2 OK done\r\n"),
            (
                "P3 SELECT \"INBOX\" (CONDSTORE)\r\n",
                "* FLAGS (\\Seen)\r\n* 3 EXISTS\r\n* OK [UIDVALIDITY 7] ok\r\n* OK [UIDNEXT 12] ok\r\n* OK [PERMANENTFLAGS (\\Seen \\*)] ok\r\n* OK [HIGHESTMODSEQ 99] ok\r\nP3 OK [READ-WRITE] done\r\n",
            ),
            (
                "P4 UID FETCH 10:11 (UID FLAGS)\r\n",
                "* 2 FETCH (UID 10 FLAGS (\\Seen) MODSEQ (98) BODY[1] {5}\r\nab)\r\n INTERNALDATE \"07-Dec-2026 09:11:12 +0000\")\r\n* 3 FETCH (FLAGS ())\r\n* 3 FETCH (FLAGS () UID 11 BODY[2] NIL)\r\nP4 OK done\r\n",
            ),
            ("P5 UID MOVE 10:11 \"Sent Messages\"\r\n", "* OK [COPYUID 1 10:11 40:41] moved\r\n* 3 EXPUNGE\r\n* 2 EXPUNGE\r\nP5 OK done\r\n"),
        ]);
        client.greeting().unwrap();
        client.sign_in("jan", &Secret::Password("hasło".into())).unwrap();
        let folders = client.list().unwrap();
        assert_eq!(folders.iter().map(|folder| folder.path.as_str()).collect::<Vec<_>>(), ["INBOX", "Sent Messages", "Wa&AXw-ne"]);
        assert!(folders[1].has("\\sent"));
        let inbox = client.select("INBOX").unwrap();
        assert_eq!((inbox.messages, inbox.uid_validity, inbox.uid_next, inbox.modseq, inbox.keeps("$Forwarded")), (3, 7, 12, Some(99), true));
        let mut found = Vec::new();
        client.fetch("10:11", "(UID FLAGS)", &mut |fetched| found.push(fetched)).unwrap();
        assert_eq!(found.iter().map(|fetched| fetched.uid).collect::<Vec<_>>(), [10, 11]);
        assert_eq!((found[0].section("1"), found[0].modseq, found[1].section("2")), (Some(b"ab)\r\n".as_slice()), Some(98), None));
        assert_eq!(client.move_to(&[10, 11], "Sent Messages").unwrap(), [(10, 40), (11, 41)]);
        drop(client);
        server.join().unwrap();
    }

    #[test]
    fn a_refused_sign_in_is_not_a_network_problem() {
        let (mut client, server) = script(vec![
            ("", "* OK ready\r\n"),
            ("P1 CAPABILITY\r\n", "* CAPABILITY IMAP4rev1 AUTH=XOAUTH2 SASL-IR\r\nP1 OK\r\n"),
            ("P2 AUTHENTICATE XOAUTH2 ", "+ eyJzdGF0dXMiOiI0MDAifQ==\r\n"),
            ("\r\n", "P2 NO [AUTHENTICATIONFAILED] Invalid credentials\r\n"),
        ]);
        client.greeting().unwrap();
        assert_eq!(client.sign_in("jan", &Secret::Token("t".into())), Err(Error::SignIn("Invalid credentials".into())));
        drop(client);
        server.join().unwrap();
    }

    #[test]
    fn a_busy_server_does_not_blame_the_password() {
        let (mut client, server) = script(vec![
            ("", "* OK [CAPABILITY IMAP4rev1] ready\r\n"),
            ("P1 LOGIN ", "P1 NO [UNAVAILABLE] Try again\r\n"),
            ("P2 LOGIN ", "P2 NO [ALERT] Too many simultaneous connections. (Failure)\r\n"),
        ]);
        client.greeting().unwrap();
        for _ in 0..2 {
            assert!(matches!(client.sign_in("jan", &Secret::Password("x".into())), Err(Error::Offline(_))));
        }
        drop(client);
        server.join().unwrap();
    }

    #[test]
    fn a_password_outside_ascii_goes_as_a_literal_that_waits_for_the_server() {
        let (mut client, server) = script(vec![
            ("", "* OK [CAPABILITY IMAP4rev1] ready\r\n"),
            ("P1 LOGIN \"jan\" {6}\r\n", "+ go on\r\n"),
            ("hasło\r\n", "P1 OK in\r\n"),
            ("P2 CAPABILITY\r\n", "* CAPABILITY IMAP4rev1\r\nP2 OK\r\n"),
        ]);
        client.greeting().unwrap();
        client.sign_in("jan", &Secret::Password("hasło".into())).unwrap();
        drop(client);
        server.join().unwrap();
    }

    #[test]
    fn idle_ends_on_a_change_and_on_its_own() {
        let (mut client, server) = script(vec![
            ("P1 IDLE\r\n", "+ idling\r\n* OK Still here\r\n* 4 EXISTS\r\n"),
            ("DONE\r\n", "P1 OK done\r\n"),
            // Half a line before the wait ends, the other half after DONE.
            ("P2 IDLE\r\n", "+ idling\r\n* OK Sti"),
            ("DONE\r\n", "ll here\r\nP2 OK done\r\n"),
        ]);
        assert_eq!(client.idle(Duration::from_secs(5)), Ok(true));
        assert_eq!(client.idle(Duration::from_millis(80)), Ok(false));
        drop(client);
        server.join().unwrap();
    }

    #[test]
    fn a_connection_the_server_closes_is_offline() {
        let (mut client, server) = script(vec![("P1 NOOP\r\n", "* BYE shutting down\r\n")]);
        assert_eq!(client.noop(), Err(Error::Offline("shutting down".into())));
        drop(client);
        server.join().unwrap();
        let (mut client, server) = script(vec![("P1 IDLE\r\n", "+ idling\r\n* OK cut")]);
        let closer = client.closer().unwrap();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            closer.close();
        });
        assert!(matches!(client.idle(Duration::from_secs(5)), Err(Error::Offline(_))));
        drop(client);
        server.join().unwrap();
    }
}
