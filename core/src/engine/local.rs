//! Accounts whose mail is only on this computer: the mailboxes under On My Mac, and POP, where the server only hands
//! new mail out.

use std::time::Duration;

use super::worker::{Edit, Job, RECENT, Worker};
use super::{Event, Status, renamed};
use crate::error::{Error, Result};
use crate::imap::Secret;
use crate::model::{Flags, FolderId, Role};
use crate::oauth;
use crate::pop;
use crate::provider::Protocol;

const DAY: i64 = 24 * 3600;

impl Worker {
    /// A job where no server has to agree. False for a job that is the same as everywhere.
    pub(super) fn perform_here(&mut self, job: &Job) -> Result<bool> {
        let inner = self.inner.clone();
        let store = &inner.store;
        match job {
            Job::Folders => {
                if self.account.protocol == Protocol::Pop {
                    self.inbox = Some(inner.folder_for(&self.account, Role::Inbox)?);
                    self.fetch()?;
                }
                self.link.set_status(&inner, Status::Online);
            }
            Job::Sync(folder, _) if self.account.protocol == Protocol::Pop && self.inbox == Some(*folder) => self.fetch()?,
            Job::Push => {
                for (folder, _) in store.pending_folders(self.account.id)? {
                    store.folder_made(folder)?;
                    inner.emit(Event::Accounts);
                }
            }
            Job::Edit(edit) => {
                match edit {
                    Edit::Rename(id, to) => {
                        if let Some((folder, to)) = renamed(store, *id, to)? {
                            store.rename_folder(self.account.id, &folder.path, &to, folder.delimiter)?;
                        }
                    }
                    Edit::Remove(id) => self.remove_here(*id)?,
                    Edit::Empty(id) => store.delete_rows(&store.inside(*id, false)?)?,
                    // All its mail is here, and marked already.
                    Edit::ReadAll(_) | Edit::Unread(_) => {}
                }
                inner.emit(Event::Accounts);
                self.changed();
            }
            Job::Upload | Job::Sync(..) | Job::Prefetch(_) | Job::Fill(_) | Job::Older(_) | Job::Rebuild(_) | Job::Files => {}
            Job::Body(message) => inner.emit(Event::Body(*message)),
            Job::Usage => inner.emit(Event::Usage(self.account.id, None)),
            _ => return Ok(false),
        }
        Ok(true)
    }

    fn remove_here(&mut self, id: FolderId) -> Result<()> {
        let inside = self.inner.store.inside(id, false)?;
        self.inner.file(&inside, Role::Trash)?;
        self.inner.store.remove_folder(id)
    }

    /// Fetches what the POP server has and this computer does not, and deletes there what was fetched long enough ago.
    fn fetch(&mut self) -> Result<()> {
        let inner = self.inner.clone();
        let store = &inner.store;
        let Some(inbox) = self.inbox else { return Ok(()) };
        inner.online()?;
        self.link.set_status(&inner, Status::Busy);
        let mut client = self.sign_in_to_pop()?;
        let waiting = client.list()?;
        let before = store.fetched(self.account.id)?;
        let now = oauth::now();
        let mut came = 0;
        for message in waiting.iter().filter(|message| !before.contains_key(&message.uidl)) {
            if self.link.stopped() {
                return Err(Error::Offline("closed".into()));
            }
            inner.online()?;
            let raw = client.fetch(message.number)?;
            // Something that is no message at all is not asked for again.
            if let Ok(id) = store.add_local(self.account.id, inbox, raw, Flags::default(), i64::MAX, false) {
                came += 1;
                // The years that wait in a mailbox when it is added are not new.
                if !before.is_empty() {
                    let date = store.message(id)?.map_or(0, |message| message.date);
                    store.set_fresh(&[id], date > now - RECENT)?;
                }
            }
            store.set_fetched(self.account.id, &message.uidl, now)?;
            if came % 20 == 1 {
                self.changed();
            }
        }
        if let Some(days) = self.account.pop_days {
            let old = now - i64::from(days) * DAY;
            for message in waiting.iter().filter(|message| before.get(&message.uidl).copied().unwrap_or(now) <= old) {
                client.delete(message.number)?;
            }
        }
        client.quit()?;
        store.retain_fetched(self.account.id, &waiting.into_iter().map(|message| message.uidl).collect::<Vec<_>>())?;
        if came > 0 {
            self.changed();
        }
        self.link.set_status(&inner, Status::Online);
        self.add(Job::Receive);
        Ok(())
    }

    fn sign_in_to_pop(&mut self) -> Result<pop::Client> {
        let mut again = false;
        loop {
            let secret = self.inner.keys.secret(&self.account)?;
            let mut client = pop::Client::connect(&self.account.imap, &self.account.accepted)?;
            match client.sign_in(&self.account.imap.user, &secret) {
                Ok(()) => return Ok(client),
                Err(Error::SignIn(_)) if matches!(secret, Secret::Token(_)) && !again => {
                    again = true;
                    self.inner.keys.forget_token(&self.account);
                }
                Err(Error::SignIn(text)) if matches!(secret, Secret::Token(_)) => return Err(Error::SignInAgain(text)),
                Err(error) => return Err(error),
            }
        }
    }

    /// Changes of the user go to the server soon, or are final where there is none.
    pub(super) fn push_soon(&mut self) {
        self.add_in(Job::Push, Duration::ZERO);
    }
}
