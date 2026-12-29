//! Mail sealed with S/MIME: opened and checked when the user comes to it, and sealed on its way out. The keys stay in
//! the keychain, which may ask the user before one is used; so nothing here is done before somebody wants it done.

use std::path::PathBuf;
use std::sync::Arc;

use super::worker::{Command, Job, Worker};
use super::{Engine, Event, Inner, quarantine, write};
use crate::address::Address;
use crate::compose;
use crate::error::{Error, Reason, Result};
use crate::keyring;
use crate::mime::Whole;
use crate::model::{AttachmentId, Draft, File, Message, MessageId, Seal};
use crate::oauth;
use crate::smime::{self, Check, Signature};
use crate::store::{Inside, Opened, Signed, Standing};
use crate::x509::Cert;

/// Whether mail from an address can be signed, and whether it can be encrypted for some people.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Means {
    /// The user's certificate to sign with.
    pub signer: Option<Cert>,
    /// The one to encrypt for the user themselves, who want to read what they sent.
    pub reader: Option<Cert>,
    /// Those of the people nobody here has a certificate of.
    pub missing: Vec<Address>,
}

impl Means {
    pub fn can_sign(&self) -> bool {
        self.signer.is_some()
    }

    /// Nobody would be left out.
    pub fn can_encrypt(&self) -> bool {
        self.reader.is_some() && self.missing.is_empty()
    }
}

/// One message on its way, and whom it goes to.
pub(super) struct Copy {
    pub to: Vec<Address>,
    pub message: Vec<u8>,
    /// The same for a service that looks for the recipients in the message.
    pub named: Vec<u8>,
}

/// A message ready to leave: all its copies, and the one for the user's own folder.
pub(super) struct Mail {
    pub copies: Vec<Copy>,
    pub filed: Vec<u8>,
}

impl Engine {
    /// Looks under the seal of a message: opens what is encrypted and checks who signed it. `Event::Body` says when that
    /// is done, and `Store::opened` what came of it. Until then the system may be asking the user for their key.
    pub fn unseal(&self, message: MessageId) {
        self.inner.unseal(message, None);
    }

    /// The certificates whose private keys are here, those that are good for the longest time first. It takes a moment.
    pub fn certificates(&self) -> Result<Vec<Cert>> {
        let mut own = self.inner.keyring.own()?;
        own.retain(|cert| !cert.emails.is_empty() && (cert.signs() || cert.seals()));
        own.sort_by_key(|cert| std::cmp::Reverse(cert.ends));
        Ok(own)
    }

    /// With which certificates mail from `email` to these people can be signed and encrypted. It takes a moment.
    pub fn means(&self, email: &str, people: &[Address]) -> Result<Means> {
        let (own, now) = (self.inner.keyring.own()?, oauth::now());
        let mut means = Means { signer: keyring::signer(&own, email, now), reader: keyring::reader(&own, email, now), missing: Vec::new() };
        if means.reader.is_some() {
            for person in people {
                if self.inner.certificate_of(&person.email, &own)?.is_none() {
                    means.missing.push(person.clone());
                }
            }
        }
        Ok(means)
    }
}

impl Inner {
    /// Where the files of opened messages lie, for as long as the app runs.
    pub(super) fn clear_table(&self) {
        let _ = std::fs::remove_dir_all(self.home.join("opened"));
    }

    /// Keeps the bytes of a message that takes a key to read.
    pub(super) fn keep_sealed(&self, message: MessageId, raw: &[u8]) -> Result<()> {
        write(&self.travelled(message), raw)
    }

    /// All of a message as it travelled, when it is on this computer.
    pub(super) fn whole(&self, message: MessageId) -> Result<Option<Vec<u8>>> {
        Ok(match self.store.upload(message)? {
            Some(raw) => Some(raw),
            None => std::fs::read(self.travelled(message)).ok(),
        })
    }

