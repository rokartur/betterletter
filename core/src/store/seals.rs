//! Mail sealed with S/MIME, as the store keeps it. What takes a key to read is never written down open: it stays in
//! memory until the app quits, and the disk has the message the way it travelled.

use std::path::Path;
use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use rusqlite::{OptionalExtension as _, Transaction, params};
use serde::{Deserialize, Serialize};

use super::{Store, add_files, index, set_body};
use crate::asn1::Nodes;
use crate::error::{Distrust, Error, Reason, Result};
use crate::html;
use crate::keyring::Nobody;
use crate::mime::{Attachment, Body, Whole};
use crate::model::{AttachmentId, BodyState, Conversation, File, Message, MessageId, Seal};
use crate::smime::{self, Check, Signature};
use crate::x509::Cert;

/// Who signed a message, and how far that can be believed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Signed {
    /// The signer's certificate first, unless it did not come along; then those that vouch for it.
    pub certs: Vec<Cert>,
    /// When it was signed, as the signer says.
    pub at: Option<i64>,
    pub standing: Standing,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Standing {
    /// The message is as the signer left it, and the signer is who it says it is from.
    Good,
    /// It was changed after it was signed.
    Changed,
    /// Nobody here can tell: the certificate did not come along, or the method is not known.
    Unknown,
    /// It is as the signer left it, but nobody this computer trusts vouches for them.
    Distrusted(Distrust),
    /// The certificate was made out to other addresses than the one the message is from.
    Another,
}

/// What the app learnt of a sealed message since it runs.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Opened {
    pub signed: Option<Signed>,
    /// Why it stays closed, or why nobody could look at its signature.
    pub failure: Option<Error>,
    pub(crate) inside: Option<Inside>,
}

impl Opened {
    /// It could not be opened, and this is why.
    pub fn failed(failure: Error) -> Opened {
        Opened { failure: Some(failure), ..Opened::default() }
    }

    /// It was encrypted, and lies open now.
    pub fn is_open(&self) -> bool {
        self.inside.is_some()
    }
}

/// What only somebody with the key can read.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Inside {
    subject: Option<String>,
    body: Body,
    snippet: String,
    files: Vec<File>,
    whole: Arc<Vec<u8>>,
}

impl Inside {
    /// Reads what stood under the seal of `message`: a message of its own.
    pub fn of(message: MessageId, whole: Vec<u8>, subject: Option<String>) -> Option<Inside> {
        let read = Whole::parse(whole.clone())?;
        let file = |(own, _): (Attachment, Vec<u8>)| File {
            message,
            section: own.section,
            name: own.name,
            mime: own.mime,
            size: own.size,
            encoding: own.encoding,
            cid: own.cid,
            inline: own.inline,
            ..File::default()
        };
        let body = read.body();
        Some(Inside { subject, snippet: html::snippet(&body.text), body, files: read.attachments().into_iter().map(file).collect(), whole: Arc::new(whole) })
    }

    pub fn body(&self) -> &Body {
        &self.body
    }

    pub fn files(&self) -> &[File] {
        &self.files
    }
}

/// The sealed messages that were opened, the last one last. Their files have numbers below nought, which no file on the
/// disk has.
#[derive(Default)]
pub(super) struct Table {
    messages: Vec<(MessageId, Opened)>,
    files: AttachmentId,
}

/// How much of what was opened is kept in memory. More than that is opened again when someone comes back to it.
const KEPT: usize = 64 << 20;

impl Table {
    fn put(&mut self, message: MessageId, mut opened: Opened) {
        self.messages.retain(|(own, _)| *own != message);
        for file in opened.inside.iter_mut().flat_map(|inside| &mut inside.files) {
            self.files -= 1;
            file.id = self.files;
        }
        self.messages.push((message, opened));
        let size = |(_, opened): &(MessageId, Opened)| opened.inside.as_ref().map_or(0, |inside| inside.whole.len());
        let mut all: usize = self.messages.iter().map(size).sum();
        let last = self.messages.len() - 1;
        let mut at = 0;
        self.messages.retain(|own| {
            let goes = all > KEPT && size(own) > 0 && at < last;
            all -= if goes { size(own) } else { 0 };
            at += 1;
            !goes
        });
    }

    fn file(&mut self, id: AttachmentId) -> Option<&mut File> {
        self.messages.iter_mut().filter_map(|(_, opened)| opened.inside.as_mut()).flat_map(|inside| &mut inside.files).find(|file| file.id == id)
    }
}

/// What a whole message says to somebody without any key.
pub(crate) struct Read {
    pub seal: Seal,
    /// None when that takes a key.
    pub body: Option<Body>,
    pub files: Vec<Attachment>,
    pub signature: Option<Signature>,
}

