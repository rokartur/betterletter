//! A mail server in memory, for the tests and for trying the app without an account. It speaks as much IMAP and SMTP as
//! the engine does, on ports of this computer only.

pub mod ring;

pub use ring::Ring;

use std::collections::BTreeSet;
use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;

use crate::imap::parse::{self, Value};
use crate::imap::sets;
use crate::imap::structure::Part;
use crate::mime::Whole;
use crate::provider::{Security, Server};

/// What the server can do beyond the basics; tests take some of it away.
pub const EVERYTHING: &str = "IDLE UIDPLUS MOVE CONDSTORE ESEARCH LITERAL+ SASL-IR SPECIAL-USE LIST-EXTENDED NAMESPACE UNSELECT ID";

#[derive(Clone, Debug)]
pub struct Item {
    pub uid: u32,
    pub flags: BTreeSet<String>,
    pub date: i64,
    pub modseq: u64,
    pub raw: Vec<u8>,
}

#[derive(Clone, Debug)]
pub struct Mailbox {
    pub path: String,
    pub attributes: String,
    pub items: Vec<Item>,
    pub uid_next: u32,
    pub uid_validity: u32,
}

/// A message the SMTP side took.
#[derive(Clone, Debug)]
pub struct Sent {
    pub from: String,
    pub to: Vec<String>,
    pub raw: Vec<u8>,
}

#[derive(Debug, Default)]
pub struct State {
    pub capabilities: String,
    pub user: String,
    pub password: String,
    pub delimiter: char,
    pub folders: Vec<Mailbox>,
    pub sent: Vec<Sent>,
    /// Recipients the SMTP side refuses.
    pub refused: Vec<String>,
    /// Commands the IMAP side answers with NO, by how they start.
    pub broken: Vec<String>,
    /// Turns everyone away, as if the network were down.
    pub down: bool,
    /// How long the IMAP side thinks about every command.
    pub slow: std::time::Duration,
    /// Every IMAP command as it came, without its tag.
    pub log: Vec<String>,
    pub modseq: u64,
    /// How many connections are being served.
    pub open: usize,
    connections: Vec<TcpStream>,
}

impl State {
    pub fn folder(&mut self, path: &str) -> &mut Mailbox {
        self.folders.iter_mut().find(|folder| folder.path == path).unwrap_or_else(|| panic!("no folder {path}"))
    }

    pub fn add_folder(&mut self, path: &str, attributes: &str) {
        let uid_validity = 1000 + self.folders.len() as u32;
        self.folders.push(Mailbox { path: path.into(), attributes: attributes.into(), items: Vec::new(), uid_next: 1, uid_validity });
    }

    /// Puts a message in a folder, as if it arrived there; back comes its UID.
    pub fn deliver(&mut self, path: &str, flags: &[&str], date: i64, raw: impl Into<Vec<u8>>) -> u32 {
        self.modseq += 1;
        let modseq = self.modseq;
        let folder = self.folder(path);
        let uid = folder.uid_next;
        folder.uid_next += 1;
        folder.items.push(Item { uid, flags: flags.iter().map(|flag| flag.to_string()).collect(), date, modseq, raw: raw.into() });
        uid
    }

    /// Changes the flags of a message, as another client would.
    pub fn flag(&mut self, path: &str, uid: u32, flag: &str, on: bool) {
        self.modseq += 1;
        let modseq = self.modseq;
        if let Some(item) = self.folder(path).items.iter_mut().find(|item| item.uid == uid) {
            if on {
                item.flags.insert(flag.into())
            } else {
                item.flags.remove(flag)
            };
            item.modseq = modseq;
        }
    }

    pub fn remove(&mut self, path: &str, uid: u32) {
        self.modseq += 1;
        self.folder(path).items.retain(|item| item.uid != uid);
    }

    /// What is in a folder, as `subject flags`.
    pub fn listing(&mut self, path: &str) -> Vec<String> {
        self.folder(path).items.iter().map(|item| format!("{} {}", crate::mime::headers(&item.raw).subject, item.flags.iter().cloned().collect::<Vec<_>>().join(" ")).trim().to_string()).collect()
    }

    fn can(&self, capability: &str) -> bool {
        self.capabilities.split_whitespace().any(|own| own == capability)
    }
}

/// The running server. Its threads end with the process.
#[derive(Clone)]
pub struct Fake {
    pub imap: u16,
    pub smtp: u16,
    state: Arc<Mutex<State>>,
}

