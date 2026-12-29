//! What is written because of a message: answers, forwards, the same message once more; and the message as a file.

use std::path::{Path, PathBuf};

use betterletter_core::{Account, Address, BodyState, Draft, Error, File, Kind, Message, MessageId, Reason, compose, html};
use gpui_kit::base::TextSelection;
use gpui_kit::*;
use rust_i18n::t;

use super::{Reader, ReaderEvent, Text};
use crate::settings::Settings;
use crate::ui::composer::{self, Coming, Composer, ComposerEvent};
use crate::{dates, files, paper, share, tr, ui};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Answer {
    Reply,
    All,
    Forward,
    /// Forwarded as a file.
    File,
    /// Sent on as it is, in the name of who wrote it.
    Redirect,
    /// The user's own message once more, to be changed first.
    Again,
}

/// What to do with a message as it came, once it is on this computer.
#[derive(Clone)]
pub(super) enum Whole {
    /// Its source in a window.
    Source,
    Save(PathBuf),
    Redirect,
}

/// How a message is kept as a file.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SaveAs {
    Mail,
    Rich,
    Plain,
    Pdf,
}

impl SaveAs {
    const ALL: [SaveAs; 4] = [SaveAs::Mail, SaveAs::Rich, SaveAs::Plain, SaveAs::Pdf];

    /// Those that can be made here: only macOS writes rich text.
    pub fn here() -> impl Iterator<Item = SaveAs> {
        SaveAs::ALL.into_iter().filter(|kind| cfg!(target_os = "macos") || *kind != SaveAs::Rich)
    }

    pub fn name(self) -> SharedString {
        match self {
            SaveAs::Mail => tr!("save.mail"),
            SaveAs::Rich => tr!("save.rich"),
            SaveAs::Plain => tr!("save.plain"),
            SaveAs::Pdf => tr!("save.pdf"),
        }
    }

    fn extension(self) -> &'static str {
        match self {
            SaveAs::Mail => "eml",
            SaveAs::Rich => "rtf",
            SaveAs::Plain => "txt",
            SaveAs::Pdf => "pdf",
        }
    }

    /// What the name the user typed asks for.
    fn of(path: &Path) -> SaveAs {
        let extension = path.extension().map(|extension| extension.to_string_lossy().to_lowercase()).unwrap_or_default();
        SaveAs::ALL.into_iter().find(|kind| kind.extension() == extension).unwrap_or(SaveAs::Mail)
    }
}

impl Reader {
    /// Starts an answer to the message at hand.
    pub fn answer(&mut self, how: Answer, window: &mut Window, cx: &mut Context<Reader>) {
        if how == Answer::File && self.chosen.len() > 1 {
            let messages: Vec<MessageId> = self.chosen.iter().flat_map(|conversation| conversation.messages.last().copied()).collect();
            return self.enclose(messages, window, cx);
        }
        // What goes out once more is a message of the user's own, not the last one someone answered with.
        let own = || {
            let post = self.post.read(cx);
            self.entries.iter().rev().find(|entry| !entry.is_draft() && post.is_me(&entry.message.from))
        };
        let chosen = (how == Answer::Again && self.current.is_none()).then(own).flatten().or_else(|| self.aim());
        if let Some(id) = chosen.map(|entry| entry.message.id) {
            self.answer_to(id, how, window, cx);
        }
    }

    /// Answers a message that is on its way here, or here already.
    pub fn answer_when_here(&mut self, id: MessageId, window: &mut Window, cx: &mut Context<Reader>) {
        if self.entry(id).is_some() { self.answer_to(id, Answer::Reply, window, cx) } else { self.awaited = Some(id) }
    }

