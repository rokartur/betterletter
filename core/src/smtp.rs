//! Sends a message over SMTP submission (RFC 5321, 6409 and 4954).

use std::io::{BufRead as _, BufReader, Write as _};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;

use crate::address::{ascii_domain, split};
use crate::error::{Error, Reason, Result};
use crate::imap::Secret;
use crate::net::{Accepted, Stream};
use crate::provider::{Security, Server};

pub struct Client {
    stream: BufReader<Stream>,
    /// What EHLO answered, a keyword and its arguments per line, in capitals.
    extensions: Vec<String>,
    trace: bool,
}

struct Reply {
    code: u16,
    lines: Vec<String>,
}

impl Reply {
    fn text(&self) -> String {
        self.lines.iter().map(|line| line.trim()).filter(|line| !line.is_empty()).collect::<Vec<_>>().join(" ")
    }

    /// 4xx passes by itself; 5xx does not.
    fn error(&self) -> Error {
        let said = if self.text().is_empty() { Reason::Status(self.code).into() } else { self.text().into() };
        if self.code / 100 == 4 { Error::Offline(said) } else { Error::Refused(said) }
    }
}

impl Client {
    pub fn connect(server: &Server, accepted: &Accepted) -> Result<Client> {
        let mut client = Client::over(Stream::connect(server, accepted)?);
        client.expect(220)?;
        client.hello()?;
        if server.security == Security::StartTls {
            if client.extension("STARTTLS").is_none() {
                return Err(Error::Refused(Reason::NoEncryption(server.host.clone(), server.port).into()));
            }
            client.command("STARTTLS", 220)?;
            // Whatever came with the answer was not encrypted, so none of it counts.
            client = Client::over(client.stream.into_inner().secure(&server.host, accepted)?);
            client.hello()?;
        }
        Ok(client)
    }

    fn over(stream: Stream) -> Client {
        Client { stream: BufReader::new(stream), extensions: Vec::new(), trace: std::env::var_os("BETTERLETTER_TRACE").is_some() }
    }

    /// Greets with a literal in place of this computer's name, which is nobody's business.
    fn hello(&mut self) -> Result<()> {
        let reply = match self.command("EHLO [127.0.0.1]", 250) {
            Err(Error::Refused(_)) => self.command("HELO [127.0.0.1]", 250)?,
            reply => reply?,
        };
        self.extensions = reply.lines.into_iter().skip(1).map(|line| line.to_ascii_uppercase()).collect();
        Ok(())
    }

    /// The arguments of an extension the server offers.
    fn extension(&self, name: &str) -> Option<&str> {
        self.extensions.iter().find_map(|line| {
            let (own, rest) = line.split_once([' ', '=']).unwrap_or((line, ""));
            (own == name).then_some(rest)
        })
    }

    pub fn sign_in(&mut self, user: &str, secret: &Secret) -> Result<()> {
        // A relay in the own network may ask for no sign-in at all.
        let Some(ways) = self.extension("AUTH").map(str::to_string) else { return Ok(()) };
        let offers = |way: &str| ways.split_whitespace().any(|own| own == way);
        let result = match secret {
            Secret::Token(token) => self.authenticate(&format!("AUTH XOAUTH2 {}", BASE64.encode(format!("user={user}\x01auth=Bearer {token}\x01\x01"))), &[]),
            Secret::Password(password) if offers("PLAIN") || !offers("LOGIN") => self.authenticate(&format!("AUTH PLAIN {}", BASE64.encode(format!("\0{user}\0{password}"))), &[]),
            Secret::Password(password) => self.authenticate("AUTH LOGIN", &[BASE64.encode(user), BASE64.encode(password)]),
        };
        result.map_err(|error| match error {
            Error::Refused(text) => Error::SignIn(text),
            other => other,
        })
    }

    fn authenticate(&mut self, command: &str, answers: &[String]) -> Result<()> {
        self.note(">", "AUTH …");
        self.write(&format!("{command}\r\n"))?;
        let mut answers = answers.iter();
        loop {
            let reply = self.reply()?;
            match reply.code {
                235 => return Ok(()),
                // An OAuth refusal comes as a challenge first; an empty answer asks for the reason.
                334 => self.write(&format!("{}\r\n", answers.next().map(String::as_str).unwrap_or_default()))?,
                _ => return Err(reply.error()),
            }
        }
    }