impl Fake {
    /// A server for `user` with the usual folders. Port 0 takes any that is free.
    pub fn start(user: &str, password: &str, capabilities: &str, ports: (u16, u16)) -> std::io::Result<Fake> {
        let mut state = State { capabilities: capabilities.into(), user: user.into(), password: password.into(), delimiter: '/', modseq: 1, ..State::default() };
        let special = state.can("SPECIAL-USE");
        for (path, attribute) in [("INBOX", ""), ("Drafts", "\\Drafts"), ("Sent", "\\Sent"), ("Trash", "\\Trash"), ("Junk", "\\Junk")] {
            state.add_folder(path, if special { attribute } else { "" });
        }
        let state = Arc::new(Mutex::new(state));
        let (imap, smtp) = (TcpListener::bind(("127.0.0.1", ports.0))?, TcpListener::bind(("127.0.0.1", ports.1))?);
        let fake = Fake { imap: imap.local_addr()?.port(), smtp: smtp.local_addr()?.port(), state };
        for (listener, talk) in [(imap, imap_session as fn(Arc<Mutex<State>>, TcpStream) -> std::io::Result<()>), (smtp, smtp_session)] {
            let state = fake.state.clone();
            std::thread::spawn(move || {
                for stream in listener.incoming().flatten() {
                    let mut own = lock(&state);
                    if own.down {
                        let _ = stream.shutdown(Shutdown::Both);
                        continue;
                    }
                    own.connections.extend(stream.try_clone());
                    own.open += 1;
                    drop(own);
                    let state = state.clone();
                    std::thread::spawn(move || {
                        let _ = talk(state.clone(), stream);
                        lock(&state).open -= 1;
                    });
                }
            });
        }
        Ok(fake)
    }

    pub fn state(&self) -> MutexGuard<'_, State> {
        lock(&self.state)
    }

    /// Cuts every connection, as a network that goes away does; with `down` new ones are turned away too.
    pub fn cut(&self, down: bool) {
        let mut state = self.state();
        state.down = down;
        for connection in state.connections.drain(..) {
            let _ = connection.shutdown(Shutdown::Both);
        }
    }

    pub fn servers(&self) -> (Server, Server) {
        let user = self.state().user.clone();
        (Server::new("127.0.0.1", self.imap, Security::Plain, user.clone()), Server::new("127.0.0.1", self.smtp, Security::Plain, user))
    }
}

fn lock(state: &Mutex<State>) -> MutexGuard<'_, State> {
    state.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Reads one command with its literals; None at the end of the connection.
fn command(stream: &mut BufReader<TcpStream>, at_once: bool) -> std::io::Result<Option<Vec<u8>>> {
    let mut command = Vec::new();
    loop {
        let start = command.len();
        if stream.read_until(b'\n', &mut command)? == 0 {
            return Ok(None);
        }
        let Some(length) = parse::literal_length(&command[start..]) else { return Ok(Some(command)) };
        let waits = !(at_once && command.ends_with(b"+}\r\n"));
        if waits {
            stream.get_mut().write_all(b"+ go on\r\n")?;
        }
        let end = command.len();
        command.resize(end + length, 0);
        stream.read_exact(&mut command[end..])?;
    }
}

fn quoted(text: &str) -> String {
    if text.is_ascii() && !text.contains(['\r', '\n']) { format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\"")) } else { format!("{{{}}}\r\n{text}", text.len()) }
}