    /// Looks under the seal of a message in a thread of its own. One after another, or the user would be asked for the
    /// key once for each. `raw` is the message when it has just come.
    pub(super) fn unseal(self: &Arc<Inner>, message: MessageId, raw: Option<Vec<u8>>) {
        let done = |opened: Opened| opened.is_open() || opened.signed.is_some_and(|signed| signed.standing == Standing::Good);
        if self.store.opened(message).is_some_and(done) || !self.at_seals.lock().unwrap().insert(message) {
            return;
        }
        let own = self.clone();
        self.spawn(format!("seal of {message}"), move || {
            let turn = own.at_seal.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            let looked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| own.look_under(message, raw)));
            drop(turn);
            own.at_seals.lock().unwrap().remove(&message);
            let opened = match looked.unwrap_or(Err(Error::Protocol(Reason::Bug.into()))) {
                Ok(Some(opened)) => opened,
                // It takes all of the message, which the server has.
                Ok(None) => match own.store.message(message) {
                    Ok(Some(message)) if own.links.lock().unwrap().contains_key(&message.account) => return own.tell(message.account, Command::Do(Job::Unseal(message.id))),
                    _ => Opened::failed(Error::Refused(Reason::NotHere.into())),
                },
                Err(error) => Opened::failed(error),
            };
            own.settle_seal(message, opened);
        });
    }

    pub(super) fn settle_seal(&self, message: MessageId, opened: Opened) {
        self.store.set_opened(message, opened);
        self.emit(Event::Body(message));
    }

    /// None when the whole message is needed and not here.
    fn look_under(&self, id: MessageId, raw: Option<Vec<u8>>) -> Result<Option<Opened>> {
        let Some(message) = self.store.message(id)? else { return Err(Error::Refused(Reason::MessageGone.into())) };
        // The signature of a message anyone can read is made out once.
        let known = if message.seal == Seal::Encrypted { None } else { self.store.signature(id)? };
        let (mut signature, mut inside) = (known, None);
        if signature.is_none() {
            let Some(raw) = raw.map_or_else(|| self.whole(id), |raw| Ok(Some(raw)))? else { return Ok(None) };
            let found = smime::unseal(&raw, &*self.keyring)?.unwrap_or_default();
            if found.encrypted {
                let broken = || Error::Refused(Reason::MessageBroken.into());
                let opened = found.message.and_then(|whole| Inside::of(id, whole, found.subject)).ok_or_else(broken)?;
                if self.options().search_sealed {
                    self.store.index_sealed(id, &opened.body().text)?;
                }
                inside = Some(opened);
            } else if let Some(signature) = &found.signature {
                self.store.set_signature(id, signature)?;
            }
            signature = found.signature;
        }
        Ok(Some(Opened { signed: signature.map(|signature| self.weigh(&message, signature)), failure: None, inside }))
    }

    /// How far a signature can be believed.
    fn weigh(&self, message: &Message, signature: Signature) -> Signed {
        let Signature { certs, at, check } = signature;
        let standing = match check {
            Check::Changed => Standing::Changed,
            Check::Unknown => Standing::Unknown,
            // A certificate that ran out since then was good when the message was signed.
            Check::Holds => match self.keyring.judge(&certs, at.unwrap_or(message.date), self.online().is_ok()) {
                Some(distrust) => Standing::Distrusted(distrust),
                None if !certs.first().is_some_and(|cert| cert.is_for(&message.from.email)) => Standing::Another,
                None => {
                    if let Err(error) = self.store.keep_certificates(&message.from.email, &certs) {
                        eprintln!("betterletter: the certificate of a sender was not kept: {error}");
                    }
                    Standing::Good
                }
            },
        };
        Signed { certs, at, standing }
    }

    /// Puts a file of an opened message where the user can open it, until the app quits.
    pub(super) fn lay_out(self: &Arc<Inner>, file: File) {
        let own = self.clone();
        self.spawn(format!("file {}", file.id), move || {
            let id = file.id;
            let path = own.write_open(file);
            own.emit(Event::File(id, path));
        });
    }

    fn write_open(&self, file: File) -> Result<PathBuf> {
        if let Some(path) = file.path {
            return Ok(path);
        }
        let gone = || Error::Refused(Reason::MessageGone.into());
        let whole = self.store.whole_inside(file.message).and_then(|whole| Whole::parse(whole.to_vec())).ok_or_else(gone)?;
        let bytes = whole.attachments().into_iter().find(|(own, _)| own.section == file.section).map(|(_, bytes)| bytes).ok_or_else(gone)?;
        let name = |id: AttachmentId| id.unsigned_abs().to_string();
        let path = self.home.join("opened").join(name(file.message)).join(name(file.id)).join(&file.name);
        write(&path, &bytes)?;
        quarantine(&path);
        self.store.set_file_path(file.id, &path, bytes.len() as u64)?;
        Ok(path)
    }

    /// The certificate to encrypt mail for `email` with: the newest one somebody this computer trusts vouches for.
    fn certificate_of(&self, email: &str, own: &[Cert]) -> Result<Option<Cert>> {
        let now = oauth::now();
        // The user trusts themselves.
        if let Some(cert) = keyring::reader(own, email, now) {
            return Ok(Some(cert));
        }
        let mut kept = self.store.certificates(email)?;
        kept.extend(self.keyring.others(email).into_iter().map(|cert| vec![cert]));
        kept.retain(|certs| keyring::reader(&certs[..1], email, now).is_some());
        kept.sort_by_key(|certs| std::cmp::Reverse(certs[0].starts));
        // What vouches for it may have to be fetched first.
        let trusted = |certs: &Vec<Cert>| self.keyring.judge(certs, now, false).is_none() || self.online().is_ok() && self.keyring.judge(certs, now, true).is_none();
        Ok(kept.into_iter().find(trusted).map(|mut certs| certs.swap_remove(0)))
    }

    /// A message only the user can read, for their own folders on the server. One of these addresses is theirs.
    pub(super) fn sealed_for_me(&self, addresses: &[Address], built: &[u8]) -> Result<Vec<u8>> {
        let (own, now) = (self.keyring.own()?, oauth::now());
        let own = addresses.iter().find_map(|address| keyring::reader(&own, &address.email, now)).ok_or_else(|| nobody(&addresses[0].email))?;
        Ok(smime::dressed(built, &smime::encrypt(&smime::entity(built), &[own])?))
    }

    /// Builds a message, signed and encrypted as its draft wants it.
    pub(super) fn seal(&self, draft: &Draft, id: &str, date: i64) -> Result<Mail> {
        let build = |draft: &Draft, secret: bool| compose::build(draft, id, date, secret);
        let (sent, filed) = (build(draft, false)?, build(draft, true)?);
        let everyone = || draft.recipients().into_iter().cloned().collect();
        let (sign, encrypt) = (draft.sign == Some(true), draft.encrypt == Some(true));
        if !sign && !encrypt {
            return Ok(Mail { copies: vec![Copy { to: everyone(), message: sent, named: filed.clone() }], filed });
        }
        let (own, email) = (self.keyring.own()?, draft.from.email.as_str());
        let reader = keyring::reader(&own, email, oauth::now());
        let mut words = smime::entity(&sent);
        if sign {
            let signer = keyring::signer(&own, email, oauth::now()).ok_or_else(|| nobody(email))?;
            words = smime::sign(&words, &signer, &self.keyring.along(&signer), reader.as_ref(), date, &*self.keyring)?;
        }
        if !encrypt {
            let filed = smime::dressed(&filed, &words);
            return Ok(Mail { copies: vec![Copy { to: everyone(), message: smime::dressed(&sent, &words), named: filed.clone() }], filed });
        }
        let certificate = |person: &Address| self.certificate_of(&person.email, &own)?.ok_or_else(|| nobody(&person.email));
        let open: Vec<Address> = draft.to.iter().chain(&draft.cc).cloned().collect();
        let mut readers = vec![reader.ok_or_else(|| nobody(email))?];
        for person in &open {
            let own = certificate(person)?;
            if !readers.contains(&own) {
                readers.push(own);
            }
        }
        let sealed = smime::encrypt(&words, &readers)?;
        let mut copies = Vec::new();
        if !open.is_empty() {
            let message = smime::dressed(&sent, &sealed);
            copies.push(Copy { to: open, named: message.clone(), message });
        }
        // An encrypted message names everyone who can read it. So whoever gets it in secret gets one of their own.
        for person in &draft.bcc {
            let own = smime::encrypt(&words, &[certificate(person)?])?;
            let alone = Draft { to: Vec::new(), cc: Vec::new(), bcc: vec![person.clone()], ..draft.clone() };
            copies.push(Copy { to: vec![person.clone()], message: smime::dressed(&sent, &own), named: smime::dressed(&build(&alone, true)?, &own) });
        }
        Ok(Mail { copies, filed: smime::dressed(&filed, &sealed) })
    }
}

fn nobody(email: &str) -> Error {
    Error::Refused(Reason::NoCertificate(email.to_string()).into())
}

impl Worker {
    /// Fetches all of a message somebody wants opened or checked.
    pub(super) fn unseal(&mut self, message: MessageId) -> Result<()> {
        let raw = self.raw(message)?;
        if self.inner.store.message(message)?.is_some_and(|message| message.seal == Seal::Encrypted) {
            self.inner.keep_sealed(message, &raw)?;
        }
        self.inner.unseal(message, Some(raw));
        Ok(())
    }
}