    pub(super) fn answer_to(&mut self, id: MessageId, how: Answer, window: &mut Window, cx: &mut Context<Reader>) {
        match how {
            Answer::File => return self.enclose(vec![id], window, cx),
            Answer::Redirect => return self.want_whole(id, Whole::Redirect, cx),
            _ => {}
        }
        // Read before anything else can take the selection away.
        let selected = match std::mem::take(&mut self.words) {
            words if words.is_empty() => TextSelection::selected_text(window, cx),
            words => words.to_string(),
        };
        let post = self.post.read(cx);
        let store = post.engine.store();
        let read = || -> Result<_, Error> { Ok((store.message(id)?, store.body(id)?, store.files(id)?, store.subject_outside(id)?)) };
        let (message, body, listed) = match read() {
            // A subject that was said in secret does not go out in the open either.
            Ok((Some(message), body, listed, outside)) => (Message { subject: outside.unwrap_or_else(|| message.subject.clone()), ..message }, body, listed),
            Ok(_) => return,
            Err(error) => return cx.emit(ReaderEvent::Failed(error)),
        };
        let Some(account) = post.account(message.account).and_then(|own| if own.is_local() { self.writer(Some(&message), cx) } else { Some(own) }).cloned() else {
            // Nothing can be written from nowhere.
            return ui::accounts::add(cx);
        };
        // An answer can do without the words it is to, a message sent on cannot.
        let offline = post.is_offline() && message.body != BodyState::Sealed;
        let closed = super::seals::stays_closed(store.opened(id).as_ref()).filter(|_| body.is_none());
        if body.is_none()
            && !matches!(how, Answer::Reply | Answer::All)
            && let Some(error) = closed.clone().or(offline.then_some(Error::Paused))
        {
            return cx.emit(ReaderEvent::Failed(error));
        }
        let Some(body) = body.or_else(|| (message.body == BodyState::Failed || offline || closed.is_some()).then(Default::default)) else {
            self.answering = Some((id, how));
            if let Err(error) = post.engine.fetch_body(id) {
                cx.emit(ReaderEvent::Failed(error));
            }
            return cx.notify();
        };
        let settings = cx.global::<Settings>();
        let mut draft = match how {
            Answer::Forward => compose::forward(&message, &body, &account, forwarded(&message)),
            Answer::Again => {
                let again = compose::reopen(&message, &body, &account);
                // A message of its own, not a part of the old conversation.
                Draft { in_reply_to: None, references: Vec::new(), ..again }
            }
            _ => compose::reply(&message, &body, &account, how == Answer::All, wrote(&message)),
        };
        // The answer that is being written already is the one to go on with; it may go to more people now.
        if draft.kind == Kind::Reply
            && let Some(composer) = self.composer().filter(|composer| !self.writing && composer.read(cx).answers(id)).cloned()
        {
            let (to, cc) = if how == Answer::All { (draft.to, draft.cc) } else { Default::default() };
            return composer.update(cx, |composer, cx| composer.go_on_with(to, cc, window, cx));
        }
        if how != Answer::Again {
            // The answer speaks the way it was spoken to.
            draft.plain = if settings.same_format { body.html.is_none() } else { settings.plain };
            if draft.kind == Kind::Reply {
                let selected = selected.trim();
                if !settings.quote || body == Default::default() {
                    draft.quote = None;
                } else if let Some(quote) = draft.quote.as_mut() {
                    if settings.quote_selected && !selected.is_empty() {
                        (quote.html, quote.text) = (html::from_text(selected), selected.to_string());
                    }
                    quote.flat = !settings.quote_level;
                }
            }
            post.begin(&mut draft, cx);
        }
        let along = if matches!(how, Answer::Forward | Answer::Again) { listed } else { Vec::new() };
        self.compose(draft, along.into_iter().map(Coming::File).collect(), false, window, cx);
    }

    /// The account to write from when the message's own has no servers: the one `message` was sent to, or from.
    fn writer<'a>(&'a self, message: Option<&Message>, cx: &'a App) -> Option<&'a Account> {
        let post = self.post.read(cx);
        let named = message.and_then(|message| {
            let mut people = message.to.iter().chain(&message.cc).chain(&message.bcc).chain([&message.from]);
            people.find_map(|address| post.accounts.iter().find(|account| account.is_me(&address.email)))
        });
        let open = || self.chosen.first().and_then(|conversation| post.accounts.iter().find(|account| account.id == conversation.account));
        named.or_else(open).or_else(|| post.writer(None, cx))
    }