fn imap_session(state: Arc<Mutex<State>>, stream: TcpStream) -> std::io::Result<()> {
    let mut stream = BufReader::new(stream);
    let greeting = format!("* OK [CAPABILITY IMAP4rev1 AUTH=PLAIN AUTH=XOAUTH2 {}] ready\r\n", lock(&state).capabilities);
    stream.get_mut().write_all(greeting.as_bytes())?;
    let mut selected: Option<String> = None;
    let mut inside = false;
    loop {
        let at_once = lock(&state).can("LITERAL+");
        let Some(line) = command(&mut stream, at_once)? else { return Ok(()) };
        let slow = lock(&state).slow;
        std::thread::sleep(slow);
        let values = parse::values(&line);
        let word = |at: usize| values.get(at).and_then(Value::text).map(|text| text.to_string()).unwrap_or_default();
        let (tag, mut name) = (word(0), word(1).to_uppercase());
        let mut args = 2;
        if name == "UID" {
            name = format!("UID {}", word(2).to_uppercase());
            args = 3;
        }
        let text = String::from_utf8_lossy(&line).trim_end().split_once(' ').map(|(_, rest)| rest.to_string()).unwrap_or_default();
        let broken = {
            let mut state = lock(&state);
            state.log.push(if name == "LOGIN" || name == "AUTHENTICATE" { name.clone() } else { text.clone() });
            state.broken.iter().any(|start| text.starts_with(start.as_str()))
        };
        let mut answer = Vec::new();
        let done = if broken {
            Err("NO [SERVERBUG-ISH] cannot do that".to_string())
        } else if !inside {
            match name.as_str() {
                "CAPABILITY" => {
                    answer.extend(format!("* CAPABILITY IMAP4rev1 AUTH=PLAIN AUTH=XOAUTH2 {}\r\n", lock(&state).capabilities).bytes());
                    Ok(String::new())
                }
                "LOGIN" => sign_in(&state, &word(2), &word(3)),
                "AUTHENTICATE" => {
                    let mut given = word(3);
                    if given.is_empty() {
                        stream.get_mut().write_all(b"+ \r\n")?;
                        let mut line = String::new();
                        stream.read_line(&mut line)?;
                        given = line.trim().to_string();
                    }
                    credentials(&word(2), &given).map_or(Err("BAD what".into()), |(user, password)| sign_in(&state, &user, &password))
                }
                "LOGOUT" => Err("OK bye".into()),
                _ => Err("NO sign in first".into()),
            }
            .inspect(|_| inside |= name != "CAPABILITY")
        } else if name == "IDLE" {
            stream.get_mut().write_all(b"+ idling\r\n")?;
            idle(&state, &mut stream, selected.as_deref())?;
            Ok(String::new())
        } else if name == "LOGOUT" {
            stream.get_mut().write_all(format!("* BYE see you\r\n{tag} OK bye\r\n").as_bytes())?;
            return Ok(());
        } else {
            imap_command(&mut lock(&state), &name, &values[args.min(values.len())..], &text, &mut selected, &mut answer)
        };
        let end = match done {
            Ok(code) => format!("{tag} OK {code}{}done\r\n", if code.is_empty() { "" } else { " " }),
            Err(text) => format!("{tag} {text}\r\n"),
        };
        answer.extend(end.bytes());
        stream.get_mut().write_all(&answer)?;
    }
}

fn credentials(mechanism: &str, answer: &str) -> Option<(String, String)> {
    let text = String::from_utf8(BASE64.decode(answer).ok()?).ok()?;
    if mechanism.eq_ignore_ascii_case("PLAIN") {
        let mut parts = text.split('\0').skip(1).map(str::to_string);
        return Some((parts.next()?, parts.next()?));
    }
    let (user, token) = text.strip_prefix("user=")?.split_once('\x01')?;
    Some((user.into(), token.strip_prefix("auth=Bearer ")?.trim_end_matches('\x01').into()))
}

fn sign_in(state: &Mutex<State>, user: &str, password: &str) -> Result<String, String> {
    let state = lock(state);
    if user == state.user && password == state.password { Ok(format!("[CAPABILITY IMAP4rev1 {}]", state.capabilities)) } else { Err("NO [AUTHENTICATIONFAILED] Invalid credentials".into()) }
}

