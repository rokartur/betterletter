//! What needs the whole of a message: taking it to another account, taking its files out, reading all its headers.

use std::collections::{BTreeMap, HashMap, HashSet};

use super::worker::{Command, Job, Worker};
use super::{Event, Inner};
use crate::error::{Error, Reason, Result};
use crate::mime::Whole;
use crate::model::{AccountId, Flags, Folder, FolderId, MessageId, Role, Seal};
use crate::provider::Provider;
use crate::smime;
use crate::store::{Change, Undo};

/// Messages that went to another account, where each has another number: undoing has to find it there, and doing it once
/// more has to find it back here.
#[derive(Default)]
pub(super) struct Carried {
    now: HashMap<MessageId, MessageId>,
    /// Called back while on their way.
    back: HashSet<MessageId>,
}

impl Carried {
    fn present(&self, mut id: MessageId) -> MessageId {
        // The numbers only grow, so this ends.
        while let Some(next) = self.now.get(&id) {
            id = *next;
        }
        id
    }
}

impl Worker {
    /// Takes messages to a folder, of another account too, or with `keep` a copy of them.
    pub(super) fn carry(&mut self, messages: &[MessageId], to: FolderId, keep: bool) -> Result<()> {
        let inner = self.inner.clone();
        let store = &inner.store;
        let Some(target) = store.folder(to)? else { return Err(Error::Refused(Reason::FolderGone.into())) };
        if target.account == self.account.id {
            if !keep {
                store.change(messages, Change::Move(to))?;
                self.changed();
                self.push_soon();
                return Ok(());
            }
            if !self.account.keeps_mail_here() {
                return self.copy(messages, &target);
            }
        }
        for id in messages {
            if !keep && inner.carried.lock().unwrap().back.remove(id) {
                continue;
            }
            let Some(message) = store.message(*id)? else { continue };
            let raw = self.raw(*id)?;
            // From here on the target has it, on this computer at first: the original can go.
            let new = store.add_local(target.account, to, raw, message.flags.without(Flags::DELETED), 0, false)?;
            if keep {
                continue;
            }
            if message.remind.is_some() {
                store.change(&[new], Change::Remind(message.remind))?;
            }
            self.let_go(*id)?;
            let back = {
                let mut carried = inner.carried.lock().unwrap();
                carried.now.insert(*id, new);
                carried.back.remove(id)
            };
            if back {
                inner.tell(target.account, Command::Do(Job::Carry(vec![new], message.folder, false)));
            }
        }
        inner.tell(target.account, Command::Do(Job::Upload));
        inner.emit(Event::Mail(target.account));
        self.changed();
        self.push_soon();
        Ok(())
    }

    /// The next one of messages on their way to another account. One at a time, so that opening a message does not wait
    /// for hundreds of others and none goes twice after the connection broke.
    pub(super) fn carry_on(&mut self, messages: &[MessageId], to: FolderId, keep: bool) -> Result<()> {
        let inside = self.inner.store.folder(to)?.is_some_and(|folder| folder.account == self.account.id);
        if inside && !(keep && self.account.keeps_mail_here()) {
            return self.carry(messages, to, keep);
        }
        let Some((first, rest)) = messages.split_first() else { return Ok(()) };
        match self.carry(&[*first], to, keep) {
            Err(Error::Refused(text)) => self.inner.emit(Event::Refused(self.account.id, Error::Refused(text))),
            other => other?,
        }
        if !rest.is_empty() {
            self.add(Job::Carry(rest.to_vec(), to, keep));
        }
        Ok(())
    }

    /// Takes the original of something that is elsewhere now out of the way.
    fn let_go(&mut self, id: MessageId) -> Result<()> {
        // Gmail keeps what is only deleted from a label in All Mail.
        if self.account.provider == Provider::Google {
            self.inner.file(&[id], Role::Trash)?;
        } else {
            self.inner.store.change(&[id], Change::Delete)?;
        }
        Ok(())
    }

    /// Copies inside the account, which the server does by itself.
    fn copy(&mut self, messages: &[MessageId], target: &Folder) -> Result<()> {
        let inner = self.inner.clone();
        let store = &inner.store;
        let mut folders: BTreeMap<FolderId, Vec<u32>> = BTreeMap::new();
        for id in messages {
            if let Some((folder, uid)) = store.place(*id)? {
                folders.entry(folder).or_default().push(uid);
            }
        }
        for (folder, uids) in folders {
            let Some((path, _)) = store.spot(folder)? else { continue };
            self.client()?.enter(&path)?;
            self.client()?.copy_to(&uids, &target.path)?;
        }
        self.add(Job::Sync(target.id, false));
        Ok(())
    }

