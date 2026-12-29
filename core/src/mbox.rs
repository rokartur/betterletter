//! Mailboxes as files: mbox, which every mail program knows, and the folders Apple's Mail keeps its own mail in.

use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};

/// Reads one message after another from an mbox file.
pub struct Reader<R> {
    lines: R,
    /// The `From ` line of the next message was read already.
    open: bool,
}

impl<R: BufRead> Reader<R> {
    pub fn new(lines: R) -> Reader<R> {
        Reader { lines, open: false }
    }
}

impl<R: BufRead> Iterator for Reader<R> {
    type Item = io::Result<Vec<u8>>;

    fn next(&mut self) -> Option<Self::Item> {
        let mut message = Vec::new();
        let mut line = Vec::new();
        let mut blank = true;
        loop {
            line.clear();
            match self.lines.read_until(b'\n', &mut line) {
                Err(error) => return Some(Err(error)),
                Ok(0) => {
                    let last = std::mem::take(&mut self.open) && !message.is_empty();
                    without_gap(&mut message);
                    return last.then_some(Ok(message));
                }
                Ok(_) => {}
            }
            let text = line.strip_suffix(b"\n").unwrap_or(&line);
            let text = text.strip_suffix(b"\r").unwrap_or(text);
            if blank && text.starts_with(b"From ") {
                if std::mem::replace(&mut self.open, true) && !message.is_empty() {
                    without_gap(&mut message);
                    return Some(Ok(message));
                }
                blank = false;
                continue;
            }
            blank = text.is_empty();
            if !self.open {
                continue;
            }
            // `>From ` was `From ` before it went into the file, `>>From ` was `>From `.
            let quotes = text.iter().take_while(|byte| **byte == b'>').count();
            message.extend(if quotes > 0 && text[quotes..].starts_with(b"From ") { &text[1..] } else { text });
            message.extend(b"\r\n");
        }
    }
}

/// The empty line behind a message is the file's.
fn without_gap(message: &mut Vec<u8>) {
    if message.ends_with(b"\r\n\r\n") {
        message.truncate(message.len() - 2);
    }
}

/// Adds a message to an mbox file.
pub fn write(file: &mut impl Write, from: &str, date: i64, raw: &[u8]) -> io::Result<()> {
    let date = jiff::Timestamp::from_second(date).unwrap_or_default().strftime("%a %b %e %H:%M:%S %Y").to_string();
    let from = if from.is_empty() || from.contains(char::is_whitespace) { "MAILER-DAEMON" } else { from };
    writeln!(file, "From {from} {date}")?;
    for line in raw.split_inclusive(|byte| *byte == b'\n') {
        let text = line.strip_suffix(b"\n").unwrap_or(line);
        let text = text.strip_suffix(b"\r").unwrap_or(text);
        let quotes = text.iter().take_while(|byte| **byte == b'>').count();
        if text[quotes..].starts_with(b"From ") {
            file.write_all(b">")?;
        }
        file.write_all(text)?;
        file.write_all(b"\n")?;
    }
    file.write_all(b"\n")
}

/// The message in a file of Apple's Mail: its length on the first line, and behind it what Mail notes for itself.
pub fn emlx(bytes: &[u8]) -> Option<&[u8]> {
    let end = bytes.iter().position(|byte| *byte == b'\n')?;
    let length: usize = std::str::from_utf8(&bytes[..end]).ok()?.trim().parse().ok()?;
    bytes.get(end + 1..end + 1 + length)
}

/// Something to import: a name for its mailbox and the files with its messages.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    pub name: String,
    pub files: Vec<PathBuf>,
}

/// What there is to import at `path`: an mbox file, a message, a mailbox exported by Mail, or a folder with any of them.
pub fn sources(path: &Path) -> Vec<Source> {
    let mut sources = Vec::new();
    find(path, &mut sources, 0);
    sources
}

/// Whether a file holds one message.
pub fn is_message(path: &Path) -> bool {
    matches!(kind(path).as_str(), "eml" | "emlx")
}

/// Whether a file or a folder is a mailbox.
pub fn is_mailbox(path: &Path) -> bool {
    matches!(kind(path).as_str(), "mbox" | "mbx")
}

fn kind(path: &Path) -> String {
    path.extension().map(|extension| extension.to_string_lossy().to_ascii_lowercase()).unwrap_or_default()
}

