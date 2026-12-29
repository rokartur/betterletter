//! What the user does to the mail in this window, how it is taken back and done again, and the questions some of it
//! needs first: where to, when, really.

use std::path::PathBuf;
use std::rc::Rc;

use betterletter_core::store::{Mark, Undo};
use betterletter_core::{Address, Color, Conversation, FolderId, MessageId, Place, Role as Purpose};
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::notification::Notification;
use gpui_kit::*;

use super::{BetterLetter, Changed, TOAST};
use crate::acts::{self, Act};
use crate::post::{category_name, sender_of};
use crate::settings::{self, Settings};
use crate::ui::mail_list::Asking;
use crate::ui::palette::Palette;
use crate::ui::{self, Variant};
use crate::{contacts, downloads, files, tr, windows};

/// How many changes can be taken back, one after another.
const UNDO: usize = 50;
/// More windows than this at once are a slip of the hand.
const WINDOWS: usize = 12;

pub(super) struct Undone {
    undo: Undo,
    what: What,
    /// What the toast said of it.
    text: Option<SharedString>,
}

/// What was done, to do it once more.
enum What {
    Act(Act, Vec<Conversation>),
    /// Everything in these folders was marked as read.
    Read(Vec<FolderId>),
}

/// The senders of these conversations, each once.
fn senders(conversations: &[Conversation]) -> Vec<Address> {
    let mut senders: Vec<Address> = Vec::new();
    for sender in conversations.iter().filter_map(sender_of) {
        if !senders.iter().any(|own| own.same(&sender.email)) {
            senders.push(sender.clone());
        }
    }
    senders
}

impl BetterLetter {
    pub(super) fn act_on_chosen(&mut self, act: Act, window: &mut Window, cx: &mut Context<BetterLetter>) {
        self.act(act, self.chosen(cx), window, cx);
    }

    pub(super) fn act(&mut self, act: Act, conversations: Vec<Conversation>, window: &mut Window, cx: &mut Context<BetterLetter>) {
        if conversations.is_empty() {
            return;
        }
        if let Act::Flag(Some(color)) = act
            && cx.global::<Settings>().flag != color
        {
            settings::change(cx, |settings| settings.flag = color);
        }
        let post = self.post.read(cx);
        // What is in the trash already can only go for good.
        let gone = act == Act::Trash && conversations.iter().all(|conversation| conversation.messages.iter().all(|message| post.in_trash(*message)));
        if gone || act == Act::Delete { self.confirm_delete(conversations, window, cx) } else { self.carry_out(act, conversations, window, cx) }
    }

    fn confirm_delete(&mut self, conversations: Vec<Conversation>, window: &mut Window, cx: &mut Context<BetterLetter>) {
        let (betterletter, conversations) = (cx.weak_entity(), Rc::new(conversations));
        let (title, text) = match conversations.as_slice() {
            [one] => (tr!("delete.title_one", subject = crate::post::subject_of(&one.subject, one.seal)), tr!("delete.description_one")),
            several => (tr!("delete.title", count = several.len()), tr!("delete.description")),
        };
        ui::ask(title, text, tr!("list.delete"), true, window, cx, move |window, cx| {
            let _ = betterletter.update(cx, |betterletter, cx| betterletter.carry_out(Act::Delete, conversations.to_vec(), window, cx));
        });
    }

    fn carry_out(&mut self, act: Act, conversations: Vec<Conversation>, window: &mut Window, cx: &mut Context<BetterLetter>) {
        self.redone.clear();
        self.do_and_note(act, conversations, window, cx);
    }

    /// Does it, says so, and remembers how to take it back.
    fn do_and_note(&mut self, act: Act, conversations: Vec<Conversation>, window: &mut Window, cx: &mut Context<BetterLetter>) {
        self.list.update(cx, |list, cx| list.advance(&conversations, cx));
        let done = match acts::act(act, &conversations, cx) {
            Ok(done) => done,
            Err(error) => return self.fail(&error, window, cx),
        };
        if matches!(act, Act::Trash | Act::Delete) {
            let messages: Vec<MessageId> = conversations.iter().flat_map(|conversation| conversation.messages.iter().copied()).collect();
            downloads::deleted(&messages, cx);
        }
        self.refresh(window, cx);
        // A toast of an earlier change would offer to take back this one.
        window.remove_notification::<Changed>(cx);
        let back = !done.undo.is_empty();
        if back {
            self.keep_undone(Undone { undo: done.undo, what: What::Act(act, conversations), text: done.text.clone() });
        }
        if let Some(text) = done.text {
            self.say_changed(text, back, window, cx);
        }
    }

