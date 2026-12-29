use std::fmt;
use std::io;
use std::path::Path;

use serde::{Deserialize, Serialize};

pub type Result<T, E = Error> = std::result::Result<T, E>;

/// What went wrong, by what the user can do about it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Error {
    /// No answer: no network, a host that does not resolve, a timeout, a dropped connection. Trying again later helps.
    Offline(Said),
    /// The server refused the user name and password, or the token.
    SignIn(Said),
    /// The OAuth grant is gone or was never given: only signing in again helps.
    SignInAgain(Said),
    /// The server's certificate is not trusted.
    Certificate(Certificate),
    /// The server understood the request and said no, or the app knew better than to ask.
    Refused(Said),
    /// The server's answer made no sense.
    Protocol(Said),
    /// The connection broke after a message was handed over and before the server said it has it.
    Unconfirmed(Said),
    /// The local database or a file.
    Store(Said),
    /// The user took the app offline, and this cannot be done without the server.
    Paused,
}

/// The words of an error.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Said {
    /// As the server or the system put it.
    Theirs(String),
    /// The app's own, which it has in the user's language.
    Own(Reason),
}

/// What the app itself says went wrong.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Reason {
    // On the way to a server.
    NoNetwork,
    /// No host of this name.
    NoHost(String),
    /// No answer from this host.
    NoAnswer(String),
    /// The host is there, and nothing listens on this port of it.
    NobodyIn(String, u16),
    Slow,
    HungUp,
    /// No mail server for this domain.
    NoServer(String),
    // At the server.
    /// It speaks something other than this protocol.
    NotMail(String),
    NoEncryption(String, u16),
    /// No secure connection to this host, and why not.
    Insecure(String, String),
    /// What was wrong with its answer, in English: the user can do nothing with it.
    Garbled(String),
    /// It refused and said nothing.
    Silent,
    /// It answered with this number and nothing else.
    Status(u16),
    NoPasswords,
    // Signing in.
    Cancelled,
    NoBrowser,
    NoPermission,
    NothingKept,
    NoClient,
    /// The keychain did not do as asked, in its own words.
    Keychain(String),
    // Accounts and folders.
    AccountTwice(String),
    AccountGone,
    FolderGone,
    NoFolder,
    /// Something of this name is there already.
    Taken(String),
    NoName,
    /// The server puts this sign between the names of folders.
    Splits(char),
    NotThere,
    // Messages.
    MessageGone,
    MessageBroken,
    NotHere,
    NoAttachments,
    NoMail,
    NoRecipients,
    NotAnAddress(String),
    /// It is encrypted for a key that is not here.
    NoKey,
    /// It is encrypted in a way nobody here knows, or was damaged.
    BadSeal,
    /// There is no certificate for this address that could be used.
    NoCertificate(String),
    /// The server takes no addresses with letters outside a-z.
    Letters,
    /// The size of the message and what the server takes, in MB.
    TooLarge(u64, u64),
    // On this computer.
    File(String, Trouble),
    /// A file could not be made, and nobody says why.
    NotMade,
    /// A script of a rule, and what it said.
    Script(String, String),
    /// The mail was last opened by a newer version of the app.
    Newer,
    MacOnly,
    /// A mistake of the people who wrote the app.
    Bug,
}

/// What is wrong with a file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Trouble {
    Gone,
    Forbidden,
    Full,
    /// In the system's own words.
    Else(String),
}

/// A certificate the system does not trust, with what the user needs to decide about it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Certificate {
    pub host: String,
    pub reason: Distrust,
    /// SHA-256 of the server's own certificate, as `AB:CD:…`.
    pub fingerprint: String,
}

/// Why the system does not trust a certificate.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Distrust {
    Expired,
    /// It is valid from a later day on.
    Early,
    Revoked,
    /// Nobody this computer knows vouches for it.
    Issuer,
    /// It belongs to another host.
    Host,
    /// In the system's own words.
    Else(String),
}

impl fmt::Display for Distrust {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Distrust::Expired => "the certificate has expired",
            Distrust::Early => "the certificate is not valid yet",
            Distrust::Revoked => "the certificate was revoked",
            Distrust::Issuer => "the certificate comes from an issuer this computer does not know",
            Distrust::Host => "the certificate belongs to another host",
            Distrust::Else(text) => text,
        })
    }
}