    /// A new message with others in it as files.
    fn enclose(&mut self, messages: Vec<MessageId>, window: &mut Window, cx: &mut Context<Reader>) {
        let post = self.post.read(cx);
        let Some(mut draft) = post.blank(None, cx) else { return ui::accounts::add(cx) };
        if let Ok(Some(first)) = post.engine.store().message(messages[0]) {
            if let Some(account) = self.writer(None, cx) {
                (draft.account, draft.from) = (account.id, account.identities().into_iter().next().unwrap_or(draft.from));
            }
            if messages.len() == 1 {
                // What was encrypted does not go out in the open.
                let outside = post.engine.store().subject_outside(first.id).ok().flatten();
                draft.subject = format!("Fwd: {}", compose::bare(outside.as_deref().unwrap_or(&first.subject)));
            }
        }
        if self.is_hidden(cx) {
            let along = messages
                .into_iter()
                .filter_map(|id| Some((id, post.engine.store().message(id).ok()??.subject)))
                .map(|(id, subject)| Coming::Message(id, format!("{}.eml", file_name(&subject))))
                .collect();
            return cx.emit(ReaderEvent::PopOut(Box::new(draft), along));
        }
        self.compose(draft, Vec::new(), true, window, cx);
        if let Some((composer, _)) = &self.composer {
            composer.update(cx, |composer, cx| composer.enclose(messages, cx));
        }
    }

    /// Opens a draft in the composer: under the conversation, or in the whole pane. `along` is what still has to come,
    /// such as the files of the forwarded message.
    pub fn compose(&mut self, draft: Draft, along: Vec<Coming>, whole: bool, window: &mut Window, cx: &mut Context<Reader>) {
        if self.is_hidden(cx) {
            return cx.emit(ReaderEvent::PopOut(Box::new(draft), along));
        }
        // What was being written here is a draft from now on.
        self.put_aside(cx);
        let composer = cx.new(|cx| Composer::new(draft, along, whole, window, cx));
        let events = cx.subscribe_in(&composer, window, |this, _, event: &ComposerEvent, _, cx| match event {
            ComposerEvent::Sent(id) => {
                this.put_away(cx);
                cx.emit(ReaderEvent::Sending(*id));
                cx.emit(ReaderEvent::Done);
            }
            ComposerEvent::Closed => {
                this.put_aside(cx);
                cx.emit(ReaderEvent::Done);
            }
            ComposerEvent::PopOut(draft, along) => {
                // It goes on, only elsewhere.
                this.put_away(cx);
                cx.emit(ReaderEvent::PopOut(draft.clone(), along.clone()));
            }
            ComposerEvent::Failed(error) => cx.emit(ReaderEvent::Failed(error.clone())),
        });
        let marked = self.to_mark.take();
        composer.update(cx, |composer, cx| {
            composer.focus_first(window, cx);
            marked.iter().for_each(|path| composer.attach_marked(path, cx));
        });
        self.composer = Some((composer, events));
        self.writing = whole;
        if !whole {
            self.hold = None;
        }
        cx.notify();
    }

    pub fn composer(&self) -> Option<&Entity<Composer>> {
        self.composer.as_ref().map(|(composer, _)| composer)
    }

    /// A new message to one person.
    pub(super) fn write_to(&mut self, address: Address, window: &mut Window, cx: &mut Context<Reader>) {
        let post = self.post.read(cx);
        let Some(mut draft) = post.blank(Some(&self.place), cx) else { return ui::accounts::add(cx) };
        draft.to.push(address);
        self.compose(draft, Vec::new(), true, window, cx);
    }

    /// Goes on with a draft of the Drafts folder, whichever program began it. One that is not here yet, or that takes a
    /// key to read, is sent for, and opens once it is there.
    pub fn edit(&mut self, message: MessageId, window: &mut Window, cx: &mut Context<Reader>) {
        self.open_draft(message, true, window, cx);
    }