    fn keep_undone(&mut self, undone: Undone) {
        self.undone.push(undone);
        if self.undone.len() > UNDO {
            self.undone.remove(0);
        }
    }

    /// The last change of a window that closed with the conversation it was for can still be taken back in this one.
    pub(super) fn take_over(&mut self, undone: Undone, window: &mut Window, cx: &mut Context<BetterLetter>) {
        self.redone.clear();
        window.remove_notification::<Changed>(cx);
        let text = undone.text.clone();
        self.keep_undone(undone);
        if let Some(text) = text {
            self.say_changed(text, true, window, cx);
        }
    }

    /// Says what was done, and with `back` offers to take it back.
    fn say_changed(&self, text: SharedString, back: bool, window: &mut Window, cx: &mut Context<BetterLetter>) {
        let mut note = Notification::new().id::<Changed>().message(text);
        if back {
            let betterletter = cx.weak_entity();
            note = note.action(move |_, _, _| {
                let betterletter = betterletter.clone();
                ui::button("undo", Variant::Secondary, tr!("command.undo")).on_click(move |_, window, cx| {
                    let _ = betterletter.update(cx, |betterletter, cx| betterletter.undo(window, cx));
                })
            });
        }
        window.push_notification(note.timeout(Some(TOAST)), cx);
    }

    /// Reads counts and rows again at once; the engine's own news of a change comes a moment later.
    pub(super) fn refresh(&mut self, window: &mut Window, cx: &mut Context<BetterLetter>) {
        self.post.update(cx, |post, cx| {
            post.reload(cx);
            cx.notify();
        });
        self.list.update(cx, |list, cx| list.reload(window, cx));
    }

    pub(super) fn undo(&mut self, window: &mut Window, cx: &mut Context<BetterLetter>) {
        window.remove_notification::<Changed>(cx);
        let Some(last) = self.undone.pop() else { return };
        if let Err(error) = self.post.read(cx).engine.undo(&last.undo) {
            return self.fail(&error, window, cx);
        }
        self.refresh(window, cx);
        if let What::Act(_, conversations) = &last.what {
            let keys = conversations.iter().map(Conversation::key).collect();
            self.list.update(cx, |list, cx| list.expect(keys, false, window, cx));
        }
        self.redone.push(last);
    }

    pub(super) fn redo(&mut self, window: &mut Window, cx: &mut Context<BetterLetter>) {
        let Some(last) = self.redone.pop() else { return };
        match last.what {
            What::Act(act, conversations) => self.do_and_note(act, conversations, window, cx),
            What::Read(folders) => self.read_folders(folders, last.text, window, cx),
        }
    }

    pub(super) fn can_undo(&self) -> bool {
        !self.undone.is_empty()
    }

    pub(super) fn can_redo(&self) -> bool {
        !self.redone.is_empty()
    }

    // Senders.

    pub(super) fn mark_senders(&mut self, mark: Mark, conversations: &[Conversation], window: &mut Window, cx: &mut Context<BetterLetter>) {
        self.mark(mark, &senders(conversations), window, cx);
    }

    /// Changes what the user makes of these people.
    pub(super) fn mark(&mut self, mark: Mark, people: &[Address], window: &mut Window, cx: &mut Context<BetterLetter>) {
        let [first, ..] = people else { return };
        let engine = &self.post.read(cx).engine;
        let done = people.iter().try_for_each(|address| engine.mark_sender(address, mark));
        let name = if people.len() == 1 { first.display().to_string() } else { rust_i18n::t!("sender.several", count = people.len()).to_string() };
        let said = match mark {
            Mark::Vip(true) => Some(tr!("sender.is_vip", name = name)),
            Mark::Vip(false) => None,
            Mark::Blocked(true) => Some(tr!("sender.is_blocked", name = name)),
            Mark::Blocked(false) => Some(tr!("sender.is_unblocked", name = name)),
            Mark::Trusted(_) => None,
            Mark::Category(Some(category)) => Some(tr!("sender.is_in", name = name, category = category_name(Some(category)))),
            Mark::Category(None) => Some(tr!("sender.is_by_itself", name = name)),
        };
        self.refresh(window, cx);
        self.report(done, said, window, cx);
    }