impl Read {
    pub fn of(whole: &Whole, raw: &[u8]) -> Read {
        let open = |whole: &Whole| (Some(whole.body()), whole.attachments().into_iter().map(|(file, _)| file).collect());
        let mut seal = smime::seal(&whole.structure);
        let ((body, files), signature) = match seal {
            Seal::None => (open(whole), None),
            // Whatever it says it is, what comes out without a key was not encrypted.
            _ => match smime::unseal(raw, &Nobody) {
                Ok(Some(found)) => match found.message.and_then(Whole::parse) {
                    Some(inner) => {
                        seal = Seal::Closed;
                        (open(&inner), found.signature)
                    }
                    None => (open(whole), found.signature),
                },
                Ok(None) => {
                    seal = Seal::None;
                    (open(whole), None)
                }
                Err(error) => {
                    if error == Error::Refused(Reason::NoKey.into()) {
                        seal = Seal::Encrypted;
                    }
                    ((None, Vec::new()), None)
                }
            },
        };
        Read { seal, body, files, signature }
    }

    /// Writes down what was read of a message.
    pub fn file(&self, db: &Transaction<'_>, message: MessageId) -> Result<()> {
        db.execute("UPDATE messages SET seal = ?2 WHERE id = ?1", params![message, self.seal as i64])?;
        db.execute("DELETE FROM attachments WHERE message = ?1", [message])?;
        add_files(db, message, &self.files)?;
        match &self.body {
            Some(body) => set_body(db, message, body)?,
            None => {
                db.execute("DELETE FROM bodies WHERE message = ?1", [message])?;
                db.execute("UPDATE messages SET body = 3, snippet = '' WHERE id = ?1", [message])?;
            }
        }
        match &self.signature {
            Some(signature) => set_signature(db, message, signature),
            None => Ok(()),
        }
    }
}

/// A signature the way it is written down.
#[derive(Serialize, Deserialize)]
struct Kept {
    holds: Option<bool>,
    at: Option<i64>,
    certs: Vec<String>,
}

fn set_signature(db: &Transaction<'_>, message: MessageId, signature: &Signature) -> Result<()> {
    let holds = match signature.check {
        Check::Holds => Some(true),
        Check::Changed => Some(false),
        Check::Unknown => None,
    };
    let kept = Kept { holds, at: signature.at, certs: signature.certs.iter().map(|cert| STANDARD.encode(cert.der())).collect() };
    db.execute("INSERT OR REPLACE INTO seals (message, data) VALUES (?1, ?2)", params![message, serde_json::to_string(&kept)?])?;
    Ok(())
}

impl Store {
    fn table(&self) -> std::sync::MutexGuard<'_, Table> {
        self.table.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// What is known of a sealed message by now. None when nobody has looked at its seal since the app runs.
    pub fn opened(&self, message: MessageId) -> Option<Opened> {
        self.table().messages.iter().find(|(own, _)| *own == message).map(|(_, opened)| opened.clone())
    }

    /// Looks at what lies open of an encrypted message.
    pub(super) fn under<T>(&self, message: MessageId, read: impl FnOnce(&Inside) -> T) -> Option<T> {
        self.table().messages.iter().find(|(own, _)| *own == message)?.1.inside.as_ref().map(read)
    }

    pub(crate) fn set_opened(&self, message: MessageId, opened: Opened) {
        self.table().put(message, opened);
    }

    #[cfg(test)]
    pub(crate) fn forget_opened(&self, message: MessageId) {
        self.table().messages.retain(|(own, _)| *own != message);
    }

    /// Forgets what could not be opened or checked for want of a connection, and says which messages that were.
    pub(crate) fn forget_failures(&self) -> Vec<MessageId> {
        let mut table = self.table();
        let failed = |opened: &Opened| opened.failure.as_ref().is_some_and(|failure| matches!(failure, Error::Paused) || failure.is_on_the_way());
        let gone = table.messages.iter().filter(|(_, opened)| failed(opened)).map(|(message, _)| *message).collect();
        table.messages.retain(|(_, opened)| !failed(opened));
        gone
    }

    /// The message shows what was found under its seal.
    pub(super) fn revealed(&self, mut message: Message) -> Message {
        if message.seal == Seal::Encrypted {
            self.under(message.id, |inside| {
                message.body = BodyState::Here;
                message.snippet.clone_from(&inside.snippet);
                message.attachments = inside.files.iter().filter(|file| !file.inline).count() as u32;
                if let Some(subject) = &inside.subject {
                    message.subject.clone_from(subject);
                }
            });
        }
        message
    }

    /// The subject everybody could see of a message that says another one inside. An answer goes on with that one.
    pub fn subject_outside(&self, message: MessageId) -> Result<Option<String>> {
        if self.under(message, |inside| inside.subject.is_some()) != Some(true) {
            return Ok(None);
        }
        Ok(self.message_kept(message)?.map(|message| message.subject))
    }