/// Says when the folder changes, until the client has enough.
fn idle(state: &Mutex<State>, stream: &mut BufReader<TcpStream>, selected: Option<&str>) -> std::io::Result<()> {
    let look = || {
        let mut state = lock(state);
        selected.and_then(|path| state.folders.iter_mut().find(|folder| folder.path == path)).map(|folder| (folder.items.len(), folder.items.iter().map(|item| item.modseq).max()))
    };
    let mut before = look();
    stream.get_ref().set_read_timeout(Some(Duration::from_millis(20)))?;
    let started = Instant::now();
    loop {
        match stream.fill_buf() {
            Ok([]) => return Err(std::io::ErrorKind::UnexpectedEof.into()),
            Ok(_) => break,
            Err(error) if matches!(error.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
            Err(error) => return Err(error),
        }
        let now = look();
        if now != before {
            before = now;
            stream.get_mut().write_all(format!("* {} EXISTS\r\n", now.map_or(0, |(count, _)| count)).as_bytes())?;
        }
        if started.elapsed() > Duration::from_secs(1800) {
            return Err(std::io::ErrorKind::TimedOut.into());
        }
    }
    stream.get_ref().set_read_timeout(None)?;
    let mut line = String::new();
    stream.read_line(&mut line)?;
    Ok(())
}

/// Whether `uid` is in `1:3,7:*`.
fn within(set: &str, uid: u32, last: u32) -> bool {
    set.split(',').any(|range| {
        let mut ends = range.split(':').map(|end| if end == "*" { last } else { end.parse().unwrap_or(0) });
        let first = ends.next().unwrap_or(0);
        let second = ends.next().unwrap_or(first);
        (first.min(second)..=first.max(second)).contains(&uid)
    })
}

fn imap_command(state: &mut State, name: &str, args: &[Value], text: &str, selected: &mut Option<String>, answer: &mut Vec<u8>) -> Result<String, String> {
    let word = |at: usize| args.get(at).and_then(Value::text).map(|text| text.to_string()).unwrap_or_default();
    let missing = || "NO [TRYCREATE] no such folder".to_string();
    let index = |state: &State, path: &str| state.folders.iter().position(|folder| folder.path == path || folder.path == "INBOX" && path.eq_ignore_ascii_case("INBOX")).ok_or_else(missing);
    let mut say = |line: String| {
        answer.extend(line.bytes());
        answer.extend(b"\r\n");
    };
    let condstore = state.can("CONDSTORE");
    match name {
        "CAPABILITY" => say(format!("* CAPABILITY IMAP4rev1 {}", state.capabilities)),
        "NOOP" | "ID" | "SUBSCRIBE" | "UNSUBSCRIBE" => {}
        "GETQUOTAROOT" if state.can("QUOTA") => {
            say("* QUOTAROOT INBOX \"\"".into());
            say("* QUOTA \"\" (STORAGE 512 2048 MESSAGE 3 100)".into());
        }
        "NAMESPACE" => say(format!("* NAMESPACE ((\"\" \"{}\")) NIL NIL", state.delimiter)),
        "LIST" => {
            for folder in &state.folders {
                say(format!("* LIST ({}) \"{}\" {}", folder.attributes, state.delimiter, quoted(&folder.path)));
            }
        }
        "STATUS" => {
            let folder = &state.folders[index(state, &word(0))?];
            let unseen = folder.items.iter().filter(|item| !item.flags.contains("\\Seen")).count();
            let modseq = if condstore { format!(" HIGHESTMODSEQ {}", folder.items.iter().map(|item| item.modseq).max().unwrap_or(1)) } else { String::new() };
            say(format!("* STATUS {} (MESSAGES {} UNSEEN {unseen} UIDNEXT {} UIDVALIDITY {}{modseq})", quoted(&folder.path), folder.items.len(), folder.uid_next, folder.uid_validity));
        }
        "SELECT" | "EXAMINE" => {
            *selected = None;
            let folder = &state.folders[index(state, &word(0))?];
            say("* FLAGS (\\Answered \\Flagged \\Deleted \\Seen \\Draft)".into());
            say(format!("* {} EXISTS", folder.items.len()));
            say(format!("* OK [UIDVALIDITY {}] ok", folder.uid_validity));
            say(format!("* OK [UIDNEXT {}] ok", folder.uid_next));
            say("* OK [PERMANENTFLAGS (\\Answered \\Flagged \\Deleted \\Seen \\Draft \\*)] ok".into());
            if condstore {
                say(format!("* OK [HIGHESTMODSEQ {}] ok", folder.items.iter().map(|item| item.modseq).max().unwrap_or(1)));
            }
            *selected = Some(folder.path.clone());
            return Ok("[READ-WRITE]".into());
        }
        "UNSELECT" | "CLOSE" => *selected = None,
        "CREATE" => {
            if index(state, &word(0)).is_ok() {
                return Err("NO [ALREADYEXISTS] it is there".into());
            }
            state.add_folder(&word(0), "");
        }
        "RENAME" => {
            let (from, to) = (word(0), word(1));
            index(state, &from)?;
            let start = format!("{from}{}", state.delimiter);
            for folder in &mut state.folders {
                if folder.path == from {
                    folder.path = to.clone();
                } else if let Some(rest) = folder.path.strip_prefix(&start) {
                    folder.path = format!("{to}{}{rest}", state.delimiter);
                }
            }
        }
        "DELETE" => {
            let at = index(state, &word(0))?;
            state.folders.remove(at);
        }
        "APPEND" => {
            let path = word(0);
            index(state, &path)?;
            let flags: Vec<String> = args.get(1).map(|flags| flags.list().iter().filter_map(Value::text).map(|flag| flag.to_string()).collect()).unwrap_or_default();
            let raw = args.last().and_then(Value::bytes).unwrap_or_default().to_vec();
            let date = crate::mime::headers(&raw).date.unwrap_or(0);
            let uid = state.deliver(&path, &flags.iter().map(String::as_str).collect::<Vec<_>>(), date, raw);
            if state.can("UIDPLUS") {
                return Ok(format!("[APPENDUID {} {uid}]", state.folder(&path).uid_validity));
            }
        }
        _ => {
            let path = selected.clone().ok_or("BAD select a folder first")?;
            return in_folder(state, name, args, text, &path, answer);
        }
    }
    Ok(String::new())
}

fn in_folder(state: &mut State, name: &str, args: &[Value], text: &str, path: &str, answer: &mut Vec<u8>) -> Result<String, String> {
    let word = |at: usize| args.get(at).and_then(Value::text).map(|text| text.to_string()).unwrap_or_default();
    let mut say = |line: String| {
        answer.extend(line.bytes());
        answer.extend(b"\r\n");
    };
    let last = state.folder(path).items.last().map_or(0, |item| item.uid);
    match name {
        "UID SEARCH" => {
            let short = word(0).eq_ignore_ascii_case("RETURN");
            let criteria = if short { &args[2..] } else { args };
            let found: Vec<u32> = state.folder(path).items.iter().filter(|item| fits(item, criteria, last)).map(|item| item.uid).collect();
            if short {
                let all = if found.is_empty() { String::new() } else { format!(" ALL {}", sets(&found).join(",")) };
                say(format!("* ESEARCH (TAG \"x\") UID{all}"));
            } else {
                say(format!("* SEARCH{}", found.iter().map(|uid| format!(" {uid}")).collect::<String>()));
            }
        }
        "UID FETCH" => {
            let set = word(0);
            let since = args.get(2).and_then(|modifier| modifier.list().get(1)).and_then(Value::number).unwrap_or(0);
            let items: Vec<String> = args.get(1).map(|items| items.list().iter().filter_map(Value::text).map(|item| item.to_string()).collect()).unwrap_or_default();
            let condstore = state.can("CONDSTORE");
            for (at, item) in state.folder(path).items.iter().enumerate().filter(|(_, item)| within(&set, item.uid, last) && item.modseq > since) {
                answer.extend(format!("* {} FETCH (", at + 1).bytes());
                fetch(item, &items, text, condstore, answer);
                answer.extend(b")\r\n");
            }
        }
        "UID STORE" => {
            let set = word(0);
            let add = word(1).starts_with('+');
            let flags: Vec<String> = args.get(2).map(|flags| flags.list().iter().filter_map(Value::text).map(|flag| flag.to_string()).collect()).unwrap_or_default();
            state.modseq += 1;
            let modseq = state.modseq;
            for item in state.folder(path).items.iter_mut().filter(|item| within(&set, item.uid, last)) {
                for flag in &flags {
                    if add {
                        item.flags.insert(flag.clone())
                    } else {
                        item.flags.remove(flag)
                    };
                }
                item.modseq = modseq;
            }
        }
        "UID COPY" | "UID MOVE" => {
            if name == "UID MOVE" && !state.can("MOVE") {
                return Err("BAD unknown command".into());
            }
            let (set, to) = (word(0), word(1));
            if !state.folders.iter().any(|folder| folder.path == to) {
                return Err("NO [TRYCREATE] no such folder".into());
            }
            let items: Vec<Item> = state.folder(path).items.iter().filter(|item| within(&set, item.uid, last)).cloned().collect();
            let mut pairs = (Vec::new(), Vec::new());
            for item in &items {
                pairs.0.push(item.uid);
                pairs.1.push(state.deliver(&to, &item.flags.iter().map(String::as_str).collect::<Vec<_>>(), item.date, item.raw.clone()));
            }
            if name == "UID MOVE" {
                state.folder(path).items.retain(|item| !pairs.0.contains(&item.uid));
            }
            if state.can("UIDPLUS") && !items.is_empty() {
                let code = format!("[COPYUID {} {} {}]", state.folder(&to).uid_validity, sets(&pairs.0).join(","), sets(&pairs.1).join(","));
                if name == "UID COPY" {
                    return Ok(code);
                }
                say(format!("* OK {code} moved"));
            }
        }
        "EXPUNGE" => state.folder(path).items.retain(|item| !item.flags.contains("\\Deleted")),
        "UID EXPUNGE" => {
            let set = word(0);
            state.folder(path).items.retain(|item| !(item.flags.contains("\\Deleted") && within(&set, item.uid, last)));
        }
        _ => return Err("BAD unknown command".into()),
    }
    Ok(String::new())
}

fn fits(item: &Item, criteria: &[Value], last: u32) -> bool {
    let mut at = 0;
    let lower = |bytes: &[u8]| String::from_utf8_lossy(bytes).to_lowercase();
    while let Some(key) = criteria.get(at).and_then(Value::text) {
        let string = |offset: usize| criteria.get(at + offset).and_then(Value::text).map(|text| text.to_lowercase()).unwrap_or_default();
        let headers = || crate::mime::headers(&item.raw);
        let (fits, used) = match key.to_uppercase().as_str() {
            "CHARSET" => (true, 2),
            "ALL" => (true, 1),
            "UID" => (within(&string(1), item.uid, last), 2),
            "UNSEEN" => (!item.flags.contains("\\Seen"), 1),
            "SEEN" => (item.flags.contains("\\Seen"), 1),
            "FLAGGED" => (item.flags.contains("\\Flagged"), 1),
            "HEADER" => (lower(&item.raw).contains(&format!("{}: <{}>", string(1), string(2))), 3),
            "FROM" => (format!("{:?}", headers().from).to_lowercase().contains(&string(1)), 2),
            "TO" => (format!("{:?}", headers().to).to_lowercase().contains(&string(1)), 2),
            "SUBJECT" => (headers().subject.to_lowercase().contains(&string(1)), 2),
            "TEXT" => {
                let text = Whole::parse(item.raw.clone()).map(|whole| whole.body().text).unwrap_or_default();
                (format!("{} {:?} {text}", headers().subject, headers().from).to_lowercase().contains(&string(1)), 2)
            }
            "SINCE" | "BEFORE" => (true, 2),
            _ => (false, 1),
        };
        if !fits {
            return false;
        }
        at += used;
    }
    true
}

fn fetch(item: &Item, items: &[String], text: &str, condstore: bool, answer: &mut Vec<u8>) {
    let whole = Whole::parse(item.raw.clone());
    let mut first = true;
    let mut put = |bytes: Vec<u8>| {
        if !std::mem::take(&mut first) {
            answer.push(b' ');
        }
        answer.extend(bytes);
    };
    let literal = |name: &str, bytes: &[u8]| [format!("{name} {{{}}}\r\n", bytes.len()).as_bytes(), bytes].concat();
    for name in items {
        match name.to_uppercase().as_str() {
            "UID" => put(format!("UID {}", item.uid).into()),
            "FLAGS" => {
                put(format!("FLAGS ({})", item.flags.iter().cloned().collect::<Vec<_>>().join(" ")).into());
                if condstore {
                    put(format!("MODSEQ ({})", item.modseq).into());
                }
            }
            "INTERNALDATE" => put(format!("INTERNALDATE \"{}\"", crate::imap::internal_date(item.date)).into()),
            "RFC822.SIZE" => put(format!("RFC822.SIZE {}", item.raw.len()).into()),
            "BODYSTRUCTURE" => put(format!("BODYSTRUCTURE {}", whole.as_ref().map_or("NIL".into(), |whole| structure(&whole.structure))).into()),
            "BODY.PEEK[]" => put(literal("BODY[]", &item.raw)),
            "BODY.PEEK[HEADER]" => {
                let end = item.raw.windows(4).position(|four| four == b"\r\n\r\n").map_or(item.raw.len(), |at| at + 4);
                put(literal("BODY[HEADER]", &item.raw[..end]));
            }
            name if name.starts_with("BODY.PEEK[HEADER.FIELDS") => {
                let wanted: Vec<String> = text.split("HEADER.FIELDS (").nth(1).and_then(|rest| rest.split(')').next()).unwrap_or_default().split_whitespace().map(str::to_lowercase).collect();
                put(literal(&format!("BODY[HEADER.FIELDS ({})]", wanted.join(" ").to_uppercase()), &header(&item.raw, &wanted)));
            }
            name if name.starts_with("BODY.PEEK[") => {
                let section = name["BODY.PEEK[".len()..].trim_end_matches(']').to_string();
                match whole.as_ref().and_then(|whole| whole.section(&section)) {
                    Some(bytes) => put(literal(&format!("BODY[{section}]"), &bytes)),
                    None => put(format!("BODY[{section}] NIL").into()),
                }
            }
            _ => {}
        }
    }
}

/// The wanted lines of a header, continuations included.
fn header(raw: &[u8], wanted: &[String]) -> Vec<u8> {
    let (mut kept, mut keeps) = (Vec::new(), false);
    for line in raw.split_inclusive(|byte| *byte == b'\n') {
        if line == b"\r\n" || line == b"\n" {
            break;
        }
        if !line.starts_with(b" ") && !line.starts_with(b"\t") {
            let name = line.split(|byte| *byte == b':').next().unwrap_or_default().to_ascii_lowercase();
            keeps = wanted.iter().any(|own| own.as_bytes() == name);
        }
        if keeps {
            kept.extend(line);
        }
    }
    kept.extend(b"\r\n");
    kept
}

/// A part as BODYSTRUCTURE writes it.
fn structure(part: &Part) -> String {
    let params = |params: &[(String, String)]| {
        if params.is_empty() { "NIL".into() } else { format!("({})", params.iter().map(|(name, value)| format!("{} {}", quoted(name), quoted(value))).collect::<Vec<_>>().join(" ")) }
    };
    let (kind, subtype) = part.mime.split_once('/').unwrap_or(("text", "plain"));
    let disposition = part.disposition.as_ref().map_or("NIL".into(), |kind| format!("({} {})", quoted(kind), params(&part.disposition_params)));
    if part.is_multipart() {
        return format!("({} {} {} {disposition} NIL)", part.children.iter().map(structure).collect::<String>(), quoted(subtype), params(&part.params));
    }
    let id = part.id.as_ref().map_or("NIL".into(), |id| quoted(&format!("<{id}>")));
    let encoding = if part.encoding.is_empty() { "7bit" } else { &part.encoding };
    let extra = match kind {
        "text" => " 1".to_string(),
        "message" if subtype == "rfc822" => format!(" (NIL {} NIL NIL NIL NIL NIL NIL NIL NIL) (\"text\" \"plain\" NIL NIL NIL \"7bit\" 1 1) 1", quoted(part.subject.as_deref().unwrap_or_default())),
        _ => String::new(),
    };
    format!("({} {} {} {id} NIL {} {}{extra} NIL {disposition} NIL)", quoted(kind), quoted(subtype), params(&part.params), quoted(encoding), part.size)
}

fn smtp_session(state: Arc<Mutex<State>>, stream: TcpStream) -> std::io::Result<()> {
    let mut stream = BufReader::new(stream);
    let say = |stream: &mut BufReader<TcpStream>, line: &str| stream.get_mut().write_all(format!("{line}\r\n").as_bytes());
    say(&mut stream, "220 ready")?;
    let (mut from, mut to, mut inside) = (String::new(), Vec::new(), false);
    loop {
        let mut line = String::new();
        if stream.read_line(&mut line)? == 0 {
            return Ok(());
        }
        let line = line.trim_end().to_string();
        let upper = line.to_uppercase();
        let address = || line.split('<').nth(1).and_then(|rest| rest.split('>').next()).unwrap_or_default().to_string();
        if upper.starts_with("EHLO") {
            say(&mut stream, "250-fake\r\n250-SIZE 30000000\r\n250-8BITMIME\r\n250 AUTH PLAIN LOGIN XOAUTH2")?;
        } else if let Some(rest) = line.strip_prefix("AUTH ") {
            let (mechanism, answer) = rest.split_once(' ').unwrap_or((rest, ""));
            let result = credentials(mechanism, answer).map_or(Err(String::new()), |(user, password)| sign_in(&state, &user, &password));
            inside = result.is_ok();
            say(&mut stream, if inside { "235 welcome" } else { "535 5.7.8 Username and password not accepted" })?;
        } else if upper.starts_with("MAIL FROM") {
            (from, to) = (address(), Vec::new());
            say(&mut stream, if inside { "250 ok" } else { "530 sign in first" })?;
        } else if upper.starts_with("RCPT TO") {
            if lock(&state).refused.contains(&address()) {
                say(&mut stream, "550 5.1.1 no such user")?;
            } else {
                to.push(address());
                say(&mut stream, "250 ok")?;
            }
        } else if upper == "DATA" {
            say(&mut stream, "354 go on")?;
            let mut raw = Vec::new();
            loop {
                let start = raw.len();
                if stream.read_until(b'\n', &mut raw)? == 0 {
                    return Ok(());
                }
                if &raw[start..] == b".\r\n" {
                    raw.truncate(start);
                    break;
                }
                if raw[start..].starts_with(b".") {
                    raw.remove(start);
                }
            }
            let mut state = lock(&state);
            let own = state.user.clone();
            if to.iter().any(|to| to.eq_ignore_ascii_case(&own)) {
                state.deliver("INBOX", &[], crate::oauth::now(), raw.clone());
            }
            state.sent.push(Sent { from: from.clone(), to: std::mem::take(&mut to), raw });
            drop(state);
            say(&mut stream, "250 taken")?;
        } else if upper == "QUIT" {
            return say(&mut stream, "221 bye");
        } else {
            say(&mut stream, "250 ok")?;
        }
    }
}

/// Messages by the names a POP3 server gives them.
type Named = Vec<(String, Vec<u8>)>;

/// A POP3 server with a few messages, each named `id-` and its place.
pub struct Pop {
    port: u16,
    messages: Arc<Mutex<Named>>,
}

impl Pop {
    pub fn start(user: &str, password: &str, messages: &[&str]) -> Pop {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a free port");
        let port = listener.local_addr().expect("a port").port();
        let messages: Named = messages.iter().enumerate().map(|(at, raw)| (format!("id-{}", at + 1), raw.as_bytes().to_vec())).collect();
        let messages = Arc::new(Mutex::new(messages));
        let (own, user, password) = (messages.clone(), user.to_string(), password.to_string());
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let (own, user, password) = (own.clone(), user.clone(), password.clone());
                std::thread::spawn(move || {
                    let _ = pop_session(stream, &own, &user, &password);
                });
            }
        });
        Pop { port, messages }
    }

    pub fn server(&self) -> Server {
        Server::new("127.0.0.1", self.port, Security::Plain, "")
    }

    pub fn deliver(&self, raw: &str) {
        let mut messages = self.messages.lock().unwrap();
        let name = format!("id-new-{}", messages.len());
        messages.push((name, raw.as_bytes().to_vec()));
    }

    /// How many messages the server still has.
    pub fn left(&self) -> usize {
        self.messages.lock().unwrap().len()
    }
}