    /// Hands `message` to the server for every one of `recipients`, or for none of them.
    pub fn send(&mut self, from: &str, recipients: &[String], message: &[u8]) -> Result<()> {
        if let Some(limit) = self.extension("SIZE").and_then(|size| size.trim().parse::<usize>().ok()).filter(|limit| *limit > 0 && message.len() > *limit) {
            return Err(Error::Refused(Reason::TooLarge(message.len().div_ceil(1 << 20) as u64, (limit >> 20) as u64).into()));
        }
        let international = !message_is_ascii(from, recipients);
        if international && self.extension("SMTPUTF8").is_none() {
            return Err(Error::Refused(Reason::Letters.into()));
        }
        let mut mail = format!("MAIL FROM:<{}>", path(from));
        if self.extension("SIZE").is_some() {
            mail += &format!(" SIZE={}", message.len());
        }
        if self.extension("8BITMIME").is_some() && !message.is_ascii() {
            mail += " BODY=8BITMIME";
        }
        if international {
            mail += " SMTPUTF8";
        }
        self.command(&mail, 250)?;
        let mut refused = Vec::new();
        for recipient in recipients {
            self.write(&format!("RCPT TO:<{}>\r\n", path(recipient)))?;
            let reply = self.reply()?;
            if !matches!(reply.code, 250..=252) {
                refused.push((recipient, reply));
            }
        }
        if let Some((_, first)) = refused.first() {
            let error = first.error();
            let said = refused.iter().map(|(recipient, reply)| format!("{recipient}: {}", reply.text())).collect::<Vec<_>>().join("\n");
            let _ = self.command("RSET", 250);
            return Err(if matches!(error, Error::Offline(_)) { Error::Offline(said.into()) } else { Error::Refused(said.into()) });
        }
        self.command("DATA", 354)?;
        self.write_message(message)?;
        // Servers check a message for a while before they take it.
        self.stream.get_ref().set_timeout(std::time::Duration::from_secs(300))?;
        // A dot at the end makes the message whole, so a server that has it may send it even though its answer got lost.
        let reply = self.reply().map_err(|error| Error::Unconfirmed(error.to_string().into()))?;
        if reply.code == 250 { Ok(()) } else { Err(reply.error()) }
    }

    fn write_message(&mut self, message: &[u8]) -> Result<()> {
        let mut data = Vec::with_capacity(message.len() + message.len() / 50 + 8);
        for line in message.split(|byte| *byte == b'\n') {
            let line = line.strip_suffix(b"\r").unwrap_or(line);
            if line.starts_with(b".") {
                data.push(b'.');
            }
            data.extend(line);
            data.extend(b"\r\n");
        }
        // The split leaves an empty last line when the message ends in one already.
        if message.ends_with(b"\n") {
            data.truncate(data.len() - 2);
        }
        data.extend(b".\r\n");
        self.note(">", &format!("({} bytes)", message.len()));
        self.stream.get_mut().write_all(&data)?;
        self.stream.get_mut().flush()?;
        Ok(())
    }

    pub fn quit(mut self) {
        let _ = self.stream.get_ref().set_timeout(std::time::Duration::from_secs(2));
        let _ = self.command("QUIT", 221);
    }

    fn command(&mut self, line: &str, expected: u16) -> Result<Reply> {
        self.note(">", line);
        self.write(&format!("{line}\r\n"))?;
        self.expect(expected)
    }

    fn expect(&mut self, code: u16) -> Result<Reply> {
        let reply = self.reply()?;
        if reply.code == code { Ok(reply) } else { Err(reply.error()) }
    }

    fn reply(&mut self) -> Result<Reply> {
        let mut lines = Vec::new();
        loop {
            let mut line = Vec::new();
            self.stream.read_until(b'\n', &mut line)?;
            if !line.ends_with(b"\n") {
                return Err(std::io::Error::from(std::io::ErrorKind::UnexpectedEof).into());
            }
            let line = String::from_utf8_lossy(&line).trim_end().to_string();
            self.note("<", &line);
            let code: u16 = line.get(..3).and_then(|code| code.parse().ok()).ok_or_else(|| Error::Protocol(Reason::NotMail("SMTP".into()).into()))?;
            lines.push(line.get(4..).unwrap_or_default().to_string());
            if line.as_bytes().get(3) != Some(&b'-') {
                return Ok(Reply { code, lines });
            }
            if lines.len() > 1000 {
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
            eprintln!("smtp {direction} {text}");
        }
    }
}

/// Whether every address can be written in ASCII, its domain as punycode.
fn message_is_ascii(from: &str, recipients: &[String]) -> bool {
    path(from).is_ascii() && recipients.iter().all(|recipient| path(recipient).is_ascii())
}

/// The address as an envelope carries it: a domain outside ASCII goes as punycode.
fn path(email: &str) -> String {
    match split(email) {
        Some((local, domain)) if !domain.is_ascii() => format!("{local}@{}", ascii_domain(domain)),
        // An address never carries what would end the command.
        _ => email.replace(['\r', '\n', '<', '>', ' '], ""),
    }
}

#[cfg(test)]
mod tests {
    use std::net::{TcpListener, TcpStream};
    use std::thread::JoinHandle;

