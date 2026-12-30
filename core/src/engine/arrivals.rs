//! What happens to new mail before the user hears of it: senders they blocked, the junk filter, then their rules.

use std::path::{Path, PathBuf};

use super::options::{JunkFilter, Muted, Options, Unwanted};
use super::worker::Worker;
use super::{Event, Inner};
use crate::address::Address;
use crate::compose;
use crate::condition::{Action, Conditions, Rule, What};
use crate::error::{Error, Reason, Result};
use crate::junk;
use crate::mime::Whole;
use crate::model::{BodyState, Draft, Flags, Message, MessageId, Role, Seal};
use crate::oauth;
use crate::smime;
use crate::store::Change;

/// What rules ask of the app itself.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Asked {
    /// Names of sounds to play.
    pub sounds: Vec<String>,
    /// The icon in the Dock is to jump.
    pub bounce: bool,
    /// Announce these whatever the settings say.
    pub notify: Vec<MessageId>,
}

impl Worker {
    /// Looks through the new mail nobody looked through yet, and announces what is left of it.
    pub(super) fn receive(&mut self) -> Result<()> {
        let inner = self.inner.clone();
        let store = &inner.store;
        let fresh = store.fresh(self.account.id)?;
        if fresh.is_empty() {
            return Ok(());
        }
        let options = inner.options();
        let rules: Vec<Rule> = store.rules()?.into_iter().filter(|rule| !rule.off).collect();
        self.read_ahead(&fresh.iter().map(|(id, _)| *id).collect::<Vec<_>>(), rules.iter().any(|rule| asks_headers(&rule.conditions)))?;
        let (mut asked, mut left) = (Asked::default(), Vec::new());
        // One after another, so that a connection that breaks in the middle repeats nothing that was done.
        let done = fresh.iter().try_for_each(|(id, news)| {
            if self.judge(*id, &options, &rules, &mut asked)? && *news {
                left.push(*id);
            }
            store.settle_fresh(&[*id])
        });
        self.announce(&left, asked)?;
        done
    }

    /// Tells the app about new mail. What a rule read, deleted or filed away is no news any more.
    pub(super) fn announce(&mut self, messages: &[MessageId], asked: Asked) -> Result<()> {
        let inner = self.inner.clone();
        let store = &inner.store;
        let (mut news, mut elsewhere) = (Vec::new(), Vec::new());
        for id in messages {
            let Some(message) = store.message(*id)?.filter(|message| !message.flags.has(Flags::SEEN)) else { continue };
            match store.spot(message.folder)? {
                Some((_, Some(Role::Inbox))) => news.push(*id),
                Some((_, None | Some(Role::Archive))) => elsewhere.push(*id),
                _ => {}
            }
        }
        if !news.is_empty() {
            inner.emit(Event::Arrived(self.account.id, news));
        }
        if !elsewhere.is_empty() {
            inner.emit(Event::Elsewhere(self.account.id, elsewhere));
        }
        if asked != Asked::default() {
            inner.emit(Event::Asked(self.account.id, asked));
        }
        self.changed();
        self.push_soon();
        Ok(())
    }

    /// Decides about one new message; true when the user should hear of it.
    fn judge(&mut self, id: MessageId, options: &Options, rules: &[Rule], asked: &mut Asked) -> Result<bool> {
        let inner = self.inner.clone();
        let store = &inner.store;
        let Some(message) = store.message(id)? else { return Ok(false) };
        let mut quiet = false;
        if let Some(blocked) = options.blocked
            && store.sender(&message.from.email)?.blocked
        {
            if blocked == Unwanted::Remove {
                inner.file(&[id], Role::Trash)?;
                return Ok(false);
            }
            quiet = true;
        }
        if message.flags.has(Flags::MUTED) {
            quiet = true;
            match options.muted {
                Muted::Keep => {}
                Muted::Read => drop(store.change(&[id], Change::Add(Flags::SEEN))?),
                Muted::Archive | Muted::Delete => {
                    inner.file(&[id], if options.muted == Muted::Archive { Role::Archive } else { Role::Trash })?;
                    return Ok(false);
                }
            }
        }
        if options.junk.first && self.sort_out(id, &options.junk, asked)? {
            return Ok(false);
        }
        self.apply(&[id], rules, asked)?;
        if !options.junk.first && self.sort_out(id, &options.junk, asked)? {
            return Ok(false);
        }
        Ok(!quiet)
    }