    /// `asks` when it can still be sent for.
    pub(super) fn open_draft(&mut self, message: MessageId, asks: bool, window: &mut Window, cx: &mut Context<Reader>) {
        let engine = self.post.read(cx).engine.clone();
        let post = self.post.read(cx);
        let store = engine.store();
        let open = || -> Result<Option<(Draft, Vec<File>)>, Error> {
            if let Some(own) = store.draft_of(message)? {
                return Ok(Some((own.draft, Vec::new())));
            }
            let (Some(found), Some(body)) = (store.message(message)?, store.body(message)?) else { return Ok(None) };
            let Some(account) = post.account(found.account) else { return Ok(None) };
            let mut draft = compose::reopen(&found, &body, account);
            store.save_draft(&mut draft)?;
            store.adopt_draft(draft.id, message)?;
            Ok(Some((draft, store.files(message)?)))
        };
        match open() {
            Ok(Some((draft, _))) if composer::go_on(draft.id, window, cx) => {}
            Ok(Some((draft, along))) => {
                let whole = draft.source.is_none() || self.key().is_none();
                self.compose(draft, along.into_iter().map(Coming::File).collect(), whole, window, cx);
            }
            Ok(None) if asks => {
                let sent = engine.fetch_body(message);
                self.editing = sent.is_ok().then_some(message);
                if let Err(error) = sent {
                    cx.emit(ReaderEvent::Failed(error));
                }
                cx.notify();
            }
            Ok(None) => {
                let failure = store.opened(message).and_then(|opened| opened.failure).unwrap_or(Error::Refused(Reason::NotHere.into()));
                cx.emit(ReaderEvent::Failed(failure));
            }
            Err(error) => cx.emit(ReaderEvent::Failed(error)),
        }
    }

    /// Whether Enter on the list means going on with a draft: the conversation is nothing but one.
    pub fn draft_alone(&self) -> Option<MessageId> {
        match self.entries.as_slice() {
            [only] if only.is_draft() => Some(only.message.id),
            _ => None,
        }
    }

    pub(super) fn follow(&mut self, address: &str, window: &mut Window, cx: &mut Context<Reader>) {
        if !address.get(..7).is_some_and(|scheme| scheme.eq_ignore_ascii_case("mailto:")) {
            return files::browse(address, cx);
        }
        let Some(account) = self.writer(None, cx) else { return ui::accounts::add(cx) };
        let Some(mut draft) = compose::mailto(address, account) else { return };
        self.post.read(cx).begin(&mut draft, cx);
        self.compose(draft, Vec::new(), true, window, cx);
    }

    pub(super) fn unsubscribe(&mut self, id: MessageId, window: &mut Window, cx: &mut Context<Reader>) {
        let Some(message) = self.entry(id).map(|entry| entry.message.clone()) else { return };
        let Some(way) = message.unsubscribe else { return };
        if let Some(url) = way.url.clone().filter(|_| way.one_click) {
            let (reader, name) = (cx.weak_entity(), message.from.display().to_string());
            ui::ask(tr!("reader.unsubscribe_title", name = name), tr!("reader.unsubscribe_description"), tr!("reader.unsubscribe"), false, window, cx, move |_, cx| {
                let _ = reader.update(cx, |reader, cx| reader.leave_list(id, url.clone(), cx));
            });
        } else if let Some(address) = way.mailto {
            self.follow(&address, window, cx);
        } else if let Some(url) = way.url {
            files::browse(&url, cx);
        }
    }

    fn leave_list(&mut self, id: MessageId, url: String, cx: &mut Context<Reader>) {
        let engine = self.post.read(cx).engine.clone();
        let asked = cx.background_spawn(async move {
            engine.unsubscribe(&url)?;
            // The other programs of the user learn of it too.
            engine.change(&[id], betterletter_core::store::Change::Add(betterletter_core::Flags::UNSUBSCRIBED)).map(|_| ())
        });
        cx.spawn(async move |this, cx| {
            let asked = asked.await;
            let _ = this.update(cx, |_, cx| match asked {
                Ok(()) => cx.emit(ReaderEvent::Said(tr!("reader.unsubscribed"))),
                Err(error) => cx.emit(ReaderEvent::Failed(error)),
            });
        })
        .detach();
    }

    // The message as it came.