/// In English, for the log; the app has these in the user's language.
impl fmt::Display for Reason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Reason::NoNetwork => "there is no network",
            Reason::NoHost(host) => return write!(f, "{host} cannot be found"),
            Reason::NoAnswer(host) => return write!(f, "{host} does not answer"),
            Reason::NobodyIn(host, port) => return write!(f, "nothing answers at {host}:{port}"),
            Reason::Slow => "the server did not answer in time",
            Reason::HungUp => "the server closed the connection",
            Reason::NoServer(domain) => return write!(f, "no mail server found for {domain}"),
            Reason::NotMail(protocol) => return write!(f, "there is no {protocol} server there"),
            Reason::NoEncryption(host, port) => return write!(f, "{host} offers no encryption on port {port}"),
            Reason::Insecure(host, why) => return write!(f, "no secure connection to {host}: {why}"),
            Reason::Garbled(what) => return write!(f, "the answer of the server made no sense: {what}"),
            Reason::Silent => "the server refused",
            Reason::Status(status) => return write!(f, "the server answered {status}"),
            Reason::NoPasswords => "the server takes no passwords on this connection",
            Reason::Cancelled => "cancelled",
            Reason::NoBrowser => "the browser did not come back in time",
            Reason::NoPermission => "the provider gave no lasting permission",
            Reason::NothingKept => "nothing is saved for this account",
            Reason::NoClient => "the app has no client ID for this provider",
            Reason::Keychain(why) => return write!(f, "the keychain: {why}"),
            Reason::AccountTwice(email) => return write!(f, "{email} is already here"),
            Reason::AccountGone => "the account is gone",
            Reason::FolderGone => "the folder is gone",
            Reason::NoFolder => "the account has no such folder yet",
            Reason::Taken(name) => return write!(f, "{name} is already there"),
            Reason::NoName => "this cannot be the name of a folder",
            Reason::Splits(sign) => return write!(f, "the server puts {sign} between the names of folders"),
            Reason::NotThere => "a folder cannot go there",
            Reason::MessageGone => "the message is no longer on the server",
            Reason::MessageBroken => "the message cannot be read",
            Reason::NotHere => "the message is not on this computer yet",
            Reason::NoAttachments => "the message has no files that could be taken out",
            Reason::NoMail => "there is no mail in it",
            Reason::NoRecipients => "the message has no recipients",
            Reason::NotAnAddress(text) => return write!(f, "{text} is not an email address"),
            Reason::NoKey => "the message is encrypted for a key that is not here",
            Reason::BadSeal => "the message is encrypted in an unknown way or damaged",
            Reason::NoCertificate(email) => return write!(f, "there is no trusted certificate for {email}"),
            Reason::Letters => "the server takes no addresses with characters outside a-z",
            Reason::TooLarge(size, limit) => return write!(f, "the message has {size} MB and the server takes up to {limit} MB"),
            Reason::File(name, Trouble::Gone) => return write!(f, "{name} is not there"),
            Reason::File(name, Trouble::Forbidden) => return write!(f, "{name} is out of reach for the app"),
            Reason::File(name, Trouble::Full) => return write!(f, "there is no room left for {name}"),
            Reason::File(name, Trouble::Else(why)) | Reason::Script(name, why) => return write!(f, "{name}: {why}"),
            Reason::NotMade => "the file could not be made",
            Reason::Newer => "the mail on this computer is from a newer version of BetterLetter",
            Reason::MacOnly => "this works on a Mac only",
            Reason::Bug => "something went wrong inside the app",
        })
    }
}

impl fmt::Display for Said {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Said::Theirs(text) => f.write_str(text),
            Said::Own(reason) => reason.fmt(f),
        }
    }
}

impl From<Reason> for Said {
    fn from(reason: Reason) -> Said {
        Said::Own(reason)
    }
}

impl From<String> for Said {
    fn from(text: String) -> Said {
        // A server that has nothing to say for itself.
        if text.trim().is_empty() { Said::Own(Reason::Silent) } else { Said::Theirs(text) }
    }
}

impl From<&str> for Said {
    fn from(text: &str) -> Said {
        text.to_string().into()
    }
}

impl Error {
    /// Something that could not be done with a file, which is called by its name alone.
    pub fn file(path: &Path, error: io::Error) -> Error {
        let name = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned();
        let trouble = match error.kind() {
            io::ErrorKind::NotFound => Trouble::Gone,
            io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem => Trouble::Forbidden,
            io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => Trouble::Full,
            _ => Trouble::Else(error.to_string()),
        };
        Error::Store(Reason::File(name, trouble).into())
    }

    /// Whether the same request can work later without the user doing anything.
    pub fn is_temporary(&self) -> bool {
        matches!(self, Error::Offline(_) | Error::Protocol(_))
    }

    pub fn needs_user(&self) -> bool {
        matches!(self, Error::SignIn(_) | Error::SignInAgain(_) | Error::Certificate(_))
    }

    /// Its words, for a place that says already what kind it is.
    pub fn said(&self) -> Said {
        match self {
            Error::Offline(said) | Error::SignIn(said) | Error::SignInAgain(said) | Error::Refused(said) | Error::Protocol(said) | Error::Unconfirmed(said) | Error::Store(said) => said.clone(),
            Error::Certificate(_) | Error::Paused => self.to_string().into(),
        }
    }

    /// Whether it is about the way to the server and says nothing about what was asked for.
    pub fn is_on_the_way(&self) -> bool {
        self.is_temporary() || self.needs_user() || *self == Error::Paused
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Offline(said) | Error::SignIn(said) | Error::SignInAgain(said) | Error::Refused(said) | Error::Protocol(said) | Error::Unconfirmed(said) | Error::Store(said) => said.fmt(f),
            Error::Certificate(certificate) => write!(f, "{}: {}", certificate.host, certificate.reason),
            Error::Paused => f.write_str("the app works offline"),
        }
    }
}

impl std::error::Error for Error {}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Error {
        Error::Offline(match error.kind() {
            // A read timeout is WouldBlock on Unix.
            io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => Reason::Slow.into(),
            io::ErrorKind::UnexpectedEof | io::ErrorKind::ConnectionReset | io::ErrorKind::BrokenPipe | io::ErrorKind::ConnectionAborted => Reason::HungUp.into(),
            io::ErrorKind::NetworkDown | io::ErrorKind::NetworkUnreachable | io::ErrorKind::HostUnreachable => Reason::NoNetwork.into(),
            _ => error.to_string().into(),
        })
    }
}

impl From<rusqlite::Error> for Error {
    fn from(error: rusqlite::Error) -> Error {
        Error::Store(error.to_string().into())
    }
}

impl From<serde_json::Error> for Error {
    fn from(error: serde_json::Error) -> Error {
        Error::Store(error.to_string().into())
    }
}