fn find(path: &Path, sources: &mut Vec<Source>, depth: usize) {
    let name = path.file_stem().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    if path.is_file() {
        if is_message(path) || is_mailbox(path) || starts_like_mbox(path) {
            sources.push(Source { name, files: vec![path.to_path_buf()] });
        }
        return;
    }
    if depth > 12 {
        return;
    }
    // `Name.mbox` holds `mbox`, or a tree of folders with one file for each message.
    if kind(path) == "mbox" {
        let mut files = vec![path.join("mbox")];
        files.retain(|file| file.is_file());
        if files.is_empty() {
            messages(path, &mut files, 0);
        }
        if !files.is_empty() {
            sources.push(Source { name, files });
        }
    }
    let mut inside: Vec<PathBuf> = std::fs::read_dir(path).into_iter().flatten().flatten().map(|entry| entry.path()).collect();
    inside.sort();
    let (mails, others): (Vec<PathBuf>, Vec<PathBuf>) = inside.into_iter().partition(|path| path.is_file() && is_message(path));
    if !mails.is_empty() && kind(path) != "mbox" && path.file_name().is_none_or(|name| name != "Messages") {
        sources.push(Source { name: path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default(), files: mails });
    }
    for path in others {
        if path.is_dir() && !path.is_symlink()
            || path.is_file() && path.file_name().is_some_and(|name| name != "mbox") && matches!(kind(&path).as_str(), "mbox" | "mbx" | "") && starts_like_mbox(&path)
        {
            find(&path, sources, depth + 1);
        }
    }
}

/// The `.emlx` files under a mailbox of Mail, but not those of the mailboxes inside it.
fn messages(folder: &Path, files: &mut Vec<PathBuf>, depth: usize) {
    if depth > 12 {
        return;
    }
    let mut inside: Vec<PathBuf> = std::fs::read_dir(folder).into_iter().flatten().flatten().map(|entry| entry.path()).collect();
    inside.sort();
    for path in inside {
        if path.is_dir() && kind(&path) != "mbox" && !path.is_symlink() {
            messages(&path, files, depth + 1);
        } else if kind(&path) == "emlx" {
            files.push(path);
        }
    }
}

fn starts_like_mbox(path: &Path) -> bool {
    use std::io::Read as _;
    let mut start = [0; 5];
    std::fs::File::open(path).and_then(|mut file| file.read_exact(&mut start)).is_ok() && &start == b"From "
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_go_into_a_file_and_come_back() {
        let first = "Subject: raz\r\n\r\nFrom here on.\r\n>From there.\r\n\r\nKoniec\r\n";
        let second = "Subject: dwa\r\n\r\nŚroda\r\n";
        let mut file = Vec::new();
        write(&mut file, "jan@example.com", 1_796_634_000, first.as_bytes()).unwrap();
        write(&mut file, "", 0, second.as_bytes()).unwrap();
        let text = String::from_utf8(file.clone()).unwrap();
        assert!(text.starts_with("From jan@example.com Mon Dec  7 09:00:00 2026\nSubject: raz\n"), "{text}");
        assert!(text.contains("\n>From here on.\n>>From there.\n"));
        let back: Vec<String> = Reader::new(file.as_slice()).map(|message| String::from_utf8(message.unwrap()).unwrap()).collect();
        assert_eq!(back, [first, second]);
        assert_eq!(Reader::new(&b"no mbox at all\n"[..]).count(), 0);
        assert_eq!(Reader::new(&b""[..]).count(), 0);
    }

    #[test]
    fn finds_what_mail_programs_leave_behind() {
        let folder = std::env::temp_dir().join(format!("betterletter-mbox-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        let put = |path: &str, text: &str| {
            let path = folder.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        put("Praca.mbox/mbox", "From a Mon Dec  7 09:00:00 2026\nSubject: x\n\nx\n");
        put("Praca.mbox/table_of_contents", "x");
        put("V10/Dom.mbox/AB-CD/Data/1/Messages/1.emlx", "13\nSubject: x\n\ny<plist/>");
        put("V10/Dom.mbox/Rachunki.mbox/AB-CD/Data/Messages/2.emlx", "13\nSubject: x\n\ny<plist/>");
        put("thunderbird/Inbox", "From - Mon\nSubject: x\n\nx\n");
        put("thunderbird/Inbox.msf", "nothing");
        put("listy/raz.eml", "Subject: x\n\nx");
        put("listy/notatki.txt", "x");
        let mut found: Vec<(String, usize)> = sources(&folder).into_iter().map(|source| (source.name, source.files.len())).collect();
        found.sort();
        assert_eq!(found, [("Dom".into(), 1), ("Inbox".into(), 1), ("Praca".into(), 1), ("Rachunki".into(), 1), ("listy".into(), 1)]);
        assert_eq!(emlx(b"13\nSubject: x\n\ny<plist/>"), Some(&b"Subject: x\n\ny"[..]));
        assert_eq!(emlx(b"99\nshort"), None);
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