    /// Turns a mark of the chosen senders on, or off when all of them have it.
    pub(super) fn toggle_mark(&mut self, is: fn(&betterletter_core::store::Sender) -> bool, mark: fn(bool) -> Mark, window: &mut Window, cx: &mut Context<BetterLetter>) {
        let people = senders(&self.chosen(cx));
        let post = self.post.read(cx);
        let all = people.iter().all(|address| post.sender(&address.email).is_some_and(is));
        self.mark(mark(!all), &people, window, cx);
    }

    /// Hands a person to the address book of the system.
    pub(super) fn add_contact(&mut self, address: &Address, window: &mut Window, cx: &mut Context<BetterLetter>) {
        if let Err(error) = contacts::add(address, cx) {
            self.fail(&error, window, cx);
        }
    }

    // Questions.

    /// What needs to know more first: the mailbox, the time.
    pub(super) fn ask(&mut self, asking: Asking, conversations: Vec<Conversation>, window: &mut Window, cx: &mut Context<BetterLetter>) {
        if conversations.is_empty() {
            return;
        }
        match asking {
            Asking::MoveTo | Asking::CopyTo => {
                self.show_palette(move |window, cx| Palette::folders(conversations, asking == Asking::CopyTo, window, cx), window, cx);
            }
            Asking::Remind => {
                let betterletter = cx.weak_entity();
                ui::when::ask(tr!("remind.title"), tr!("remind.ok"), window, cx, move |at, window, cx| {
                    let _ = betterletter.update(cx, |betterletter, cx| betterletter.act(Act::Remind(Some(at)), conversations.clone(), window, cx));
                });
            }
            Asking::Contact => {
                if let Some(sender) = senders(&conversations).first() {
                    self.add_contact(sender, window, cx);
                }
            }
            Asking::Rules => {
                let messages: Vec<MessageId> = conversations.iter().flat_map(|conversation| conversation.messages.iter().copied()).collect();
                let post = self.post.read(cx);
                if post.engine.store().rules().is_ok_and(|rules| rules.iter().all(|rule| rule.off)) {
                    return ui::settings::open(ui::settings::Page::Rules, cx);
                }
                let done = post.engine.apply_rules(&messages);
                self.report(done, Some(tr!("toast.rules_applied")), window, cx);
            }
            Asking::Window => {
                let place = self.list.read(cx).place().clone();
                for conversation in conversations.iter().take(WINDOWS) {
                    windows::open_main(place.clone(), Some(conversation.key()), false, cx);
                }
            }
        }
    }

    /// The usual times for a reminder, to choose with the keys.
    pub(super) fn ask_when(&mut self, window: &mut Window, cx: &mut Context<BetterLetter>) {
        let conversations = self.chosen(cx);
        if !conversations.is_empty() {
            self.show_palette(move |window, cx| Palette::times(conversations, window, cx), window, cx);
        }
    }

    /// Moves the chosen mail where other mail of its sender went.
    pub(super) fn move_as_usual(&mut self, window: &mut Window, cx: &mut Context<BetterLetter>) {
        let conversations = self.chosen(cx);
        let usual = conversations.first().and_then(|first| self.post.read(cx).engine.store().usual_folder(*first.messages.last()?).ok()?);
        match usual {
            Some(folder) => self.act(Act::Move(folder), conversations, window, cx),
            None => self.ask(Asking::MoveTo, conversations, window, cx),
        }
    }

    pub(super) fn toggle_flag(&mut self, window: &mut Window, cx: &mut Context<BetterLetter>) {
        let on = self.chosen(cx).iter().any(|conversation| conversation.color.is_some());
        let usual: Color = cx.global::<Settings>().flag;
        self.act_on_chosen(Act::Flag((!on).then_some(usual)), window, cx);
    }

    // Whole mailboxes.

    /// Marks what the list shows as read.
    pub(super) fn read_here(&mut self, window: &mut Window, cx: &mut Context<BetterLetter>) {
        let place = self.list.read(cx).place().clone();
        if matches!(place, Place::Role(_) | Place::Folder(_) | Place::Several(_)) {
            return self.read_all(&place, window, cx);
        }
        // A search has no mailbox of its own: what it found is marked.
        let unread: Vec<Conversation> = self.list.read(cx).loaded(cx).into_iter().filter(|conversation| conversation.unread).collect();
        self.act(Act::Read(true), unread, window, cx);
    }