    /// Fetches the text of messages now rather than later, and their headers when someone asks for those.
    fn read_ahead(&mut self, messages: &[MessageId], headers: bool) -> Result<()> {
        let inner = self.inner.clone();
        let store = &inner.store;
        let mut folders: std::collections::BTreeMap<i64, Vec<(MessageId, u32, Option<crate::imap::structure::Part>)>> = std::collections::BTreeMap::new();
        for id in messages {
            let Some(message) = store.message(*id)?.filter(|message| message.body == BodyState::Missing) else { continue };
            let part = store.structure(*id)?;
            // A very long text waits until someone opens it.
            if self.weight(message.id, part.as_ref())? <= super::worker::LONG
                && let Some((folder, uid)) = store.place(*id)?
            {
                folders.entry(folder).or_default().push((*id, uid, part));
            }
        }
        for (folder, rows) in folders {
            let Some((path, _)) = store.spot(folder)? else { continue };
            self.client()?.enter(&path)?;
            for rows in rows.chunks(20) {
                self.bodies(rows.to_vec())?;
            }
        }
        if headers {
            for id in messages {
                self.whole_header(*id)?;
            }
        }
        Ok(())
    }

    /// Asks the junk filter; true for junk, which is then where the settings want it.
    fn sort_out(&mut self, id: MessageId, filter: &JunkFilter, asked: &mut Asked) -> Result<bool> {
        let inner = self.inner.clone();
        if !filter.on || !inner.is_junk(id)? {
            return Ok(false);
        }
        // Wherever it goes, the user is told what it was taken for and can say no.
        inner.store.change(&[id], Change::Add(Flags::JUNK))?;
        if !filter.custom.is_empty() {
            self.carry_out(&[id], &filter.custom, asked)?;
        } else if filter.action == Unwanted::Remove {
            // Not `shelve` with its lesson: the filter must not teach itself.
            inner.file(&[id], Role::Junk)?;
        }
        Ok(true)
    }

    /// Applies the rules to messages the user chose.
    pub(super) fn apply_rules(&mut self, messages: &[MessageId]) -> Result<()> {
        let inner = self.inner.clone();
        let rules: Vec<Rule> = inner.store.rules()?.into_iter().filter(|rule| !rule.off).collect();
        self.read_ahead(messages, rules.iter().any(|rule| asks_headers(&rule.conditions)))?;
        let mut asked = Asked::default();
        self.apply(messages, &rules, &mut asked)?;
        if asked != Asked::default() {
            inner.emit(Event::Asked(self.account.id, asked));
        }
        self.changed();
        self.push_soon();
        Ok(())
    }

    /// Asks the rules about messages, each rule in turn.
    fn apply(&mut self, messages: &[MessageId], rules: &[Rule], asked: &mut Asked) -> Result<()> {
        let mut open = messages.to_vec();
        for rule in rules {
            let fitting = self.inner.store.fitting(&open, &rule.conditions)?;
            if fitting.is_empty() {
                continue;
            }
            if self.carry_out(&fitting, &rule.actions, asked)? {
                open.retain(|id| !fitting.contains(id));
            }
        }
        Ok(())
    }

