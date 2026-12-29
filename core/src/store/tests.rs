use std::collections::HashSet;

use super::*;
use crate::condition::{Condition, Conditions, Rule, Smart, Test, What};
use crate::model::{Addressed, Conversation, Draft, DraftState, Filter, Listing, Place, Scope, Sort};

/// A store in a folder of its own with one account and the usual folders.
struct Fixture {
    store: Store,
    account: AccountId,
    folder: PathBuf,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

fn fixture(name: &str) -> Fixture {
    let folder = std::env::temp_dir().join(format!("betterletter-store-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    let store = Store::open(&folder).unwrap();
    let account = store.add_account(&Account { email: "me@example.com".into(), name: "Me".into(), ..Account::default() }).unwrap();
    let found = |path: &str, role| Found { path: path.into(), delimiter: Some('/'), role, selectable: true };
    store
        .sync_folders(
            account,
            &[
                found("INBOX", Some(Role::Inbox)),
                found("Sent", Some(Role::Sent)),
                found("Trash", Some(Role::Trash)),
                found("Drafts", Some(Role::Drafts)),
                found("Archive", Some(Role::Archive)),
                found("Praca/Wa&AXw-ne", None),
            ],
        )
        .unwrap();
    Fixture { store, account, folder }
}

impl Fixture {
    fn id(&self, path: &str) -> FolderId {
        self.store.folders().unwrap().into_iter().find(|folder| folder.path == path).unwrap().id
    }

    fn arrive(&self, folder: &str, uid: u32, header: &str) -> MessageId {
        self.store.arrive(self.account, self.id(folder), &[arrived(uid, header)]).unwrap()[0].0
    }

    fn inbox(&self) -> Vec<Conversation> {
        self.list(Place::Role(Role::Inbox), Filter::default())
    }

    fn list(&self, place: Place, filter: Filter) -> Vec<Conversation> {
        self.store.list(&Listing { filter, ..Listing::of(place) }, None, &HashSet::new(), 100).unwrap()
    }
}

fn arrived(uid: u32, header: &str) -> Arrived {
    let headers = mime::headers(format!("{header}\r\n\r\n").as_bytes());
    let structure = Part { section: "1".into(), mime: "text/plain".into(), ..Part::default() };
    Arrived { uid: Some(uid), internal_date: 1_796_000_000 + i64::from(uid), headers, structure: Some(structure), ..Arrived::default() }
}

#[test]
fn a_reply_joins_its_thread_across_folders() {
    let f = fixture("threads");
    f.arrive("INBOX", 1, "Message-ID: <a>\r\nFrom: Jan <jan@example.com>\r\nSubject: Plan");
    f.arrive("Sent", 1, "Message-ID: <b>\r\nIn-Reply-To: <a>\r\nFrom: Me <me@example.com>\r\nTo: jan@example.com\r\nSubject: Re: Plan");
    f.arrive("INBOX", 2, "Message-ID: <x>\r\nFrom: Ola <ola@example.com>\r\nSubject: Inne");
    // The grandchild arrives before the message that connects it.
    f.arrive("INBOX", 3, "Message-ID: <d>\r\nReferences: <c>\r\nFrom: Jan <jan@example.com>\r\nSubject: Re: Plan");
    assert_eq!(f.inbox().len(), 3);
    f.arrive("INBOX", 4, "Message-ID: <c>\r\nReferences: <a> <b>\r\nFrom: Anna <anna@example.com>\r\nSubject: Re: Plan");
    let list = f.inbox();
    assert_eq!(list.iter().map(|line| (line.subject.as_str(), line.count)).collect::<Vec<_>>(), [("Re: Plan", 4), ("Inne", 1)]);
    let people: Vec<(&str, bool)> = list[0].people.iter().map(|person| (person.address.name.as_str(), person.me)).collect();
    assert_eq!(people, [("Jan", false), ("Me", true), ("Anna", false)]);
    assert_eq!(list[0].messages.len(), 3, "only what is in the inbox is the line's");
    let messages = f.store.conversation(list[0].thread, &Place::Role(Role::Inbox)).unwrap();
    assert_eq!(messages.iter().map(|message| message.message_id.as_str()).collect::<Vec<_>>(), ["a", "b", "d", "c"]);
    assert_eq!(f.list(Place::Folder(f.id("Sent")), Filter::default())[0].people[0].address.email, "jan@example.com");
}

#[test]
fn a_conversation_unfolds_into_the_messages_the_reader_shows() {
    let f = fixture("parts");
    let first = f.arrive("INBOX", 1, "Message-ID: <a>\r\nFrom: Jan <jan@example.com>\r\nTo: me@example.com\r\nSubject: Plan");
    let sent = f.arrive("Sent", 2, "Message-ID: <b>\r\nIn-Reply-To: <a>\r\nFrom: Me <me@example.com>\r\nTo: jan@example.com\r\nSubject: Re: Plan");
    let last = f.arrive("INBOX", 3, "Message-ID: <c>\r\nReferences: <a> <b>\r\nFrom: Anna <anna@example.com>\r\nSubject: Re: Plan");
    let gone = f.arrive("INBOX", 4, "Message-ID: <d>\r\nReferences: <a>\r\nFrom: Jan <jan@example.com>\r\nSubject: Re: Plan");
    f.store.change(&[gone], Change::Move(f.id("Trash"))).unwrap();
    f.store.change(&[first], Change::Add(Flags::SEEN)).unwrap();
    f.arrive("INBOX", 5, "Message-ID: <x>\r\nFrom: Ola <ola@example.com>\r\nSubject: Inne");
    let listing = Listing::of(Place::Role(Role::Inbox));
    let list = f.inbox();
    let lines: Vec<&Conversation> = list.iter().collect();
    let parts = f.store.parts(&lines, &listing, true).unwrap();
    let of = |parts: &HashMap<ThreadId, Vec<Conversation>>, at: usize| parts[&list[at].thread].iter().map(|part| (part.key(), part.unread)).collect::<Vec<_>>();
    assert_eq!((parts.len(), of(&parts, 0).len()), (2, 1));
    assert_eq!(of(&parts, 1), [(-last, true), (-sent, true), (-first, false)]);
    let me = &parts[&list[1].thread][1];
    assert_eq!((me.outgoing, me.folder, me.messages.as_slice(), me.writer.display()), (true, f.id("Sent"), [sent].as_slice(), "Me"));
    assert_eq!(list[1].writer.display(), "Anna");
    // Without what is in other mailboxes, and with the oldest on top.
    let up = Listing { ascending: true, ..listing.clone() };
    assert_eq!(of(&f.store.parts(&lines, &up, false).unwrap(), 1), [(-first, false), (-last, true)]);
    assert!(f.store.parts(&[], &listing, true).unwrap().is_empty());
}

#[test]
fn a_change_shows_at_once_and_waits_for_the_server() {
    let f = fixture("changes");
    let id = f.arrive("INBOX", 7, "Message-ID: <a>\r\nFrom: jan@example.com");
    assert_eq!(f.store.folders().unwrap()[0].unread, 1);
    let read = f.store.change(&[id], Change::Add(Flags::SEEN)).unwrap();
    let moved = f.store.change(&[id], Change::Move(f.id("Archive"))).unwrap();
    assert!(f.inbox().is_empty());
    let unsettled = f.store.unsettled(f.account).unwrap();
    assert_eq!(unsettled, [Unsettled { id, server_folder: f.id("INBOX"), uid: 7, folder: f.id("Archive"), flags: Flags::SEEN, server_flags: Flags::default(), deleted: false }]);
    // Undone before the server heard of it: nothing is left to do.
    f.store.undo(&moved).unwrap();
    f.store.undo(&read).unwrap();
    assert!(f.store.unsettled(f.account).unwrap().is_empty());
    assert_eq!(f.inbox().len(), 1);
    // Undone after: the row knows where it is, and the way back is one more change.
    let moved = f.store.change(&[id], Change::Move(f.id("Archive"))).unwrap();
    f.store.settle_move(id, f.id("Archive"), Some(3)).unwrap();
    assert!(f.store.unsettled(f.account).unwrap().is_empty());
    f.store.undo(&moved).unwrap();
    let back = &f.store.unsettled(f.account).unwrap()[0];
    assert_eq!((back.server_folder, back.uid, back.folder), (f.id("Archive"), 3, f.id("INBOX")));
}

#[test]
fn flags_from_the_server_keep_what_is_still_on_its_way() {
    let f = fixture("flags");
    let id = f.arrive("INBOX", 1, "Message-ID: <a>");
    let inbox = f.id("INBOX");
    f.store.change(&[id], Change::Add(Flags::STARRED)).unwrap();
    f.store.sync_flags(inbox, &[(1, Flags::SEEN)], Flags(u32::MAX)).unwrap();
    assert_eq!(f.store.message(id).unwrap().unwrap().flags, Flags::SEEN.with(Flags::STARRED));
    f.store.settle_flags(id, Flags::SEEN.with(Flags::STARRED)).unwrap();
    f.store.sync_flags(inbox, &[(1, Flags::default())], Flags(u32::MAX)).unwrap();
    assert_eq!(f.store.message(id).unwrap().unwrap().flags, Flags::default(), "another client took both away");
}

#[test]
fn a_moved_message_without_a_number_is_found_by_its_id() {
    let f = fixture("adopt");
    let id = f.arrive("INBOX", 1, "Message-ID: <a>\r\nSubject: x");
    f.store.set_body(id, &Body { html: None, text: "Treść".into() }).unwrap();
    f.store.change(&[id], Change::Move(f.id("Archive"))).unwrap();
    f.store.settle_move(id, f.id("Archive"), None).unwrap();
    assert!(f.store.unsettled(f.account).unwrap().is_empty(), "nothing to do until the number is known");
    assert_eq!(f.arrive("Archive", 50, "Message-ID: <a>\r\nSubject: x"), id);
    assert_eq!(f.store.place(id).unwrap(), Some((f.id("Archive"), 50)));
    // The folder numbered anew: the same rows, new numbers, and the ones that are gone go.
    let lost = f.arrive("Archive", 51, "Message-ID: <b>");
    f.store.forget_uids(f.id("Archive")).unwrap();
    assert_eq!(f.arrive("Archive", 1, "Message-ID: <a>\r\nSubject: x"), id);
    f.store.drop_lost(f.id("Archive")).unwrap();
    assert!(f.store.message(lost).unwrap().is_none());
    assert_eq!(f.store.body(id).unwrap().unwrap().text, "Treść");
}

#[test]
fn gmails_second_copy_shows_once_and_follows_the_first() {
    let f = fixture("gmail");
    let found = |path: &str, role| Found { path: path.into(), delimiter: Some('/'), role, selectable: true };
    f.store.sync_folders(f.account, &[found("INBOX", Some(Role::Inbox)), found("[Gmail]/All Mail", Some(Role::All))]).unwrap();
    let inbox = f.arrive("INBOX", 1, "Message-ID: <a>\r\nFrom: jan@example.com");
    let all = f.arrive("[Gmail]/All Mail", 9, "Message-ID: <a>\r\nFrom: jan@example.com");
    f.store.set_body(inbox, &Body { html: None, text: "raz".into() }).unwrap();
    assert!(f.store.bodiless(f.id("[Gmail]/All Mail"), 100, 100).unwrap().is_empty(), "the text is taken over, not fetched");
    assert_eq!(f.store.body(all).unwrap().unwrap().text, "raz");
    f.store.change(&[inbox], Change::Add(Flags::SEEN)).unwrap();
    assert!(f.store.message(all).unwrap().unwrap().flags.has(Flags::SEEN));
    let list = f.inbox();
    assert_eq!((list[0].count, f.store.conversation(list[0].thread, &Place::Role(Role::Inbox)).unwrap()[0].id), (1, inbox));
    // Archiving moves it onto the number All Mail already has.
    f.store.change(&[inbox], Change::Move(f.id("[Gmail]/All Mail"))).unwrap();
    f.store.settle_move(inbox, f.id("[Gmail]/All Mail"), Some(9)).unwrap();
    assert!(f.store.message(all).unwrap().is_none() && f.store.message(inbox).unwrap().is_some());
}

#[test]
fn search_finds_words_without_their_accents_and_narrows_by_operators() {
    let f = fixture("search");
    let id = f.arrive("INBOX", 1, "Message-ID: <a>\r\nFrom: Łukasz Żak <lukasz@example.com>\r\nSubject: Zamówienie nr 5");
    f.arrive("INBOX", 2, "Message-ID: <b>\r\nFrom: Ola <ola@example.com>\r\nSubject: Obiad");
    f.store.set_body(id, &Body { html: None, text: "Przesyłka wyruszyła z magazynu.".into() }).unwrap();
    let find = |query: &str| f.list(Place::Search { query: query.into(), scope: Scope::default() }, Filter::default()).into_iter().map(|line| line.subject).collect::<Vec<_>>();
    for query in ["zamow", "ŻAK", "przesylka magazyn", "from:lukasz", "od:Łukasz temat:zamówienie", "\"nr 5\"", "is:unread wyruszyla"] {
        assert_eq!(find(query), ["Zamówienie nr 5"], "{query}");
    }
    for query in ["obiad magazyn", "", "\"", "is:starred zamow", "*", "a OR b", "NEAR("] {
        assert!(find(query).is_empty(), "{query}");
    }
    assert_eq!(find("example.com").len(), 2);
    f.store.change(&[id], Change::Move(f.id("Trash"))).unwrap();
    assert!(find("zamow").is_empty(), "the trash is not searched");
    f.store.delete_rows(&[id]).unwrap();
    assert!(find("lukasz").is_empty());
}

#[test]
fn the_unread_filter_keeps_the_open_conversation() {
    let f = fixture("filter");
    let a = f.arrive("INBOX", 1, "Message-ID: <a>\r\nSubject: a");
    f.arrive("INBOX", 2, "Message-ID: <b>\r\nSubject: b");
    let thread = f.store.message(a).unwrap().unwrap().thread;
    f.store.change(&[a], Change::Add(Flags::SEEN)).unwrap();
    let listing = Listing { filter: Filter { unread: true, ..Filter::default() }, ..Listing::of(Place::Role(Role::Inbox)) };
    let list = |keep| f.store.list(&listing, keep, &HashSet::new(), 100).unwrap().len();
    assert_eq!((list(None), list(Some(thread))), (1, 2));
}

#[test]
fn the_trash_shows_its_own_part_of_a_conversation() {
    let f = fixture("trash");
    let a = f.arrive("INBOX", 1, "Message-ID: <a>\r\nSubject: a");
    f.arrive("INBOX", 2, "Message-ID: <b>\r\nIn-Reply-To: <a>\r\nSubject: a");
    let thread = f.store.message(a).unwrap().unwrap().thread;
    f.store.change(&[a], Change::Move(f.id("Trash"))).unwrap();
    let ids = |place: Place| f.store.conversation(thread, &place).unwrap().into_iter().map(|message| message.message_id).collect::<Vec<_>>();
    assert_eq!(ids(Place::Role(Role::Inbox)), ["b"]);
    assert_eq!(ids(Place::Role(Role::Trash)), ["a"]);
    assert_eq!(f.inbox()[0].count, 1);
}

#[test]
fn people_complete_by_name_and_address_with_the_ones_written_to_first() {
    let f = fixture("people");
    f.arrive("INBOX", 1, "Message-ID: <a>\r\nFrom: Łucja Nowak <lucja@example.com>");
    f.arrive("INBOX", 2, "Message-ID: <b>\r\nFrom: Sklep <noreply@example.com>");
    f.arrive("Sent", 1, "Message-ID: <c>\r\nFrom: me@example.com\r\nTo: Lucjan <lucjan@example.org>, me@example.com");
    let find = |typed: &str| f.store.contacts(typed, 10).unwrap().into_iter().map(|contact| contact.address.email).collect::<Vec<_>>();
    assert_eq!(find("luc"), ["lucjan@example.org", "lucja@example.com"]);
    assert_eq!(find("Nowak"), ["lucja@example.com"]);
    assert_eq!(find("example.org"), ["lucjan@example.org"]);
    assert!(find("noreply").is_empty() && find("me@").is_empty());
    assert!(f.store.knows("lucjan@example.org").unwrap() && !f.store.knows("lucja@example.com").unwrap());
}

#[test]
fn folders_read_as_people_name_them_and_count_what_is_older() {
    let f = fixture("folders");
    let folders = f.store.folders().unwrap();
    assert_eq!(folders.iter().map(|folder| folder.name.as_str()).collect::<Vec<_>>(), ["INBOX", "Drafts", "Sent", "Archive", "Trash", "Ważne"]);
    assert_eq!(folders[5].parents, ["Praca"]);
    f.arrive("INBOX", 100, "Message-ID: <a>");
    let state = FolderState { uid_validity: 1, uid_next: 101, messages: 50, unseen: 8, low: 100, high: 100, ..FolderState::default() };
    f.store.set_folder_state(f.id("INBOX"), &state).unwrap();
    assert_eq!(f.store.folder_state(f.id("INBOX")).unwrap(), state);
    assert_eq!(f.store.folders().unwrap()[0].unread, 8);
    f.store.rename_folder(f.account, "Praca", "Dom", Some('/')).unwrap();
    assert_eq!(f.store.folders().unwrap()[5].parents, ["Dom"]);
}

#[test]
fn folders_stand_where_the_user_put_them() {
    let f = fixture("placed");
    f.store.remove_folder(f.id("Praca/Wa&AXw-ne")).unwrap();
    let make = |path: &str| f.store.make_folder(f.account, path, Some('/'), None).unwrap();
    let [auto, dom, praca, a, b] = ["Auto", "Dom", "Praca", "Praca/A", "Praca/B"].map(make);
    let own = || f.store.folders().unwrap().into_iter().filter(|folder| folder.role.is_none()).map(|folder| folder.name).collect::<Vec<_>>();
    assert_eq!(own(), ["Auto", "Dom", "Praca", "A", "B"]);
    f.store.order_folders(&[praca, auto, dom]).unwrap();
    f.store.order_folders(&[b, a]).unwrap();
    assert_eq!(own(), ["Praca", "B", "A", "Auto", "Dom"]);
    // A new one stands behind them, one with another name where it was.
    make("Biuro");
    f.store.rename_folder(f.account, "Praca", "Zlecenia", Some('/')).unwrap();
    assert_eq!(own(), ["Zlecenia", "B", "A", "Auto", "Dom", "Biuro"]);
    f.store.forget_position(auto).unwrap();
    assert_eq!(own(), ["Zlecenia", "B", "A", "Dom", "Auto", "Biuro"]);
}

#[test]
fn what_is_in_a_folder_comes_right_after_it() {
    let f = fixture("nested");
    for path in ["Archive/2025", "Archive/2024", "INBOX/Projekt", "Praca", "Auto"] {
        f.store.make_folder(f.account, path, Some('/'), None).unwrap();
    }
    let folders = f.store.folders().unwrap();
    assert_eq!(folders.iter().map(|folder| folder.name.as_str()).collect::<Vec<_>>(), ["INBOX", "Projekt", "Drafts", "Sent", "Archive", "2024", "2025", "Trash", "Auto", "Praca", "Ważne"]);
    assert_eq!((folders[1].parent, &folders[1].parents), (Some(folders[0].id), &vec!["INBOX".to_string()]));
    assert_eq!((folders[5].parent, folders[10].parent, folders[8].parent), (Some(folders[4].id), Some(folders[9].id), None));
    assert_eq!(folders.iter().filter(|folder| !folder.nests).map(|folder| folder.name.as_str()).collect::<Vec<_>>(), ["Drafts", "Sent", "Trash"]);
}

#[test]
fn a_server_that_keeps_everything_in_the_inbox_says_nothing_by_it() {
    let f = fixture("rooted");
    let found = |path: &str, role| Found { path: path.into(), delimiter: Some('.'), role, selectable: true };
    let all = [found("INBOX", Some(Role::Inbox)), found("INBOX.Sent", Some(Role::Sent)), found("INBOX.Praca", None), found("INBOX.Praca.Stare", None), found("INBOX.Auto", None)];
    f.store.sync_folders(f.account, &all).unwrap();
    let folders = f.store.folders().unwrap();
    assert_eq!(folders.iter().map(|folder| (folder.name.as_str(), folder.parents.len())).collect::<Vec<_>>(), [("INBOX", 0), ("Sent", 0), ("Auto", 0), ("Praca", 0), ("Stare", 1)]);
    assert_eq!((folders[4].parent, folders[3].parent), (Some(folders[3].id), None));
    assert!(!folders[0].nests && folders[2].nests);
    // Gmail keeps its own ones under a name nobody asked for.
    let gmail = Account { email: "me@gmail.example".into(), ..Account::default() };
    let gmail = f.store.add_account(&gmail).unwrap();
    let found = |path: &str, role| Found { path: path.into(), delimiter: Some('/'), role, selectable: true };
    f.store.sync_folders(gmail, &[found("INBOX", Some(Role::Inbox)), found("[Gmail]/Kosz", Some(Role::Trash)), found("Rachunki", None)]).unwrap();
    let names = f.store.folders().unwrap().into_iter().filter(|folder| folder.account == gmail).map(|folder| (folder.name, folder.parents.len())).collect::<Vec<_>>();
    assert_eq!(names, [("INBOX".to_string(), 0), ("Kosz".into(), 0), ("Rachunki".into(), 0)]);
}

#[test]
fn a_draft_lives_in_its_folder_and_goes_out_once() {
    let f = fixture("drafts");
    let raw = |text: &str| format!("Message-ID: <{text}@x>\r\nFrom: me@example.com\r\nTo: jan@example.com\r\nSubject: Szkic\r\n\r\n{text}").into_bytes();
    let mut draft = Draft { account: f.account, text: "raz".into(), ..Draft::default() };
    f.store.save_draft(&mut draft).unwrap();
    let first = f.store.show_draft(draft.id, Some((f.id("Drafts"), raw("raz")))).unwrap().unwrap();
    assert_eq!(f.store.uploads(f.account, 0).unwrap().len(), 1);
    f.store.uploaded(first, f.id("Drafts"), Flags::DRAFT.with(Flags::SEEN), Some(5)).unwrap();
    // The next version takes the place of the first, which goes from the server too.
    let second = f.store.show_draft(draft.id, Some((f.id("Drafts"), raw("dwa")))).unwrap().unwrap();
    let list = f.list(Place::Role(Role::Drafts), Filter::default());
    assert_eq!((list.len(), list[0].snippet.as_str(), list[0].draft, list[0].outgoing), (1, "dwa", true, true));
    assert!(f.store.unsettled(f.account).unwrap().iter().any(|row| row.id == first && row.deleted));
    assert_eq!(f.store.draft_of(second).unwrap().unwrap().draft.text, "raz");
    f.store.set_draft_state(draft.id, DraftState::Queued(100), None).unwrap();
    assert_eq!((f.store.next_due().unwrap(), f.store.take_due(99).unwrap()), (Some(100), None));
    assert_eq!(f.store.take_due(100).unwrap().map(|draft| draft.id), Some(draft.id));
    assert_eq!(f.store.take_due(100).unwrap(), None);
    assert!(!f.store.cancel_send(draft.id).unwrap(), "it is on its way");
    let refusal = Error::Refused("nie".into());
    f.store.set_draft_state(draft.id, DraftState::Failed, Some(&refusal)).unwrap();
    let failed = &f.store.outbox().unwrap()[0];
    assert_eq!((failed.state, failed.error.as_ref()), (DraftState::Failed, Some(&refusal)));
    // This version is just on its way to the server when the message leaves: what the server gets is deleted there.
    assert!(f.store.ask_first(second).unwrap());
    f.store.remove_draft(draft.id).unwrap();
    assert!(f.list(Place::Role(Role::Drafts), Filter::default()).is_empty() && f.store.outbox().unwrap().is_empty());
    assert!(f.store.uploads(f.account, 0).unwrap().iter().any(|upload| upload.message == second && upload.deleted));
    f.store.uploaded(second, f.id("Drafts"), Flags::DRAFT.with(Flags::SEEN), Some(6)).unwrap();
    assert!(f.store.unsettled(f.account).unwrap().iter().any(|row| row.uid == 6 && row.deleted));
}

#[test]
fn a_draft_is_the_same_through_all_its_versions() {
    let f = fixture("versions");
    let raw = |name: &str| format!("Message-ID: <{name}@x>\r\nFrom: me@example.com\r\nTo: jan@example.com\r\nSubject: Szkic\r\n\r\n{name}").into_bytes();
    let mut draft = Draft { account: f.account, text: "raz".into(), ..Draft::default() };
    f.store.save_draft(&mut draft).unwrap();
    let first = f.store.show_draft(draft.id, Some((f.id("Drafts"), raw("raz")))).unwrap().unwrap();
    f.store.uploaded(first, f.id("Drafts"), Flags::DRAFT.with(Flags::SEEN), Some(5)).unwrap();
    f.store.change(&[first], Change::Flag(Some(Color::Green))).unwrap();
    f.store.change(&[first], Change::Remind(Some(500))).unwrap();
    let before = f.store.message(first).unwrap().unwrap();
    let second = f.store.show_draft(draft.id, Some((f.id("Drafts"), raw("dwa")))).unwrap().unwrap();
    let after = f.store.message(second).unwrap().unwrap();
    assert_eq!((after.thread, after.flags.color(), after.remind), (before.thread, Some(Color::Green), Some(500)));
    // The server gives it back under its number, and it is still that one.
    f.store.uploaded(second, f.id("Drafts"), after.flags, Some(6)).unwrap();
    let third = f.store.show_draft(draft.id, Some((f.id("Drafts"), raw("trzy")))).unwrap().unwrap();
    assert_eq!(f.store.message(third).unwrap().unwrap().thread, before.thread);
    // Another message is another conversation.
    let mut other = Draft { account: f.account, text: "inny".into(), ..Draft::default() };
    f.store.save_draft(&mut other).unwrap();
    let other = f.store.show_draft(other.id, Some((f.id("Drafts"), raw("inny")))).unwrap().unwrap();
    assert_ne!(f.store.message(other).unwrap().unwrap().thread, before.thread);
}

#[test]
fn an_account_leaves_with_everything_it_had() {
    let f = fixture("remove");
    let id = f.arrive("INBOX", 1, "Message-ID: <a>\r\nSubject: tajne");
    assert!(f.store.add_account(&Account { email: "ME@example.com".into(), ..Account::default() }).is_err());
    f.store.remove_account(f.account).unwrap();
    assert!(f.store.accounts().unwrap().is_empty() && f.store.folders().unwrap().is_empty() && f.store.message(id).unwrap().is_none());
    assert!(f.list(Place::Search { query: "tajne".into(), scope: Scope::default() }, Filter::default()).is_empty());
}

#[test]
fn a_folder_made_here_waits_for_the_server_and_one_that_is_gone_gives_its_mail_back() {
    let f = fixture("make");
    let id = f.arrive("INBOX", 1, "Message-ID: <a>");
    let new = f.store.make_folder(f.account, "Nowy", Some('/'), None).unwrap();
    f.store.change(&[id], Change::Move(new)).unwrap();
    assert_eq!(f.store.pending_folders(f.account).unwrap(), [(new, "Nowy".to_string())]);
    let found = |path: &str, role| Found { path: path.into(), delimiter: Some('/'), role, selectable: true };
    f.store.sync_folders(f.account, &[found("INBOX", Some(Role::Inbox))]).unwrap();
    assert_eq!(f.store.spot(new).unwrap(), Some(("Nowy".to_string(), None)), "a listing from before it was made does not drop it");
    f.store.sync_folders(f.account, &[found("INBOX", Some(Role::Inbox)), found("Nowy", None)]).unwrap();
    assert!(f.store.pending_folders(f.account).unwrap().is_empty());
    f.store.sync_folders(f.account, &[found("INBOX", Some(Role::Inbox))]).unwrap();
    assert_eq!(f.store.message(id).unwrap().unwrap().folder, f.id("INBOX"));
}

#[test]
fn a_draft_a_crash_left_comes_back_and_one_deleted_elsewhere_does_not() {
    let f = fixture("recover");
    let mut lost = Draft { account: f.account, text: "raz".into(), ..Draft::default() };
    f.store.save_draft(&mut lost).unwrap();
    let mut deleted = Draft { account: f.account, text: "dwa".into(), ..Draft::default() };
    f.store.save_draft(&mut deleted).unwrap();
    let message = f.store.show_draft(deleted.id, Some((f.id("Drafts"), b"Message-ID: <d>\r\n\r\ndwa".to_vec()))).unwrap().unwrap();
    f.store.uploaded(message, f.id("Drafts"), Flags::DRAFT, Some(3)).unwrap();
    f.store.vanish(f.id("Drafts"), &[3]).unwrap();
    assert_eq!(f.store.recover_drafts().unwrap(), std::slice::from_ref(&lost));
    assert!(f.store.draft(deleted.id).unwrap().is_none());
    // One taken back from the outbox has no line among the drafts for a moment, though it had one before.
    f.store.show_draft(lost.id, Some((f.id("Drafts"), b"Message-ID: <e>\r\n\r\nraz".to_vec()))).unwrap();
    f.store.show_draft(lost.id, None).unwrap();
    f.store.set_draft_state(lost.id, DraftState::Queued(100), None).unwrap();
    assert!(f.store.cancel_send(lost.id).unwrap());
    assert_eq!(f.store.recover_drafts().unwrap(), [lost]);
}

impl Fixture {
    fn subjects(&self, listing: &Listing) -> Vec<String> {
        self.store.list(listing, None, &HashSet::new(), 100).unwrap().into_iter().map(|line| line.subject).collect()
    }

    fn flags(&self, id: MessageId) -> Flags {
        self.store.message(id).unwrap().unwrap().flags
    }
}

fn fits(all: bool, list: &[(What, Test, &str)]) -> Conditions {
    Conditions { all, list: list.iter().map(|(what, test, value)| Condition::new(*what, *test, *value)).collect() }
}

#[test]
fn a_flag_has_a_colour_and_a_server_that_does_not_keep_it_does_not_take_it_away() {
    let f = fixture("colours");
    let [a, b, c] = [1, 2, 3].map(|n| f.arrive("INBOX", n, &format!("Message-ID: <{n}>\r\nSubject: {n}")));
    f.store.change(&[a], Change::Flag(Some(Color::Blue))).unwrap();
    f.store.change(&[b], Change::Flag(Some(Color::Red))).unwrap();
    f.store.change(&[c], Change::Flag(Some(Color::Blue))).unwrap();
    let undo = f.store.change(&[c], Change::Flag(None)).unwrap();
    let flagged = |color| f.subjects(&Listing::of(Place::Flagged(color)));
    assert_eq!((flagged(None), flagged(Some(Color::Blue)), flagged(Some(Color::Red))), (vec!["2".into(), "1".into()], vec!["1".into()], vec!["2".into()]));
    assert_eq!(f.store.colors().unwrap(), [(Color::Red, 1), (Color::Blue, 1)]);
    f.store.undo(&undo).unwrap();
    assert_eq!(f.flags(c).color(), Some(Color::Blue));
    assert_eq!(f.inbox().iter().map(|line| line.color).collect::<Vec<_>>(), [Some(Color::Blue), Some(Color::Red), Some(Color::Blue)]);
    // The server took the star and has no room for the colour.
    f.store.settle_flags(a, f.flags(a)).unwrap();
    f.store.sync_flags(f.id("INBOX"), &[(1, Flags::STARRED.with(Flags::SEEN))], Flags::kept(|_| false)).unwrap();
    assert_eq!((f.flags(a).color(), f.flags(a).has(Flags::SEEN)), (Some(Color::Blue), true));
    assert!(f.store.unsettled(f.account).unwrap().iter().all(|row| row.id != a));
}

#[test]
fn vips_have_a_mailbox_and_the_blocked_are_marked() {
    let f = fixture("senders");
    f.arrive("INBOX", 1, "Message-ID: <a>\r\nFrom: Anna Nowak <Anna@Example.com>\r\nSubject: a");
    f.arrive("INBOX", 2, "Message-ID: <b>\r\nFrom: Sklep <sklep@example.com>\r\nSubject: b");
    f.arrive("Archive", 3, "Message-ID: <c>\r\nFrom: anna@example.com\r\nSubject: c");
    let anna = Address::new("Anna Nowak", "anna@example.com");
    f.store.mark_sender(&anna, Mark::Vip(true)).unwrap();
    f.store.mark_sender(&Address::new("", "SKLEP@example.com"), Mark::Blocked(true)).unwrap();
    assert_eq!(f.subjects(&Listing::of(Place::Vip(None))), ["a"]);
    assert_eq!(f.subjects(&Listing::of(Place::Vip(Some("ANNA@example.com".into())))), ["a"]);
    assert_eq!(f.inbox().iter().map(|line| (line.vip, line.blocked)).collect::<Vec<_>>(), [(false, true), (true, false)]);
    assert_eq!((f.store.count_unread(&Place::Vip(None)).unwrap(), f.store.senders().unwrap().len()), (1, 2));
    // Nobody is both.
    f.store.mark_sender(&anna, Mark::Blocked(true)).unwrap();
    let sender = f.store.sender("anna@example.com").unwrap();
    assert_eq!((sender.vip, sender.blocked, sender.address.name.as_str()), (false, true, "Anna Nowak"));
    // The address book completes and is told apart.
    let (ewa, sklep) = (Address::new("Ewa Lis", "ewa@example.com"), Address::new("Sklep za rogiem", "sklep@example.com"));
    f.store.set_known(&[ewa.clone(), sklep.clone()], &[("Zakupy".into(), vec![Address::new("", "Sklep@Example.com")])]).unwrap();
    assert!(f.store.sender("ewa@example.com").unwrap().known && f.store.contacts("ewa", 5).unwrap().len() == 1);
    let fitting = |what: What, value: &str| f.store.fitting(&[1, 2, 3], &Conditions { all: true, list: vec![Condition::new(what, what.tests()[0], value)] }).unwrap();
    assert_eq!((fitting(What::Known, ""), fitting(What::Group, "Zakupy"), fitting(What::Group, "zakupy")), (vec![2], vec![2], vec![]));
    // Without it only those are left who are in the mail.
    f.store.set_known(&[], &[]).unwrap();
    assert!(!f.store.sender("ewa@example.com").unwrap().known && f.store.contacts("ewa", 5).unwrap().is_empty());
    assert!(fitting(What::Group, "Zakupy").is_empty() && f.store.contacts("sklep", 5).unwrap().len() == 1);
    f.store.forget_contact("SKLEP@example.com").unwrap();
    assert!(f.store.contacts("sklep", 5).unwrap().is_empty());
}

#[test]
fn a_smart_mailbox_lists_what_fits_all_or_any_of_its_conditions() {
    let f = fixture("smart");
    let a = f.arrive("INBOX", 1, "Message-ID: <a>\r\nFrom: Anna <anna@example.com>\r\nTo: Me <me@example.com>\r\nSubject: Faktura 7\r\nX-Priority: 1");
    f.arrive("INBOX", 2, "Message-ID: <b>\r\nFrom: Jan <jan@example.org>\r\nTo: inni@example.com\r\nSubject: Obiad");
    let sent = f.arrive("Sent", 3, "Message-ID: <c>\r\nFrom: me@example.com\r\nTo: Anna <anna@example.com>\r\nSubject: Re: Faktura 8");
    f.store.set_body(a, &Body { html: None, text: "Do zapłaty 100 zł".into() }).unwrap();
    f.store.set_files(a, &[Attachment { name: "Faktura.PDF".into(), mime: "application/pdf".into(), ..Attachment::default() }]).unwrap();
    f.store.set_headers(a, "X-Mailer: Outlook\nSubject: Faktura 7").unwrap();
    f.store.viewed(&[a], crate::oauth::now()).unwrap();
    let asked = |all: bool, list: &[(What, Test, &str)], sent: bool| {
        let mut smart = Smart { name: "x".into(), conditions: fits(all, list), sent, ..Smart::default() };
        f.store.save_smart(&mut smart).unwrap();
        let found = f.subjects(&Listing::of(Place::Smart(smart.id)));
        f.store.remove_smart(smart.id).unwrap();
        found
    };
    use {Test::*, What::*};
    for list in [
        &[(From, Contains, "ANNA")][..],
        &[(Subject, Begins, "faktura")],
        &[(Subject, Ends, "7")],
        &[(From, IsNot, "jan@example.org"), (Subject, Lacks, "obiad")],
        &[(Content, Contains, "zaplaty")],
        &[(Message, Contains, "od:anna temat:faktura")],
        &[(Message, Contains, "faktura OR obiad"), (Message, Lacks, "obiad")],
        &[(Header, Contains, "x-mailer: outlook")],
        &[(FileName, Contains, "faktura")],
        &[(FileKind, Is, "pdf")],
        &[(Attachments, Yes, "")],
        &[(Priority, Is, "high")],
        &[(Viewed, Within, "1")],
        &[(Recipient, Is, "me@example.com")],
        &[(FullName, Yes, "")],
        &[(Size, Below, "1"), (Subject, Contains, "faktura")],
    ] {
        assert_eq!(asked(true, list, false), ["Faktura 7"], "{list:?}");
    }
    assert_eq!(asked(false, &[(Subject, Contains, "faktura"), (Subject, Contains, "obiad")], false), ["Obiad", "Faktura 7"]);
    assert_eq!(asked(true, &[(Subject, Contains, "faktura")], true), ["Re: Faktura 8", "Faktura 7"]);
    assert!(asked(true, &[(Subject, Contains, "")], false).is_empty(), "a condition without an answer asks nothing");
    let folder = f.id("Sent").to_string();
    assert_eq!(asked(true, &[(Folder, Is, &folder)], true), ["Re: Faktura 8"]);
    assert_eq!(f.store.fitting(&[a, sent], &fits(true, &[(From, Contains, "anna")])).unwrap(), [a]);
}

#[test]
fn rules_and_smart_mailboxes_keep_their_order() {
    let f = fixture("order");
    let rule = |name: &str| {
        let mut rule = Rule { name: name.into(), conditions: fits(true, &[(What::Every, Test::Yes, "")]), actions: vec![crate::condition::Action::Read], ..Rule::default() };
        f.store.save_rule(&mut rule).unwrap();
        rule
    };
    let (one, mut two) = (rule("raz"), rule("dwa"));
    f.store.order_rules(&[two.id, one.id]).unwrap();
    two.name = "Dwa".into();
    f.store.save_rule(&mut two).unwrap();
    assert_eq!(f.store.rules().unwrap(), [two.clone(), one.clone()]);
    f.store.remove_rule(two.id).unwrap();
    assert_eq!(f.store.rules().unwrap(), [one]);
}

#[test]
fn a_list_is_filtered_sorted_and_split_into_messages() {
    let f = fixture("lists");
    let arrive = |uid: u32, size: u64, header: &str| {
        let message = Arrived { size, ..arrived(uid, header) };
        f.store.arrive(f.account, f.id("INBOX"), &[message]).unwrap()[0].0
    };
    let a = arrive(1, 300, "Message-ID: <a>\r\nFrom: Zofia <z@example.com>\r\nTo: me@example.com\r\nSubject: Beta");
    let b = arrive(2, 100, "Message-ID: <b>\r\nFrom: Ćma <c@example.com>\r\nTo: x@example.com\r\nCc: me@example.com\r\nSubject: Re: alfa");
    let c = arrive(3, 200, "Message-ID: <c>\r\nIn-Reply-To: <a>\r\nFrom: Dawid <d@example.com>\r\nTo: x@example.com\r\nSubject: Re: Beta");
    f.store.change(&[a, c], Change::Add(Flags::SEEN)).unwrap();
    f.store.change(&[b], Change::Flag(Some(Color::Gray))).unwrap();
    let inbox = Listing::of(Place::Role(Role::Inbox));
    let filtered = |filter: Filter| f.subjects(&Listing { filter, ..inbox.clone() });
    assert_eq!(filtered(Filter { unread: true, ..Filter::default() }), ["Re: alfa"]);
    assert_eq!(filtered(Filter { flagged: true, ..Filter::default() }), ["Re: alfa"]);
    assert_eq!(filtered(Filter { to_me: true, ..Filter::default() }), ["Re: Beta"]);
    assert_eq!(filtered(Filter { cc_me: true, ..Filter::default() }), ["Re: alfa"]);
    assert_eq!(filtered(Filter { to_me: true, cc_me: true, ..Filter::default() }).len(), 2);
    assert!(filtered(Filter { attachments: true, ..Filter::default() }).is_empty() && filtered(Filter { accounts: vec![99], ..Filter::default() }).is_empty());
    assert_eq!(filtered(Filter { accounts: vec![f.account], ..Filter::default() }).len(), 2);
    let sorted = |sort, ascending| f.subjects(&Listing { sort, ascending, single: true, ..inbox.clone() });
    assert_eq!(sorted(Sort::Date, false), ["Re: Beta", "Re: alfa", "Beta"]);
    assert_eq!(sorted(Sort::Date, true), ["Beta", "Re: alfa", "Re: Beta"]);
    assert_eq!(sorted(Sort::From, true), ["Re: alfa", "Re: Beta", "Beta"]);
    assert_eq!(sorted(Sort::Subject, true), ["Re: alfa", "Re: Beta", "Beta"]);
    assert_eq!(sorted(Sort::Size, false), ["Beta", "Re: Beta", "Re: alfa"]);
    assert_eq!(sorted(Sort::Flag, false)[0], "Re: alfa");
    assert_eq!(sorted(Sort::Unread, false)[0], "Re: alfa");
    for sort in Sort::ALL {
        assert_eq!((sorted(sort, true).len(), sorted(sort, false).len()), (3, 3), "{sort:?}");
    }
    let lines = f.store.list(&Listing { single: true, ..inbox.clone() }, None, &HashSet::new(), 100).unwrap();
    assert_eq!(lines.iter().map(|line| (line.key(), line.messages.clone(), line.people.len())).collect::<Vec<_>>(), [(-c, vec![c], 1), (-b, vec![b], 1), (-a, vec![a], 1)]);
}

#[test]
fn a_list_of_several_mailboxes_is_sorted_by_what_they_are_called() {
    let f = fixture("by-mailbox");
    for (n, folder) in ["Praca/Wa&AXw-ne", "Archive", "INBOX", "Sent"].into_iter().enumerate() {
        f.arrive(folder, n as u32 + 1, &format!("Message-ID: <{n}>\r\nSubject: {folder}"));
    }
    let place = Place::Several(["Praca/Wa&AXw-ne", "Archive", "INBOX", "Sent"].map(|path| f.id(path)).to_vec());
    let sorted = |ascending| f.subjects(&Listing { sort: Sort::Mailbox, ascending, single: true, ..Listing::of(place.clone()) });
    assert_eq!(sorted(true), ["Archive", "INBOX", "Sent", "Praca/Wa&AXw-ne"]);
    assert_eq!(sorted(false), ["Praca/Wa&AXw-ne", "Sent", "INBOX", "Archive"]);
}

#[test]
fn a_reminder_brings_a_message_back_to_the_top_from_wherever_it_is() {
    let f = fixture("reminders");
    let old = f.arrive("INBOX", 1, "Message-ID: <a>\r\nSubject: stare");
    let filed = f.arrive("INBOX", 2, "Message-ID: <b>\r\nSubject: odlozone");
    f.arrive("INBOX", 3, "Message-ID: <c>\r\nSubject: nowe");
    f.store.change(&[filed], Change::Move(f.id("Archive"))).unwrap();
    f.store.change(&[old], Change::Remind(Some(1_900_000_000))).unwrap();
    f.store.change(&[filed], Change::Remind(Some(1_900_000_100))).unwrap();
    assert_eq!((f.store.next_reminder().unwrap(), f.store.reminders().unwrap()), (Some(1_900_000_000), 2));
    assert_eq!(f.subjects(&Listing::of(Place::Reminders)), ["odlozone", "stare"]);
    assert!(f.store.remind_due(1_899_999_999).unwrap().is_empty());
    assert_eq!(f.store.remind_due(1_900_000_000).unwrap(), [old]);
    assert_eq!(f.store.remind_due(1_900_000_100).unwrap(), [filed]);
    assert_eq!(
        f.inbox().iter().map(|line| (line.subject.as_str(), line.raised.map(|(_, why)| why))).collect::<Vec<_>>(),
        [("odlozone", Some(Raise::Reminder)), ("stare", Some(Raise::Reminder)), ("nowe", None)]
    );
    let undo = f.store.change(&[old], Change::Lower).unwrap();
    assert_eq!(f.inbox().iter().map(|line| line.subject.as_str()).collect::<Vec<_>>(), ["odlozone", "nowe", "stare"]);
    f.store.undo(&undo).unwrap();
    assert_eq!(f.inbox()[1].subject, "stare");
    assert!(f.store.next_reminder().unwrap().is_none());
}

#[test]
fn sent_mail_without_an_answer_comes_back_until_the_answer_does() {
    let f = fixture("followup");
    let raw =
        |id: &str, subject: &str| format!("Message-ID: <{id}>\r\nDate: Mon, 7 Dec 2026 10:00:00 +0100\r\nFrom: me@example.com\r\nTo: jan@example.com\r\nSubject: {subject}\r\n\r\nKiedy?").into_bytes();
    let asked = f.store.add_local(f.account, f.id("Sent"), raw("q", "Pytanie"), Flags::SEEN, 0, false).unwrap();
    let answered = f.store.add_local(f.account, f.id("Sent"), raw("w", "Inne"), Flags::SEEN, 0, false).unwrap();
    f.arrive("INBOX", 900_000, "Message-ID: <r>\r\nIn-Reply-To: <w>\r\nDate: Tue, 8 Dec 2026 10:00:00 +0100\r\nFrom: jan@example.com\r\nSubject: Re: Inne");
    let day = 1_796_634_000;
    assert_eq!(f.store.unanswered(day - 10, day + 10).unwrap(), [(asked, "Kiedy?".to_string())]);
    f.store.follow_up(&[asked], &[answered], day + 300_000).unwrap();
    assert_eq!(f.inbox()[0].raised, Some((day + 300_000, Raise::FollowUp)));
    assert!(f.store.knows("jan@example.com").unwrap(), "who was written to from here is known");
    f.arrive("INBOX", 900_001, "Message-ID: <s>\r\nIn-Reply-To: <q>\r\nDate: Wed, 9 Dec 2026 10:00:00 +0100\r\nFrom: jan@example.com\r\nSubject: Re: Pytanie");
    assert!(f.inbox().iter().all(|line| line.raised.is_none()));
}

#[test]
fn a_new_message_is_muted_with_its_conversation_and_sorted_by_its_sender() {
    let f = fixture("mute");
    let a = f.arrive("INBOX", 1, "Message-ID: <a>\r\nFrom: jan@example.com\r\nSubject: a");
    f.store.change(&[a], Change::Add(Flags::MUTED)).unwrap();
    let b = f.arrive("INBOX", 2, "Message-ID: <b>\r\nIn-Reply-To: <a>\r\nFrom: ola@example.com\r\nSubject: Re: a");
    assert!(f.flags(b).has(Flags::MUTED) && f.inbox()[0].muted);
    // Bulk mail has its category until the user says where the sender belongs.
    let shop = Address::new("", "news@shop.example");
    let news = |uid: u32| f.arrive("INBOX", uid, &format!("Message-ID: <n{uid}>\r\nFrom: news@shop.example\r\nSubject: 50% rabatu\r\nList-Unsubscribe: <https://shop.example/u>"));
    let first = news(3);
    let category = |id| f.store.message(id).unwrap().unwrap().category;
    assert_eq!(category(first), Category::Promotions);
    f.store.mark_sender(&shop, Mark::Category(Some(Category::Updates))).unwrap();
    assert_eq!((category(first), category(news(4))), (Category::Updates, Category::Updates));
    let listed = |category| f.subjects(&Listing { category: Some(category), ..Listing::of(Place::Role(Role::Inbox)) }).len();
    assert_eq!((listed(Category::Primary), listed(Category::Updates), listed(Category::Promotions)), (1, 2, 0));
    assert_eq!(f.store.categories(&Place::Role(Role::Inbox)).unwrap(), [2, 0, 2, 0]);
}

#[test]
fn an_account_that_is_off_is_not_listed_and_old_trash_is_found() {
    let f = fixture("off");
    let id = f.arrive("INBOX", 1, "Message-ID: <a>\r\nFrom: jan@example.com\r\nSubject: a");
    let now = crate::oauth::now();
    f.store.change(&[id], Change::Move(f.id("Trash"))).unwrap();
    assert!(f.store.filed_before(f.account, Role::Trash, now - 10).unwrap().is_empty());
    assert_eq!(f.store.filed_before(f.account, Role::Trash, now + 10).unwrap(), [id]);
    f.store.change(&[id], Change::Move(f.id("INBOX"))).unwrap();
    assert_eq!((f.inbox().len(), f.store.unread().unwrap()), (1, 1));
    let account = f.store.account(f.account).unwrap().unwrap();
    f.store.update_account(&Account { off: true, ..account }).unwrap();
    assert_eq!((f.inbox().len(), f.store.unread().unwrap()), (0, 0));
}

#[test]
fn rebuilding_a_folder_keeps_its_rows_and_fetches_the_rest_anew() {
    let f = fixture("rebuild");
    let a = f.arrive("INBOX", 1, "Message-ID: <a>\r\nSubject: a");
    f.store.set_body(a, &Body { html: None, text: "x".into() }).unwrap();
    f.store.rebuild(f.id("INBOX")).unwrap();
    assert!(f.store.body(a).unwrap().is_none() && f.store.place(a).unwrap().is_none());
    assert_eq!(f.store.message(a).unwrap().unwrap().body, BodyState::Missing);
    assert_eq!(f.arrive("INBOX", 1, "Message-ID: <a>\r\nSubject: a"), a);
}

#[test]
fn a_search_keeps_to_its_scope() {
    let f = fixture("scope");
    for (at, folder) in ["INBOX", "Archive", "Trash"].into_iter().enumerate() {
        f.arrive(folder, 1, &format!("Message-ID: <{at}>\r\nFrom: Jan <jan@example.com>\r\nSubject: Umowa {folder}"));
    }
    let find = |scope: Scope| {
        let mut found: Vec<String> = f.list(Place::Search { query: "umowa".into(), scope }, Filter::default()).into_iter().map(|line| line.subject).collect();
        found.sort();
        found
    };
    assert_eq!(find(Scope::default()), ["Umowa Archive", "Umowa INBOX"]);
    assert_eq!(find(Scope { trash: true, ..Scope::default() }).len(), 3);
    assert_eq!(find(Scope { inside: Some(Box::new(Place::Role(Role::Inbox))), ..Scope::default() }), ["Umowa INBOX"]);
    assert_eq!(find(Scope { inside: Some(Box::new(Place::Folder(f.id("Trash")))), ..Scope::default() }), ["Umowa Trash"]);
    assert!(find(Scope { account: Some(99), ..Scope::default() }).is_empty());
}

#[test]
fn a_line_says_how_the_user_was_addressed() {
    let f = fixture("addressed");
    let mail = |uid, id: &str, to: &str| f.arrive("INBOX", uid, &format!("Message-ID: <{id}>\r\nFrom: Jan <jan@example.com>\r\nSubject: {id}\r\n{to}"));
    mail(1, "to", "To: ME@example.com, ola@example.com");
    mail(2, "cc", "To: ola@example.com\r\nCc: Me <me@example.com>");
    mail(3, "list", "To: lista@example.com");
    let addressed: Vec<(String, Addressed)> = f.inbox().into_iter().map(|line| (line.subject, line.addressed)).collect();
    assert_eq!(addressed, [("list".to_string(), Addressed::Else), ("cc".into(), Addressed::Cc), ("to".into(), Addressed::To)]);
}

#[test]
fn mail_is_expected_where_its_like_went_before() {
    let f = fixture("usual");
    let work = "Praca/Wa&AXw-ne";
    for uid in 1..=3 {
        f.arrive(work, uid, &format!("Message-ID: <w{uid}>\r\nFrom: Szef <szef@example.com>\r\nSubject: Raport {uid}"));
    }
    let known = f.arrive("INBOX", 1, "Message-ID: <a>\r\nFrom: SZEF@example.com\r\nSubject: Nowy raport");
    let unknown = f.arrive("INBOX", 2, "Message-ID: <b>\r\nFrom: ola@example.com\r\nSubject: Obiad");
    assert_eq!(f.store.usual_folder(known).unwrap(), Some(f.id(work)));
    assert_eq!(f.store.usual_folder(unknown).unwrap(), None);
}

#[test]
fn a_window_of_its_own_lists_one_line() {
    let f = fixture("only");
    let a = f.arrive("INBOX", 1, "Message-ID: <a>\r\nSubject: a");
    f.arrive("INBOX", 2, "Message-ID: <b>\r\nReferences: <a>\r\nSubject: Re: a");
    f.arrive("INBOX", 3, "Message-ID: <c>\r\nSubject: c");
    let thread = f.store.message(a).unwrap().unwrap().thread;
    let inbox = Listing::of(Place::Role(Role::Inbox));
    assert_eq!(f.subjects(&Listing { only: Some(thread), ..inbox.clone() }), ["Re: a"]);
    assert_eq!(f.subjects(&Listing { only: Some(-a), single: true, ..inbox }), ["a"]);
}

#[test]
fn what_is_taken_back_is_only_what_the_change_did() {
    let f = fixture("only-that");
    let id = f.arrive("INBOX", 1, "Message-ID: <a>\r\nFrom: jan@example.com");
    let remind = f.store.change(&[id], Change::Remind(Some(5_000_000_000))).unwrap();
    let flag = f.store.change(&[id], Change::Flag(Some(Color::Blue))).unwrap();
    let away = f.store.change(&[id], Change::Move(f.id("Archive"))).unwrap();
    f.store.change(&[id], Change::Add(Flags::SEEN)).unwrap();
    let now = || f.store.message(id).unwrap().unwrap();
    f.store.undo(&remind).unwrap();
    assert_eq!((now().remind, now().folder, now().flags.has(Flags::SEEN), now().flags.color()), (None, f.id("Archive"), true, Some(Color::Blue)));
    // The bits of a colour go together, whatever colour came after.
    f.store.change(&[id], Change::Flag(Some(Color::Green))).unwrap();
    f.store.undo(&flag).unwrap();
    assert_eq!((now().flags, now().folder), (Flags::SEEN, f.id("Archive")));
    f.store.undo(&away).unwrap();
    assert_eq!((now().flags, now().folder), (Flags::SEEN, f.id("INBOX")));
    // Two changes made together are taken back together, to what was there before the first.
    let both = f.store.change(&[id], Change::Remove(Flags::SEEN)).unwrap().and(f.store.change(&[id], Change::Move(f.id("Archive"))).unwrap());
    f.store.undo(&both).unwrap();
    assert_eq!((now().flags, now().folder), (Flags::SEEN, f.id("INBOX")));
}