    /// Marks everything in the mailboxes of a place as read.
    pub(super) fn read_all(&mut self, place: &Place, window: &mut Window, cx: &mut Context<BetterLetter>) {
        let post = self.post.read(cx);
        let folders: Vec<FolderId> = post.folders_in(place).iter().filter(|folder| folder.unread > 0).map(|folder| folder.id).collect();
        if !folders.is_empty() {
            let text = tr!("act.all_read", place = post.name(place, cx));
            self.redone.clear();
            self.read_folders(folders, Some(text), window, cx);
        }
    }

    fn read_folders(&mut self, folders: Vec<FolderId>, text: Option<SharedString>, window: &mut Window, cx: &mut Context<BetterLetter>) {
        let engine = &self.post.read(cx).engine;
        let done = folders.iter().try_fold(Undo::default(), |undo, folder| Ok(undo.and(engine.read_all(*folder)?)));
        self.refresh(window, cx);
        window.remove_notification::<Changed>(cx);
        match done {
            Ok(undo) => {
                self.keep_undone(Undone { undo, what: What::Read(folders), text: text.clone() });
                if let Some(text) = text {
                    self.say_changed(text, true, window, cx);
                }
            }
            Err(error) => self.fail(&error, window, cx),
        }
    }

    pub(super) fn erase(&mut self, role: Purpose, window: &mut Window, cx: &mut Context<BetterLetter>) {
        self.sidebar.update(cx, |sidebar, cx| sidebar.confirm_erase(role, None, window, cx));
    }

    /// Reads the open mailbox from the server once more.
    pub(super) fn rebuild(&mut self, window: &mut Window, cx: &mut Context<BetterLetter>) {
        let post = self.post.read(cx);
        let folders: Vec<FolderId> = post.folders_in(self.list.read(cx).place()).iter().map(|folder| folder.id).collect();
        let done = folders.into_iter().try_for_each(|folder| post.engine.rebuild(folder));
        self.report(done, Some(tr!("toast.rebuilding")), window, cx);
    }

    /// Asks where to, then writes the mail of a folder there as a `.mbox`.
    pub(super) fn export(&mut self, folder: FolderId, window: &mut Window, cx: &mut Context<BetterLetter>) {
        let picked = files::pick(files::Wanted::Folder, tr!("export.choose"), cx);
        cx.spawn_in(window, async move |this, cx| {
            let Some(to) = picked.await.into_iter().next() else { return };
            let _ = this.update_in(cx, |this, window, cx| {
                let done = this.post.read(cx).engine.export(folder, &to).map(|_| ());
                this.report(done, None, window, cx);
                ui::activity::open(cx);
            });
        })
        .detach();
    }

    pub(super) fn export_here(&mut self, window: &mut Window, cx: &mut Context<BetterLetter>) {
        let folder = self.post.read(cx).folders_in(self.list.read(cx).place()).first().map(|folder| folder.id);
        if let Some(folder) = folder {
            self.export(folder, window, cx);
        }
    }

    /// Asks for mailboxes of another program, and brings their mail in.
    pub(super) fn import(&mut self, window: &mut Window, cx: &mut Context<BetterLetter>) {
        let picked = files::pick(files::Wanted::All, tr!("import.choose"), cx);
        cx.spawn_in(window, async move |this, cx| {
            let paths = picked.await;
            if !paths.is_empty() {
                let _ = this.update_in(cx, |this, window, cx| this.import_from(paths, window, cx));
            }
        })
        .detach();
    }

    /// Imports mailboxes and messages at these places into a mailbox on this computer.
    pub fn import_from(&mut self, paths: Vec<PathBuf>, window: &mut Window, cx: &mut Context<BetterLetter>) {
        let done = self.post.read(cx).engine.import(paths, &tr!("import.folder")).map(|_| ());
        self.report(done, None, window, cx);
        ui::activity::open(cx);
    }
}

#[cfg(test)]
mod tests {
    use betterletter_core::{Address, Conversation, Person};

    use super::senders;

    #[test]
    fn every_sender_counts_once_and_the_user_not_at_all() {
        let person = |email: &str, me: bool| Person { address: Address::new("", email), me, unread: false };
        let line = |people: Vec<Person>| Conversation { people, ..Conversation::default() };
        let lines = [line(vec![person("jan@example.com", false), person("me@example.com", true)]), line(vec![person("JAN@example.com", false)]), line(vec![person("me@example.com", true)])];
        assert_eq!(senders(&lines).iter().map(|address| address.email.as_str()).collect::<Vec<_>>(), ["jan@example.com"]);
    }
}