    /// Does what a rule wants; true when it wants to be the last one.
    fn carry_out(&mut self, messages: &[MessageId], actions: &[Action], asked: &mut Asked) -> Result<bool> {
        let inner = self.inner.clone();
        let store = &inner.store;
        let mut last = false;
        for action in actions.iter().filter(|action| action.is_complete()) {
            let done = match action {
                Action::Move(folder) => self.carry(messages, *folder, false),
                Action::Copy(folder) => self.carry(messages, *folder, true),
                Action::Archive => inner.file(messages, Role::Archive).map(|_| ()),
                Action::Junk => inner.file(messages, Role::Junk).map(|_| ()),
                Action::Delete => inner.file(messages, Role::Trash).map(|_| ()),
                Action::Read => store.change(messages, Change::Add(Flags::SEEN)).map(|_| ()),
                Action::Flag(color) => store.change(messages, Change::Flag(Some(*color))).map(|_| ()),
                Action::Paint(color) => store.paint(messages, Some(*color)),
                Action::Sound(name) => {
                    asked.sounds.push(name.clone());
                    Ok(())
                }
                Action::Bounce => {
                    asked.bounce = true;
                    Ok(())
                }
                Action::Notify => {
                    asked.notify.extend(messages);
                    Ok(())
                }
                Action::Reply(_) | Action::Forward { .. } | Action::Redirect(_) => messages.iter().try_for_each(|id| self.write_back(*id, action)),
                Action::Script(path) => messages.iter().try_for_each(|id| self.run_script(*id, path)),
                Action::Stop => {
                    last = true;
                    Ok(())
                }
            };
            match done {
                // One step that cannot be done, as with a folder that is gone, leaves the others to do.
                Err(Error::Refused(text)) => inner.emit(Event::Refused(self.account.id, Error::Refused(text))),
                other => other?,
            }
        }
        Ok(last)
    }

    /// Answers, forwards or redirects a message by itself.
    fn write_back(&mut self, id: MessageId, action: &Action) -> Result<()> {
        let inner = self.inner.clone();
        let store = &inner.store;
        // What the user opened with their key is not sent on without them.
        let Some((message, body)) = store.kept(id)? else { return Ok(()) };
        // Two machines that answer each other never stop.
        let own = self.account.is_me(&message.from.email);
        if own || matches!(action, Action::Reply(_)) && store.is_bulk(id)? {
            return Ok(());
        }
        let body = body.unwrap_or_default();
        let safe = |to: &[Address]| to.iter().filter(|to| !self.account.is_me(&to.email) && !to.same(&message.from.email)).cloned().collect::<Vec<_>>();
        let mut draft = match action {
            Action::Reply(text) => Draft { text: text.clone(), quote: None, ..compose::reply(&message, &body, &self.account, false, String::new()) },
            Action::Forward { to, text } => {
                let to = safe(to);
                if to.is_empty() {
                    return Ok(());
                }
                let raw = self.raw(id)?;
                let whole = Whole::parse(if message.seal == Seal::Closed { smime::bare(&raw).unwrap_or(raw) } else { raw }).ok_or_else(|| Error::Refused(Reason::MessageBroken.into()))?;
                let mut files = Vec::new();
                for (file, bytes) in whole.attachments() {
                    files.push(crate::model::Attached { cid: file.cid.filter(|_| file.inline), ..inner.attach_bytes(&file.name, &bytes)? });
                }
                Draft { to, text: text.clone(), files, ..compose::forward(&message, &body, &self.account, intro(&inner.options().forward_intro, &message)) }
            }
            Action::Redirect(to) => {
                let to = safe(to);
                if to.is_empty() {
                    return Ok(());
                }
                let raw = self.raw(id)?;
                compose::redirect(&message, &self.account, to, inner.attach_bytes("message.eml", &raw)?.path)
            }
            _ => return Ok(()),
        };
        draft.automatic = true;
        // Nobody is there to be asked for a key, and nothing that took one is in it.
        draft.encrypt = None;
        inner.queue(&mut draft, oauth::now())
    }