    fn want_whole(&mut self, id: MessageId, whole: Whole, cx: &mut Context<Reader>) {
        self.wholes.push((id, whole));
        if let Err(error) = self.post.read(cx).engine.fetch_source(id) {
            self.wholes.retain(|(own, _)| *own != id);
            cx.emit(ReaderEvent::Failed(error));
        }
    }

    pub(super) fn source_came(&mut self, id: MessageId, came: &Result<PathBuf, Error>, window: &mut Window, cx: &mut Context<Reader>) {
        // Other windows ask for sources too.
        let wanted: Vec<Whole> = self.wholes.extract_if(.., |(own, _)| *own == id).map(|(_, whole)| whole).collect();
        for whole in wanted {
            let path = match came {
                Ok(path) => path,
                Err(error) => return cx.emit(ReaderEvent::Failed(error.clone())),
            };
            match whole {
                Whole::Source => {
                    let subject = self.post.read(cx).engine.store().message(id).ok().flatten().map(|message| message.subject).unwrap_or_default();
                    crate::ui::source::open(path, subject, cx);
                }
                Whole::Save(to) => match files::save(path, &to) {
                    Ok(()) => cx.emit(ReaderEvent::Saved(to)),
                    Err(error) => cx.emit(ReaderEvent::Failed(error)),
                },
                Whole::Redirect => {
                    let post = self.post.read(cx);
                    let Ok(Some(message)) = post.engine.store().message(id) else { continue };
                    let Some(account) = post.account(message.account).filter(|own| !own.is_local()).or_else(|| self.writer(Some(&message), cx)) else { continue };
                    let draft = compose::redirect(&message, account, Vec::new(), path.clone());
                    self.compose(draft, Vec::new(), false, window, cx);
                }
            }
        }
    }

    pub fn show_source(&mut self, cx: &mut Context<Reader>) {
        if let Some(id) = self.aim().map(|entry| entry.message.id) {
            self.source_of(id, cx);
        }
    }

    pub fn show_original(&mut self, cx: &mut Context<Reader>) {
        if let Some(id) = self.aim().map(|entry| entry.message.id) {
            self.original_of(id, cx);
        }
    }

    /// Opens the message in the looks its writer gave it.
    pub(super) fn original_of(&mut self, id: MessageId, cx: &mut Context<Reader>) {
        let Some(entry) = self.entry(id) else { return };
        let (subject, pictures) = (entry.message.subject.clone(), matches!(&entry.text, Text::Here(shown) if shown.pictures));
        ui::original::open(self.post.read(cx).engine.clone(), id, subject, pictures, cx);
    }

    pub(super) fn source_of(&mut self, id: MessageId, cx: &mut Context<Reader>) {
        self.want_whole(id, Whole::Source, cx);
    }

    /// Keeps what is chosen as files: one message under a name the user picks, several in a folder.
    pub fn save_message(&mut self, window: &mut Window, cx: &mut Context<Reader>) {
        if self.chosen.len() < 2 {
            if let Some(id) = self.aim().map(|entry| entry.message.id) {
                self.save_message_as(id, SaveAs::Mail, window, cx);
            }
            return;
        }
        let messages: Vec<MessageId> = self.chosen.iter().flat_map(|conversation| conversation.messages.clone()).collect();
        let picked = files::pick(files::Wanted::Folder, tr!("reader.save_here"), cx);
        cx.spawn_in(window, async move |this, cx| {
            let Some(folder) = picked.await.into_iter().next() else { return };
            let _ = this.update(cx, |this, cx| {
                let mut taken: Vec<PathBuf> = Vec::new();
                for id in messages {
                    let Some(name) = this.post.read(cx).engine.store().message(id).ok().flatten().map(|message| file_name(&message.subject)) else { continue };
                    let mut path = files::free_path(&folder, &format!("{name}.eml"));
                    if taken.contains(&path) {
                        path = files::free_path(&folder, &format!("{name} {id}.eml"));
                    }
                    taken.push(path.clone());
                    this.want_whole(id, Whole::Save(path), cx);
                }
            });
        })
        .detach();
    }