    /// The same for a line of a list, whose newest message speaks for it. Files count wherever they are.
    pub(super) fn uncovered(&self, mut line: Conversation) -> Conversation {
        let has_files = |message: &MessageId| self.under(*message, |inside| inside.files.iter().any(|file| !file.inline)) == Some(true);
        line.attachments |= line.messages.iter().any(has_files);
        let newest = line.messages.last().copied().filter(|_| line.seal == Seal::Encrypted);
        newest.and_then(|newest| {
            self.under(newest, |inside| {
                line.snippet.clone_from(&inside.snippet);
                if let Some(subject) = &inside.subject {
                    line.subject.clone_from(subject);
                }
            })
        });
        line
    }

    pub(super) fn file_inside(&self, id: AttachmentId) -> Option<File> {
        let file = self.table().file(id).cloned()?;
        Some(File { path: file.path.clone().filter(|path| path.is_file()), ..file })
    }

    pub(super) fn set_path_inside(&self, id: AttachmentId, path: &Path) {
        if let Some(file) = self.table().file(id) {
            file.path = Some(path.to_path_buf());
        }
    }

    /// The message as it was before it was encrypted, when it lies open.
    pub(crate) fn whole_inside(&self, message: MessageId) -> Option<Arc<Vec<u8>>> {
        self.under(message, |inside| inside.whole.clone())
    }

    /// Books what a whole message says without any key: its text, or that it takes one.
    pub(crate) fn set_read(&self, message: MessageId, read: &Read) -> Result<()> {
        self.write(|db| read.file(db, message))
    }

    /// The signature of a message anyone can read, once all of it was looked at. Whether to believe the signer is asked
    /// anew each time.
    pub(crate) fn signature(&self, message: MessageId) -> Result<Option<Signature>> {
        let data: Option<String> = self.read(|db| Ok(db.query_row("SELECT data FROM seals WHERE message = ?1", [message], |row| row.get(0)).optional()?))?;
        let Some(kept) = data.and_then(|data| serde_json::from_str::<Kept>(&data).ok()) else { return Ok(None) };
        let check = match kept.holds {
            Some(true) => Check::Holds,
            Some(false) => Check::Changed,
            None => Check::Unknown,
        };
        let certs = kept.certs.iter().filter_map(|cert| Cert::read(&STANDARD.decode(cert).ok()?)).collect();
        Ok(Some(Signature { certs, at: kept.at, check }))
    }

    pub(crate) fn set_signature(&self, message: MessageId, signature: &Signature) -> Result<()> {
        self.write(|db| set_signature(db, message, signature))
    }

    /// Keeps the certificates that came with believed signatures of `email`, so that answers can be encrypted for them.
    /// `certs` has those of the signer and those that vouch for them.
    pub(crate) fn keep_certificates(&self, email: &str, certs: &[Cert]) -> Result<()> {
        let along: Vec<u8> = certs.iter().filter(|cert| cert.authority).flat_map(|cert| cert.der().iter().copied()).collect();
        self.write(|db| {
            for cert in certs.iter().filter(|cert| cert.is_for(email) && cert.seals()) {
                db.execute("INSERT OR REPLACE INTO certificates (email, der, along) VALUES (?1, ?2, ?3)", params![email, cert.der(), along])?;
            }
            Ok(())
        })
    }

    /// The certificates kept for an address, each with those that vouch for it.
    pub(crate) fn certificates(&self, email: &str) -> Result<Vec<Vec<Cert>>> {
        self.read(|db| {
            let mut statement = db.prepare_cached("SELECT der, along FROM certificates WHERE email = ?1")?;
            let rows = statement.query_map([email], |row| Ok((row.get::<_, Vec<u8>>(0)?, row.get::<_, Vec<u8>>(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows.iter().map(|(own, along)| Cert::read(own).into_iter().chain(Nodes::new(along).filter_map(|node| Cert::read(node.whole))).collect()).collect())
        })
    }

    /// Lets a search find an encrypted message by its words.
    pub(crate) fn index_sealed(&self, message: MessageId, text: &str) -> Result<()> {
        self.write(|db| index(db, message, text))
    }

    /// The same for those that lie open now.
    pub(crate) fn index_opened(&self) -> Result<()> {
        let open: Vec<(MessageId, String)> = self.table().messages.iter().filter_map(|(message, opened)| Some((*message, opened.inside.as_ref()?.body.text.clone()))).collect();
        self.write(|db| open.iter().try_for_each(|(message, text)| index(db, *message, text)))
    }

    /// Takes the words of all encrypted messages out of the search again.
    pub(crate) fn forget_sealed_words(&self) -> Result<()> {
        self.write(|db| {
            let mut statement = db.prepare("SELECT id FROM messages WHERE seal = 3")?;
            let sealed = statement.query_map([], |row| row.get(0))?.collect::<rusqlite::Result<Vec<MessageId>>>()?;
            sealed.into_iter().try_for_each(|message| index(db, message, ""))
        })
    }
}