    use super::*;

    fn script(steps: Vec<(&'static str, &'static str)>) -> (Client, JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let mut stream = BufReader::new(listener.accept().unwrap().0);
            let mut data = Vec::new();
            for (expected, answer) in steps {
                loop {
                    if expected.is_empty() {
                        break;
                    }
                    let mut line = String::new();
                    stream.read_line(&mut line).unwrap();
                    if line.starts_with(expected) {
                        break;
                    }
                    // Lines of the message, up to its final dot.
                    assert!(expected == ".\r\n", "expected {expected:?}, got {line:?}");
                    data.push(line);
                }
                stream.get_mut().write_all(answer.as_bytes()).unwrap();
            }
            data
        });
        (Client::over(Stream::Plain(TcpStream::connect(address).unwrap())), server)
    }

    #[test]
    fn sends_a_message_and_stuffs_its_dots() {
        let (mut client, server) = script(vec![
            ("EHLO [127.0.0.1]\r\n", "250-mx\r\n250-SIZE 1000\r\n250-AUTH PLAIN LOGIN\r\n250 8BITMIME\r\n"),
            ("AUTH PLAIN AGphbgB0YWpuZQ==\r\n", "235 ok\r\n"),
            ("MAIL FROM:<jan@example.com> SIZE=34\r\n", "250 ok\r\n"),
            ("RCPT TO:<anna@xn--w-uga1v8h.pl>\r\n", "250 ok\r\n"),
            ("DATA\r\n", "354 go\r\n"),
            (".\r\n", "250 queued\r\n"),
        ]);
        client.hello().unwrap();
        client.sign_in("jan", &Secret::Password("tajne".into())).unwrap();
        client.send("jan@example.com", &["anna@żółw.pl".into()], b"Subject: x\r\n\r\n.hidden\n..two\r\nend\r\n").unwrap();
        assert_eq!(server.join().unwrap(), ["Subject: x\r\n", "\r\n", "..hidden\r\n", "...two\r\n", "end\r\n"]);
    }

    #[test]
    fn a_refused_recipient_stops_the_whole_message() {
        let (mut client, server) = script(vec![
            ("EHLO", "250 mx\r\n"),
            ("MAIL", "250 ok\r\n"),
            ("RCPT TO:<a@example.com>", "250 ok\r\n"),
            ("RCPT TO:<b@example.com>", "550-5.1.1 no such\r\n550 user\r\n"),
            ("RSET", "250 ok\r\n"),
        ]);
        client.hello().unwrap();
        let error = client.send("jan@example.com", &["a@example.com".into(), "b@example.com".into()], b"x").unwrap_err();
        assert_eq!(error, Error::Refused("b@example.com: 5.1.1 no such user".into()));
        server.join().unwrap();
    }

    #[test]
    fn tells_a_wrong_password_from_a_busy_server() {
        let (mut client, server) = script(vec![
            ("EHLO", "250-mx\r\n250 AUTH XOAUTH2 LOGIN\r\n"),
            ("AUTH LOGIN\r\n", "334 VXNlcm5hbWU6\r\n"),
            ("amFu\r\n", "334 UGFzc3dvcmQ6\r\n"),
            ("xYI=\r\n", "535 5.7.8 wrong\r\n"),
            ("AUTH XOAUTH2 ", "334 e30=\r\n"),
            ("\r\n", "454 4.7.0 later\r\n"),
        ]);
        client.hello().unwrap();
        assert_eq!(client.sign_in("jan", &Secret::Password("ł".into())), Err(Error::SignIn("5.7.8 wrong".into())));
        assert_eq!(client.sign_in("jan", &Secret::Token("t".into())), Err(Error::Offline("4.7.0 later".into())));
        server.join().unwrap();
    }

    #[test]
    fn a_message_over_the_servers_limit_is_not_sent() {
        let (mut client, server) = script(vec![("EHLO", "250-mx\r\n250 SIZE 10\r\n")]);
        client.hello().unwrap();
        assert!(matches!(client.send("a@b.pl", &["c@d.pl".into()], &[b'x'; 11]), Err(Error::Refused(_))));
        server.join().unwrap();
    }

    #[test]
    fn an_address_cannot_smuggle_a_command() {
        assert_eq!(path("a@b.pl>\r\nRCPT TO:<c@d.pl"), "a@b.plRCPTTO:c@d.pl");
    }
}