    pub(super) fn save_message_as(&mut self, id: MessageId, kind: SaveAs, window: &mut Window, cx: &mut Context<Reader>) {
        let Some(subject) = self.post.read(cx).engine.store().message(id).ok().flatten().map(|message| message.subject) else { return };
        let picked = files::pick_new(&format!("{}.{}", file_name(&subject), kind.extension()), cx);
        cx.spawn_in(window, async move |this, cx| {
            let Some(path) = picked.await else { return };
            let _ = this.update_in(cx, |this, window, cx| {
                let kind = if path.extension().is_some() { SaveAs::of(&path) } else { kind };
                match kind {
                    SaveAs::Mail => this.want_whole(id, Whole::Save(path), cx),
                    kind => this.write_paper(vec![id], kind, path, window, cx),
                }
            });
        })
        .detach();
    }

    /// Writes messages out as they read, in one file.
    fn write_paper(&mut self, messages: Vec<MessageId>, kind: SaveAs, path: PathBuf, window: &mut Window, cx: &mut Context<Reader>) {
        let engine = self.post.read(cx).engine.clone();
        let pictures = cx.global::<Settings>().pictures == crate::settings::Pictures::Always;
        let made = cx.background_spawn(async move { paper::Paper::of(&engine, &messages, pictures) });
        cx.spawn_in(window, async move |this, cx| {
            let made = made.await;
            let to = path.clone();
            let written = match (made, kind) {
                (Err(error), _) => Err(error),
                (Ok(paper), SaveAs::Plain) => std::fs::write(&path, paper.text).map_err(|error| Error::file(&path, error)),
                (Ok(paper), SaveAs::Rich) => cx.background_spawn(async move { paper::rich(&paper.html, &path) }).await,
                (Ok(paper), _) => match cx.update(|window, cx| paper::pdf(&paper.html, &path, window, cx)) {
                    Ok(done) => done.await,
                    Err(_) => return,
                },
            };
            let _ = this.update(cx, |_, cx| match written {
                Ok(()) => cx.emit(ReaderEvent::Saved(to)),
                Err(error) => cx.emit(ReaderEvent::Failed(error)),
            });
        })
        .detach();
    }

    /// The conversation as a PDF.
    pub fn export_pdf(&mut self, window: &mut Window, cx: &mut Context<Reader>) {
        let messages = self.on_paper();
        let Some(subject) = self.entries.last().map(|entry| entry.message.subject.clone()).filter(|_| !messages.is_empty()) else { return };
        let picked = files::pick_new(&format!("{}.pdf", file_name(&subject)), cx);
        cx.spawn_in(window, async move |this, cx| {
            if let Some(path) = picked.await {
                let _ = this.update_in(cx, |this, window, cx| this.write_paper(messages, SaveAs::Pdf, path, window, cx));
            }
        })
        .detach();
    }

    /// Hands the conversation over as a PDF, through the system's menu.
    pub fn share(&mut self, window: &mut Window, cx: &mut Context<Reader>) {
        let messages = self.on_paper();
        let Some(subject) = self.entries.last().map(|entry| entry.message.subject.clone()).filter(|_| !messages.is_empty()) else { return };
        let name = format!("{}.pdf", file_name(&subject));
        let path = match share::place(&name) {
            Ok(path) => path,
            Err(error) => return cx.emit(ReaderEvent::Failed(Error::file(Path::new(&name), error))),
        };
        // Where the user clicked; for a command from the keyboard under the buttons of the bar.
        let at = if window.last_input_was_keyboard() { point(window.viewport_size().width - px(28.), px(40.)) } else { window.mouse_position() };
        let engine = self.post.read(cx).engine.clone();
        let pictures = cx.global::<Settings>().pictures == crate::settings::Pictures::Always;
        let made = cx.background_spawn(async move { paper::Paper::of(&engine, &messages, pictures) });
        cx.spawn_in(window, async move |this, cx| {
            let made = match made.await {
                Ok(paper) => match cx.update(|window, cx| paper::pdf(&paper.html, &path, window, cx)) {
                    Ok(done) => done.await,
                    Err(_) => return,
                },
                Err(error) => Err(error),
            };
            let _ = this.update_in(cx, |_, window, cx| match made {
                Ok(()) => share::offer(&path, at, window),
                Err(error) => cx.emit(ReaderEvent::Failed(error)),
            });
        })
        .detach();
    }