    /// Runs a script the user chose, on a Mac an AppleScript and elsewhere any program, with the sender, the subject and the message as a file.
    fn run_script(&mut self, id: MessageId, script: &Path) -> Result<()> {
        let Some(message) = self.inner.store.message(id)? else { return Ok(()) };
        let raw = self.raw(id)?;
        // A copy of its own, which the script may change.
        let file = self.inner.write_file(&PathBuf::from(id.to_string()).join("rule.eml"), &raw)?;
        let (inner, account, script) = (self.inner.clone(), self.account.id, script.to_path_buf());
        self.inner.spawn("script".into(), move || {
            #[cfg(target_os = "macos")]
            let mut run = std::process::Command::new("/usr/bin/osascript");
            #[cfg(target_os = "macos")]
            run.arg(&script);
            #[cfg(not(target_os = "macos"))]
            let mut run = std::process::Command::new(&script);
            let run = run.arg(&message.from.email).arg(&message.subject).arg(&file).stdin(std::process::Stdio::null()).output();
            let failure = match run {
                Ok(done) if done.status.success() => return,
                Ok(done) => String::from_utf8_lossy(&done.stderr).trim().to_string(),
                Err(error) => error.to_string(),
            };
            inner.emit(Event::Refused(account, Error::Refused(Reason::Script(script.file_name().unwrap_or_default().to_string_lossy().into_owned(), failure).into())));
        });
        Ok(())
    }
}

fn asks_headers(conditions: &Conditions) -> bool {
    conditions.list.iter().any(|condition| condition.what == What::Header)
}

/// The words over a forwarded message.
fn intro(pattern: &str, message: &Message) -> String {
    let date = jiff::Timestamp::from_second(message.date).unwrap_or_default().to_zoned_datetime(jiff::tz::TimeZone::system());
    let to = message.to.iter().map(Address::to_string).collect::<Vec<_>>().join(", ");
    pattern.replace("{from}", &message.from.to_string()).replace("{date}", &date.strftime("%Y-%m-%d %H:%M").to_string()).replace("{subject}", &message.subject).replace("{to}", &to)
}

impl Inner {
    /// What the junk filter thinks of a message.
    pub(super) fn is_junk(&self, id: MessageId) -> Result<bool> {
        let options = self.options();
        let filter = &options.junk;
        let store = &self.store;
        let Some((message, body)) = store.kept(id)? else { return Ok(false) };
        if message.flags.has(Flags::NOT_JUNK) {
            return Ok(false);
        }
        if message.flags.has(Flags::JUNK) {
            return Ok(true);
        }
        let sender = store.sender(&message.from.email)?;
        let named = |account: &crate::model::Account| {
            let name = crate::store::fold(account.name.trim());
            name.contains(' ') && message.to.iter().chain(&message.cc).any(|to| crate::store::fold(&to.name) == name)
        };
        let spared = sender.vip
            || filter.spare_known && sender.known
            || filter.spare_met && store.knows(&message.from.email)?
            || filter.spare_named && store.account(message.account)?.as_ref().is_some_and(named);
        if spared {
            return Ok(false);
        }
        if filter.trust && store.is_spam(id)? {
            return Ok(true);
        }
        let words = junk::words(&message, &body.unwrap_or_default());
        let (learnt, known) = store.words(&words)?;
        Ok(junk::score(learnt, &known) > junk::JUNK)
    }

    /// Learns from messages the user called junk or good.
    pub(super) fn learn(&self, messages: &[MessageId], as_junk: bool) -> Result<()> {
        for id in messages {
            let Some((message, Some(body))) = self.store.kept(*id)? else { continue };
            let words = junk::words(&message, &body);
            match self.store.learnt(*id)? {
                Some(before) if before == as_junk => continue,
                Some(before) => self.store.learn(*id, &words, before, false)?,
                None => {}
            }
            self.store.learn(*id, &words, as_junk, true)?;
        }
        Ok(())
    }
}