fn pop_session(mut stream: TcpStream, messages: &Mutex<Named>, user: &str, password: &str) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?);
    stream.write_all(b"+OK ready\r\n")?;
    let mine: Named = messages.lock().unwrap().clone();
    let (mut named, mut signed_in, mut deleted) = (false, false, Vec::new());
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 {
            return Ok(());
        }
        let line = line.trim_end();
        let (command, rest) = line.split_once(' ').unwrap_or((line, ""));
        let one = || rest.parse::<usize>().ok().and_then(|number| mine.get(number.checked_sub(1)?));
        let answer: Vec<u8> = match command {
            "USER" => {
                named = rest == user;
                b"+OK\r\n".to_vec()
            }
            "PASS" if named && rest == password => {
                signed_in = true;
                b"+OK\r\n".to_vec()
            }
            "PASS" => b"-ERR wrong password\r\n".to_vec(),
            "QUIT" => {
                messages.lock().unwrap().retain(|(name, _)| !deleted.contains(name));
                stream.write_all(b"+OK bye\r\n")?;
                return Ok(());
            }
            _ if !signed_in => b"-ERR sign in first\r\n".to_vec(),
            "UIDL" => {
                let list: String = mine.iter().enumerate().map(|(at, (name, _))| format!("{} {name}\r\n", at + 1)).collect();
                format!("+OK\r\n{list}.\r\n").into_bytes()
            }
            "RETR" => match one() {
                Some((_, raw)) => {
                    let mut answer = b"+OK\r\n".to_vec();
                    for line in raw.split_inclusive(|byte| *byte == b'\n') {
                        if line.starts_with(b".") {
                            answer.push(b'.');
                        }
                        answer.extend(line);
                    }
                    answer.extend(b".\r\n");
                    answer
                }
                None => b"-ERR no such message\r\n".to_vec(),
            },
            "DELE" => match one() {
                Some((name, _)) => {
                    deleted.push(name.clone());
                    b"+OK\r\n".to_vec()
                }
                None => b"-ERR no such message\r\n".to_vec(),
            },
            _ => b"-ERR what\r\n".to_vec(),
        };
        stream.write_all(&answer)?;
    }
}