    pub fn print(&mut self, window: &mut Window, cx: &mut Context<Reader>) {
        let messages = self.on_paper();
        if messages.is_empty() {
            return;
        }
        let engine = self.post.read(cx).engine.clone();
        let pictures = cx.global::<Settings>().pictures == crate::settings::Pictures::Always;
        let made = cx.background_spawn(async move { paper::Paper::of(&engine, &messages, pictures) });
        cx.spawn_in(window, async move |this, cx| {
            let printed = match made.await {
                Ok(paper) => match cx.update(|window, cx| paper::print(&paper.html, window, cx)) {
                    Ok(done) => done.await,
                    Err(_) => return,
                },
                Err(error) => Err(error),
            };
            if let Err(error) = printed {
                let _ = this.update(cx, |_, cx| cx.emit(ReaderEvent::Failed(error)));
            }
        })
        .detach();
    }

    /// The open messages, as they stand on the screen.
    fn on_paper(&self) -> Vec<MessageId> {
        self.entries.iter().filter(|entry| entry.open && !entry.is_draft()).map(|entry| entry.message.id).collect()
    }
}

/// A subject as the name of a file.
pub fn file_name(subject: &str) -> String {
    let name: String = subject.chars().map(|c| if c.is_control() || matches!(c, '/' | ':' | '\\') { '-' } else { c }).take(80).collect();
    let name = name.trim().trim_start_matches('.');
    if name.is_empty() { t!("list.no_subject").to_string() } else { name.to_string() }
}

/// `On 7 December 2026 at 10:00, Jan Kowalski wrote:`, over the text of an answer.
fn wrote(message: &Message) -> String {
    let name = if message.from.name.is_empty() { message.from.email.clone() } else { format!("{} <{}>", message.from.name, message.from.email) };
    dates::capital(&t!("reader.wrote", date = dates::full(message.date, dates::now().time_zone()), name = name))
}

fn listed(addresses: &[Address]) -> String {
    addresses.iter().map(|address| if address.name.is_empty() { address.email.clone() } else { format!("{} <{}>", address.name, address.email) }).collect::<Vec<_>>().join(", ")
}

/// Who wrote a message, when and to whom, line by line.
pub fn head_lines(message: &Message) -> Vec<(String, String)> {
    let mut lines = vec![
        (t!("reader.from").to_string(), listed(std::slice::from_ref(&message.from))),
        (t!("reader.date").to_string(), dates::full(message.date, dates::now().time_zone())),
        (t!("compose.subject").to_string(), message.subject.clone()),
        (t!("compose.to").to_string(), listed(&message.to)),
    ];
    if !message.cc.is_empty() {
        lines.push((t!("compose.cc").to_string(), listed(&message.cc)));
    }
    lines
}

/// The lines over a forwarded text.
fn forwarded(message: &Message) -> String {
    let mut lines = vec![format!("---------- {} ----------", t!("reader.forwarded"))];
    lines.extend(head_lines(message).into_iter().map(|(name, value)| format!("{name}: {value}")));
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{SaveAs, file_name};

    #[test]
    fn a_subject_becomes_a_name_the_disk_takes() {
        let _turn = crate::tests::language("en");
        assert_eq!(file_name("Re: plan 1/2"), "Re- plan 1-2");
        assert_eq!(file_name("  ..hidden "), "hidden");
        assert_eq!(file_name("\n"), "-");
        assert_eq!(file_name(""), "(no subject)");
        assert!(file_name(&"ż".repeat(300)).chars().count() <= 80);
    }

    #[test]
    fn the_name_says_the_format() {
        assert_eq!(["a.PDF", "a.rtf", "a.txt", "a.eml", "a.doc"].map(|name| SaveAs::of(Path::new(name))), [SaveAs::Pdf, SaveAs::Rich, SaveAs::Plain, SaveAs::Mail, SaveAs::Mail]);
    }
}
