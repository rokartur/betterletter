//! POP3 (RFC 1939, 2449 and 2595), for servers that only hand new mail out.

use std::io::{BufRead as _, BufReader, Write as _};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;

use crate::error::{Error, Reason, Result, Said};
use crate::imap::Secret;
use crate::net::{Accepted, Closer, Stream};
use crate::provider::{Security, Server};

/// A message waiting on the server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Waiting {
    /// Its number for this session only.
    pub number: u32,
    /// Its name for good.
    pub uidl: String,
}

pub struct Client {
    stream: BufReader<Stream>,
    trace: bool,
}

/// No message is that large; a server that never stops must not fill the memory.
const LARGEST: usize = 200 << 20;

impl Client {
    pub fn connect(server: &Server, accepted: &Accepted) -> Result<Client> {
        let mut client = Client::over(Stream::connect(server, accepted)?);
        client.answer()?;
        if server.security == Security::StartTls {
            client.command("STLS")?;
            // Whatever came with the answer was not encrypted, so none of it counts.
            client = Client::over(client.stream.into_inner().secure(&server.host, accepted)?);
        }
        Ok(client)
    }

    fn over(stream: Stream) -> Client {
        Client { stream: BufReader::new(stream), trace: std::env::var_os("BETTERLETTER_TRACE").is_some() }
    }

    pub fn closer(&self) -> Result<Closer> {
        self.stream.get_ref().closer()
    }

    pub fn sign_in(&mut self, user: &str, secret: &Secret) -> Result<()> {
        let result = match secret {
            Secret::Token(token) => {
                self.note(">", "AUTH …");
                self.write(&format!("AUTH XOAUTH2 {}\r\n", BASE64.encode(format!("user={user}\x01auth=Bearer {token}\x01\x01"))))?;
                match self.answer() {
                    // A refusal comes as a challenge first; an empty answer asks for the reason.
                    Err(Error::Protocol(Said::Theirs(text))) if text.starts_with('+') => {
                        self.write("\r\n")?;
                        self.answer()
                    }
                    answer => answer,
                }
            }
            Secret::Password(password) => {
                if [user, password].iter().any(|word| word.contains(['\r', '\n'])) {
                    return Err(Error::SignIn("a password has no line breaks".into()));
                }
                self.command(&format!("USER {user}")).and_then(|_| {
                    self.note(">", "PASS …");
                    self.write(&format!("PASS {password}\r\n"))?;
                    self.answer()
                })
            }
        };
        result.map(|_| ()).map_err(|error| match error {
            // Another program is reading the mailbox: that passes.
            Error::Refused(Said::Theirs(text)) if text.contains("[IN-USE]") || text.contains("[LOGIN-DELAY]") || text.contains("[SYS/TEMP]") => Error::Offline(text.into()),
            Error::Refused(said) => Error::SignIn(said),
            other => other,
        })
    }

    /// What waits on the server, the oldest first.
    pub fn list(&mut self) -> Result<Vec<Waiting>> {
        self.command("UIDL")?;
        let answer = self.lines()?;
        let lines = String::from_utf8_lossy(&answer).into_owned();
        Ok(lines.lines().filter_map(|line| line.trim().split_once(' ')).filter_map(|(number, uidl)| Some(Waiting { number: number.parse().ok()?, uidl: uidl.trim().to_string() })).collect())
    }

    pub fn fetch(&mut self, number: u32) -> Result<Vec<u8>> {
        self.command(&format!("RETR {number}"))?;
        self.lines()
    }

    /// Deletes a message; the server does it when the session ends well.
    pub fn delete(&mut self, number: u32) -> Result<()> {
        self.command(&format!("DELE {number}")).map(|_| ())
    }

    pub fn quit(mut self) -> Result<()> {
        self.stream.get_ref().set_timeout(std::time::Duration::from_secs(10))?;
        self.command("QUIT").map(|_| ())
    }

    fn command(&mut self, line: &str) -> Result<String> {
        self.note(">", line);
        self.write(&format!("{line}\r\n"))?;
        self.answer()
    }

    fn answer(&mut self) -> Result<String> {
        let line = String::from_utf8_lossy(&self.line()?).trim_end().to_string();
        self.note("<", &line);
        if let Some(text) = line.strip_prefix("+OK") {
            return Ok(text.trim().to_string());
        }
        match line.strip_prefix("-ERR") {
            Some(text) => Err(Error::Refused(text.trim().into())),
            None if line.starts_with('+') => Err(Error::Protocol(line.into())),
            None => Err(Error::Protocol(Reason::NotMail("POP".into()).into())),
        }
    }

    fn line(&mut self) -> Result<Vec<u8>> {
        let mut line = Vec::new();
        self.stream.read_until(b'\n', &mut line)?;
        if line.ends_with(b"\n") { Ok(line) } else { Err(std::io::Error::from(std::io::ErrorKind::UnexpectedEof).into()) }
    }

    /// Lines up to the one with a dot alone; a second dot at the start of a line is there only to tell them apart.
    fn lines(&mut self) -> Result<Vec<u8>> {
        let mut text = Vec::new();
        loop {
            let line = self.line()?;
            if line == b".\r\n" || line == b".\n" {
                return Ok(text);
            }
            text.extend(line.strip_prefix(b".").unwrap_or(&line));
            if text.len() > LARGEST {
                return Err(Error::Protocol(Reason::Garbled("it does not end".into()).into()));
            }
        }
    }

    fn write(&mut self, text: &str) -> Result<()> {
        self.stream.get_mut().write_all(text.as_bytes())?;
        self.stream.get_mut().flush()?;
        Ok(())
    }

    fn note(&self, direction: &str, text: &str) {
        if self.trace {
            eprintln!("pop {direction} {text}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::Pop;

    #[test]
    fn lists_fetches_and_deletes() {
        let pop = Pop::start("jan", "tajne", &["Subject: raz\r\n\r\nPierwszy\r\n.kropka na początku\r\n", "Subject: dwa\r\n\r\nDrugi\r\n"]);
        let mut client = Client::connect(&pop.server(), &vec![]).unwrap();
        assert_eq!(client.sign_in("jan", &Secret::Password("nie to".into())), Err(Error::SignIn("wrong password".into())));
        client.sign_in("jan", &Secret::Password("tajne".into())).unwrap();
        let waiting = client.list().unwrap();
        assert_eq!(waiting.iter().map(|message| message.uidl.as_str()).collect::<Vec<_>>(), ["id-1", "id-2"]);
        assert_eq!(String::from_utf8(client.fetch(1).unwrap()).unwrap(), "Subject: raz\r\n\r\nPierwszy\r\n.kropka na początku\r\n");
        client.delete(1).unwrap();
        assert!(matches!(client.fetch(9), Err(Error::Refused(_))));
        assert_eq!(pop.left(), 2, "nothing is gone before the session ends");
        client.quit().unwrap();
        assert_eq!(pop.left(), 1);
    }
}