    /// Puts a version of the message without its files in its place.
    pub(super) fn strip(&mut self, id: MessageId, note: &str) -> Result<()> {
        let inner = self.inner.clone();
        let store = &inner.store;
        let Some(message) = store.message(id)? else { return Ok(()) };
        // What is changed is no longer what was signed, so that seal goes. What was encrypted stays so, for the user alone.
        let sealed = message.seal == Seal::Encrypted;
        let raw = match message.seal {
            Seal::None => self.raw(id)?,
            Seal::Signed | Seal::Closed => {
                let raw = self.raw(id)?;
                smime::bare(&raw).unwrap_or(raw)
            }
            Seal::Encrypted => store.whole_inside(id).ok_or_else(|| Error::Refused(Reason::NoKey.into()))?.to_vec(),
        };
        let whole = Whole::parse(raw).ok_or_else(|| Error::Refused(Reason::MessageBroken.into()))?;
        let mut bare = whole.without_files(note).ok_or_else(|| Error::Refused(Reason::NoAttachments.into()))?;
        if sealed {
            bare = inner.sealed_for_me(&self.account.identities(), &bare)?;
        }
        store.add_local(self.account.id, message.folder, bare, message.flags, 0, false)?;
        self.let_go(id)?;
        self.changed();
        if !self.account.keeps_mail_here() {
            self.add(Job::Upload);
        }
        self.push_soon();
        Ok(())
    }

    /// Reads the whole header of a message, which is more than the engine keeps of every one.
    pub(super) fn whole_header(&mut self, id: MessageId) -> Result<()> {
        let inner = self.inner.clone();
        let store = &inner.store;
        if store.headers(id)?.is_some() {
            return Ok(());
        }
        let bytes = match store.upload(id)? {
            Some(raw) => raw,
            None => {
                let gone = || Error::Refused(Reason::MessageGone.into());
                let (folder, uid) = store.place(id)?.ok_or_else(gone)?;
                let (path, _) = store.spot(folder)?.ok_or_else(gone)?;
                self.client()?.enter(&path)?;
                self.client()?.section(uid, "HEADER")?.ok_or_else(gone)?
            }
        };
        store.set_headers(id, &block(&bytes))
    }
}

/// The header block at the start of a message.
fn block(raw: &[u8]) -> String {
    let end = [&b"\r\n\r\n"[..], b"\n\n"].iter().filter_map(|mark| raw.windows(mark.len()).position(|window| window == *mark)).min().unwrap_or(raw.len());
    String::from_utf8_lossy(&raw[..end]).replace("\r\n", "\n")
}

impl Inner {
    /// The numbers these messages have now.
    pub(super) fn present(&self, messages: &[MessageId]) -> Vec<MessageId> {
        let carried = self.carried.lock().unwrap();
        messages.iter().map(|id| carried.present(*id)).collect()
    }

    /// These are about to go to another account; what comes back can call them back.
    pub(super) fn send_off(&self, messages: &[MessageId]) -> Result<Undo> {
        let mut from = Vec::new();
        for id in messages {
            self.carried.lock().unwrap().back.remove(id);
            if let Some(message) = self.store.message(*id)? {
                from.push((*id, message.folder));
            }
        }
        Ok(Undo::carried(from))
    }

    /// Brings messages back to the folders they were in before they went to another account.
    pub(super) fn call_back(&self, messages: &[(MessageId, FolderId)]) -> Result<()> {
        for (id, folder) in messages {
            let now = {
                let mut carried = self.carried.lock().unwrap();
                let now = carried.present(*id);
                if now == *id {
                    // It is here still, or just leaving.
                    carried.back.insert(*id);
                }
                now
            };
            if now != *id
                && let Some(message) = self.store.message(now)?
            {
                self.tell(message.account, Command::Do(Job::Carry(vec![now], *folder, false)));
            }
        }
        Ok(())
    }

    /// Takes messages to the folder of `role` in the account each belongs to, without learning anything from it.
    pub(super) fn file(&self, messages: &[MessageId], role: Role) -> Result<Undo> {
        let mut undo = Undo::default();
        let mut accounts: BTreeMap<AccountId, Vec<MessageId>> = BTreeMap::new();
        for id in messages {
            if let Some(message) = self.store.message(*id)? {
                accounts.entry(message.account).or_default().push(message.id);
            }
        }
        for (id, messages) in accounts {
            let Some(account) = self.store.account(id)? else { continue };
            let folder = self.folder_for(&account, role)?;
            undo = undo.and(self.store.change(&messages, Change::Move(folder))?);
        }
        Ok(undo)
    }
}
