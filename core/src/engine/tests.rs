use std::collections::HashSet;

use super::*;
use crate::condition::{Action, Condition, Conditions, Test, What};
use crate::error::Distrust;
use crate::fake::ring::{Kind as KeyKind, Wish};
use crate::fake::{EVERYTHING, Fake, Pop, Ring};
use crate::keyring::Nobody;
use crate::model::{BodyState, Color, Conversation, Listing, Scope, Seal};
use crate::provider::Server;
use crate::secrets::Memory;
use crate::smime;
use crate::store::{Opened, Standing};
use crate::x509::Cert;

/// What small servers can do: no moves, no numbers for new copies, no change counters, no push.
const LITTLE: &str = "";

struct World {
    fake: Fake,
    engine: Engine,
    news: async_channel::Receiver<Event>,
    seen: Vec<Event>,
    account: AccountId,
    home: PathBuf,
    secrets: Arc<Memory>,
}

impl Drop for World {
    fn drop(&mut self) {
        self.engine.close(Duration::ZERO);
        let _ = std::fs::remove_dir_all(&self.home);
    }
}

fn mail(id: &str, from: &str, subject: &str, text: &str) -> Vec<u8> {
    format!("Date: Mon, 7 Dec 2026 10:00:00 +0100\r\nFrom: {from}\r\nTo: me@example.com\r\nSubject: {subject}\r\nMessage-ID: <{id}@test>\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n{text}\r\n")
        .into_bytes()
}

const MIXED: &str = "From: jan@example.com\r\nSubject: Z plikiem\r\nMessage-ID: <file@test>\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=b\r\n\r\n--b\r\nContent-Type: text/html; charset=utf-8\r\n\r\n<p>W <b>załączniku</b></p>\r\n--b\r\nContent-Type: application/pdf; name=\"umowa.pdf\"\r\nContent-Disposition: attachment; filename=\"umowa.pdf\"\r\nContent-Transfer-Encoding: base64\r\n\r\nAAEC/w==\r\n--b--\r\n";

fn world(name: &str, capabilities: &str, fill: impl FnOnce(&Fake)) -> World {
    world_with(name, capabilities, Arc::new(Nobody), fill)
}

fn world_with(name: &str, capabilities: &str, keyring: Arc<dyn Keyring>, fill: impl FnOnce(&Fake)) -> World {
    let fake = Fake::start("me@example.com", "hasło", capabilities, (0, 0)).unwrap();
    fill(&fake);
    let home = std::env::temp_dir().join(format!("betterletter-engine-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    let secrets = Arc::new(Memory::default());
    let (engine, news) = Engine::open(&home, secrets.clone(), keyring, Apps::default(), Options::default()).unwrap();
    let (imap, smtp) = fake.servers();
    let account = engine.add_account(&Account { email: "me@example.com".into(), name: "Me".into(), imap, smtp, ..Account::default() }, &Kept::Password("hasło".into())).unwrap();
    World { fake, engine, news, seen: Vec::new(), account, home, secrets }
}

impl World {
    /// Waits until `done`; the engine works in threads of its own.
    fn until(&mut self, what: &str, mut done: impl FnMut(&mut World) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            while let Ok(event) = self.news.try_recv() {
                self.seen.push(event);
            }
            if done(self) {
                return;
            }
            if Instant::now() > deadline {
                let log = self.fake.state().log.iter().rev().take(25).rev().cloned().collect::<Vec<_>>().join("\n");
                panic!("no {what}; status {:?}; the server heard last:\n{log}", self.engine.status(self.account));
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn folder(&self, path: &str) -> Folder {
        self.engine.store().folders().unwrap().into_iter().find(|folder| folder.path == path).unwrap_or_else(|| panic!("no folder {path}"))
    }

    fn list(&self, path: &str) -> Vec<String> {
        self.engine.store().list(&Listing::of(Place::Folder(self.folder(path).id)), None, &HashSet::new(), 10_000).unwrap().into_iter().map(|line| line.subject).collect()
    }

    fn message(&self, path: &str, subject: &str) -> MessageId {
        let lines = self.engine.store().list(&Listing::of(Place::Folder(self.folder(path).id)), None, &HashSet::new(), 10_000).unwrap();
        lines.iter().find(|line| line.subject == subject).unwrap_or_else(|| panic!("no {subject} in {path}")).messages[0]
    }

    fn settled(&mut self) {
        self.until("rest", |w| w.engine.store().unsettled(w.account).unwrap().is_empty() && w.engine.status(w.account) == Status::Online);
    }

    fn total(&self, path: &str) -> u32 {
        self.engine.store().folders().unwrap().into_iter().find(|folder| folder.path == path).map_or(0, |folder| folder.total)
    }

    /// Waits for the inbox to have this many messages and for the engine to rest.
    fn filled(&mut self, count: u32) {
        self.until("mail", |w| w.total("INBOX") == count);
        self.settled();
    }

    fn options(&self, change: impl FnOnce(&mut Options)) {
        let mut options = self.engine.options();
        change(&mut options);
        self.engine.set_options(options);
    }

    fn announced(&self) -> Vec<String> {
        let store = self.engine.store();
        let ids = self.seen.iter().filter_map(|event| if let Event::Arrived(_, messages) = event { Some(messages.clone()) } else { None }).flatten();
        ids.filter_map(|id| store.message(id).unwrap()).map(|message| message.subject).collect()
    }
}

fn rule(list: &[(What, Test, &str)], actions: Vec<Action>) -> Rule {
    let list = list.iter().map(|(what, test, value)| Condition::new(*what, *test, *value)).collect();
    Rule { name: "x".into(), conditions: Conditions { all: true, list }, actions, ..Rule::default() }
}

#[test]
fn a_new_account_brings_its_folders_its_mail_and_the_text() {
    let mut w = world("first", EVERYTHING, |fake| {
        let mut state = fake.state();
        for n in 1..=230 {
            state.deliver("INBOX", if n > 225 { &[] } else { &["\\Seen"] }, 1_796_000_000 + n, mail(&n.to_string(), "Jan <jan@example.com>", &format!("Wiadomość {n}"), &format!("Treść numer {n}")));
        }
        state.add_folder("Praca", "");
        state.deliver("Praca", &["\\Seen"], 1, MIXED);
    });
    w.until("texts", |w| {
        let store = w.engine.store();
        let inbox = store.folders().unwrap().into_iter().find(|folder| folder.role == Some(Role::Inbox));
        inbox.is_some_and(|inbox| inbox.total == 230 && inbox.complete && store.bodiless(inbox.id, 1000, 10).unwrap().is_empty())
            && store.folders().unwrap().iter().any(|folder| folder.path == "Praca" && folder.total == 1)
    });
    assert_eq!((w.folder("INBOX").unread, w.list("INBOX").len(), w.list("INBOX")[0].as_str()), (5, 230, "Wiadomość 230"));
    let first = w.message("INBOX", "Wiadomość 1");
    assert_eq!(w.engine.store().body(first).unwrap().unwrap().text, "Treść numer 1");
    assert!(!w.seen.iter().any(|event| matches!(event, Event::Arrived(..))), "old mail is no news");
    w.until("rest", |w| w.engine.status(w.account) == Status::Online);
    // The attachment comes when it is asked for.
    w.until("the other folder's text", |w| w.engine.store().body(w.message("Praca", "Z plikiem")).unwrap().is_some());
    let message = w.message("Praca", "Z plikiem");
    let file = w.engine.store().files(message).unwrap().remove(0);
    assert_eq!((file.name.as_str(), file.size, file.path.as_ref()), ("umowa.pdf", 6, None));
    w.engine.fetch_file(file.id).unwrap();
    w.until("the file", |w| w.seen.iter().any(|event| matches!(event, Event::File(id, Ok(path)) if *id == file.id && std::fs::read(path).unwrap() == [0, 1, 2, 255])));
    w.engine.fetch_source(message).unwrap();
    w.until("the source", |w| w.seen.iter().any(|event| matches!(event, Event::Source(id, Ok(path)) if *id == message && std::fs::read(path).unwrap() == MIXED.as_bytes())));
}

/// What two clients do to the same mailbox meets in the middle, whatever the server can do.
fn both_ways(name: &str, capabilities: &str) {
    let mut w = world(name, capabilities, |fake| {
        let mut state = fake.state();
        state.add_folder("Archive", "");
        for n in ["a", "b", "c", "d", "e"] {
            state.deliver("INBOX", &[], oauth::now(), mail(n, "jan@example.com", n, n));
        }
    });
    w.until("mail", |w| w.engine.store().folders().unwrap().iter().any(|folder| folder.path == "INBOX" && folder.total == 5));
    w.settled();
    let [a, b, c, d] = ["a", "b", "c", "d"].map(|subject| w.message("INBOX", subject));

    // From here to the server.
    w.engine.change(&[a, b], Change::Add(Flags::SEEN)).unwrap();
    w.engine.change(&[a], Change::Add(Flags::STARRED)).unwrap();
    w.engine.shelve(&[b], Role::Archive).unwrap();
    let undo = w.engine.shelve(&[c], Role::Trash).unwrap();
    assert_eq!(w.list("INBOX").len(), 3, "it shows at once");
    w.until("the server's agreement", |w| {
        w.fake.state().listing("INBOX") == ["a \\Flagged \\Seen", "d", "e"] && w.fake.state().listing("Archive") == ["b \\Seen"] && w.fake.state().listing("Trash") == ["c"]
    });
    w.settled();
    w.engine.undo(&undo).unwrap();
    w.until("the undo", |w| w.fake.state().listing("INBOX").contains(&"c".to_string()) && w.fake.state().listing("Trash").is_empty());
    w.settled();
    assert_eq!(w.message("INBOX", "c"), c, "it is the same message all along");
    w.engine.change(&[d], Change::Delete).unwrap();
    w.until("the deletion", |w| w.fake.state().listing("INBOX").len() == 3);

    // From the server to here.
    let uid = w.fake.state().folder("INBOX").items.iter().find(|item| item.raw.windows(12).any(|part| part == b"Subject: e\r\n")).unwrap().uid;
    w.fake.state().flag("INBOX", uid, "\\Seen", true);
    let gone = w.fake.state().folder("INBOX").items[0].uid;
    w.fake.state().remove("INBOX", gone);
    w.fake.state().deliver("INBOX", &[], oauth::now(), mail("f", "ola@example.com", "f", "Nowa"));
    w.engine.look(&Place::Role(Role::Inbox)).unwrap();
    w.until("the news", |w| {
        let mut list = w.list("INBOX");
        list.sort();
        list == ["c", "e", "f"]
    });
    w.until("the flag", |w| w.engine.store().message(w.message("INBOX", "e")).unwrap().unwrap().flags.has(Flags::SEEN));
    w.settled();
    assert_eq!(w.folder("INBOX").unread, 2);
    w.until("the word of it", |w| w.seen.iter().any(|event| matches!(event, Event::Arrived(_, messages) if messages.len() == 1)));
}

#[test]
fn a_capable_server_and_the_app_agree() {
    both_ways("capable", EVERYTHING);
}

#[test]
fn a_simple_server_and_the_app_agree() {
    both_ways("simple", LITTLE);
}

#[test]
fn servers_between_the_two_agree_too() {
    both_ways("move", "MOVE");
    both_ways("uidplus", "UIDPLUS CONDSTORE IDLE");
    both_ways("condstore", "CONDSTORE ESEARCH MOVE");
}

#[test]
fn new_mail_comes_by_itself_and_so_does_the_end_of_an_outage() {
    let mut w = world("push", EVERYTHING, |_| {});
    w.until("a watched inbox", |w| w.fake.state().log.iter().any(|line| line == "IDLE"));
    w.settled();
    w.fake.state().deliver("INBOX", &[], oauth::now(), mail("1", "Jan <jan@example.com>", "Pilne", "Oddzwoń"));
    w.until("the message", |w| w.seen.iter().any(|event| matches!(event, Event::Arrived(..))));
    w.settled();
    // What is done offline waits for the network.
    w.fake.cut(true);
    let message = w.message("INBOX", "Pilne");
    w.engine.change(&[message], Change::Add(Flags::STARRED)).unwrap();
    w.until("the outage", |w| matches!(w.engine.status(w.account), Status::Offline(_)));
    w.fake.state().down = false;
    w.engine.refresh();
    w.until("the star", |w| w.fake.state().listing("INBOX") == ["Pilne \\Flagged"]);
    w.settled();
    // The watching connection is back as well.
    w.fake.state().deliver("INBOX", &[], oauth::now(), mail("2", "Jan <jan@example.com>", "Drugie", "Już nic"));
    w.until("the second message", |w| w.list("INBOX").len() == 2);
}

#[test]
fn an_outage_shows_by_itself_and_ends_by_itself() {
    let mut w = world("outage", EVERYTHING, |_| {});
    w.until("a watched inbox", |w| w.fake.state().log.iter().any(|line| line == "IDLE"));
    w.settled();
    w.fake.cut(true);
    w.until("the outage", |w| matches!(w.engine.status(w.account), Status::Offline(_)));
    w.fake.state().down = false;
    w.fake.state().deliver("INBOX", &[], oauth::now(), mail("1", "Jan <jan@example.com>", "Pilne", "Oddzwoń"));
    w.until("the message", |w| w.list("INBOX") == ["Pilne"]);
    w.settled();
}

#[test]
fn a_folder_numbered_anew_keeps_its_mail() {
    let mut w = world("validity", EVERYTHING, |fake| {
        for n in 1..=3 {
            fake.state().deliver("INBOX", &["\\Seen"], n, mail(&n.to_string(), "jan@example.com", &n.to_string(), "x"));
        }
    });
    w.until("texts", |w| w.engine.store().folders().unwrap().iter().any(|folder| folder.path == "INBOX" && folder.total == 3 && w.engine.store().bodiless(folder.id, 10, 10).unwrap().is_empty()));
    w.settled();
    let ids: Vec<MessageId> = ["1", "2", "3"].iter().map(|subject| w.message("INBOX", subject)).collect();
    {
        let mut state = w.fake.state();
        let inbox = state.folder("INBOX");
        inbox.uid_validity += 1;
        inbox.items.remove(0);
        inbox.items.iter_mut().for_each(|item| item.uid += 100);
        inbox.uid_next += 100;
    }
    w.engine.refresh();
    w.until("the lost one to go", |w| w.list("INBOX").len() == 2);
    w.settled();
    assert_eq!([w.message("INBOX", "2"), w.message("INBOX", "3")], [ids[1], ids[2]]);
    assert!(w.engine.store().body(ids[1]).unwrap().is_some());
}

#[test]
fn a_reply_goes_out_is_filed_and_marks_what_it_answers() {
    let mut w = world("send", EVERYTHING, |fake| {
        fake.state().deliver("INBOX", &["\\Seen"], oauth::now(), mail("1", "Jan <jan@example.com>", "Pytanie", "Kiedy?"));
    });
    w.until("mail", |w| w.engine.store().folders().unwrap().iter().any(|folder| folder.path == "INBOX" && folder.total == 1));
    w.settled();
    let source = w.message("INBOX", "Pytanie");
    let account = w.engine.store().account(w.account).unwrap().unwrap();
    let message = w.engine.store().message(source).unwrap().unwrap();
    let mut draft = compose::reply(&message, &w.engine.store().body(source).unwrap().unwrap(), &account, false, "Jan napisał(a):".into());
    draft.text = "Jutro.".into();
    draft.bcc = vec![Address::new("", "ukryty@example.com")];
    std::fs::write(w.home.join("plan.txt"), "plan").unwrap();
    draft.files = vec![w.engine.attach(&w.home.join("plan.txt")).unwrap()];

    // A draft first: it shows among the drafts here and on the server, and each version takes the place of the last.
    w.engine.keep_draft(&mut draft).unwrap();
    w.until("the draft on the server", |w| w.fake.state().listing("Drafts") == ["Re: Pytanie \\Draft \\Seen"]);
    draft.text = "Jutro o 10.".into();
    w.engine.keep_draft(&mut draft).unwrap();
    w.until("the second version alone", |w| {
        let mut state = w.fake.state();
        let drafts = &state.folder("Drafts").items;
        drafts.len() == 1 && String::from_utf8_lossy(&drafts[0].raw).contains("Jutro o 10.")
    });
    assert_eq!(w.list("Drafts").len(), 1);

    // Sent, taken back, sent again.
    w.engine.send(&mut draft, oauth::now() + 60).unwrap();
    assert!(w.list("Drafts").is_empty());
    assert_eq!(w.engine.store().outbox().unwrap().len(), 1);
    let mut draft = w.engine.cancel_send(draft.id).unwrap().unwrap();
    assert_eq!((draft.text.as_str(), w.list("Drafts").len()), ("Jutro o 10.", 1), "it is a draft again, whatever becomes of its window");
    w.engine.send(&mut draft, oauth::now()).unwrap();
    w.until("the message to leave", |w| w.seen.contains(&Event::Sent(draft.id)));
    let sent = w.fake.state().sent.clone();
    assert_eq!((sent.len(), sent[0].from.as_str(), sent[0].to.clone()), (1, "me@example.com", vec!["jan@example.com".to_string(), "ukryty@example.com".to_string()]));
    let raw = String::from_utf8_lossy(&sent[0].raw).into_owned();
    assert!(raw.contains("In-Reply-To: <1@test>") && !raw.to_lowercase().contains("\nbcc:") && !raw.contains("ukryty"));
    w.until("the copy among the sent ones", |w| w.fake.state().listing("Sent") == ["Re: Pytanie \\Seen"]);
    w.until("the mark on the question", |w| w.fake.state().listing("INBOX") == ["Pytanie \\Answered \\Seen"]);
    w.until("the draft to go", |w| w.fake.state().listing("Drafts").is_empty());
    assert!(w.engine.store().outbox().unwrap().is_empty());
    assert!(!draft.files[0].path.exists(), "the copy of the attachment is not needed any more");
    w.settled();
    let line = &w.engine.store().list(&Listing::of(Place::Role(Role::Inbox)), None, &HashSet::new(), 10).unwrap()[0];
    assert_eq!((line.count, line.answered, line.people.len()), (2, true, 2));
    assert_eq!(w.engine.store().conversation(line.thread, &Place::Role(Role::Inbox)).unwrap()[1].bcc[0].email, "ukryty@example.com");
}

#[test]
fn an_answer_to_an_invitation_reaches_the_organizer_unless_it_is_taken_back() {
    let invitation = "BEGIN:VCALENDAR\r\nMETHOD:REQUEST\r\nBEGIN:VEVENT\r\nUID:kawa@x\r\nSUMMARY:Kawa\r\nDTSTART:20270112T090000Z\r\nDTEND:20270112T100000Z\r\nORGANIZER;CN=Jan:mailto:jan@example.com\r\nATTENDEE;PARTSTAT=NEEDS-ACTION:mailto:me@example.com\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    let raw = format!(
        "Message-ID: <1@test>\r\nFrom: Jan <jan@example.com>\r\nTo: me@example.com\r\nSubject: Invitation: Kawa\r\nMIME-Version: 1.0\r\nContent-Type: multipart/alternative; boundary=b\r\n\r\n--b\r\nContent-Type: text/plain\r\n\r\nKawa?\r\n--b\r\nContent-Type: text/calendar; charset=utf-8; method=REQUEST\r\n\r\n{invitation}--b--\r\n"
    );
    let mut w = world("invitation", EVERYTHING, move |fake| {
        fake.state().deliver("INBOX", &["\\Seen"], oauth::now(), raw.clone());
    });
    w.until("mail", |w| w.engine.store().folders().unwrap().iter().any(|folder| folder.path == "INBOX" && folder.total == 1));
    w.settled();
    let source = w.message("INBOX", "Invitation: Kawa");
    let files = w.engine.store().files(source).unwrap();
    assert!(files.len() == 1 && files[0].is_calendar());
    w.engine.fetch_file(files[0].id).unwrap();
    w.until("the file", |w| w.engine.store().file(files[0].id).unwrap().is_some_and(|file| file.path.is_some()));
    let path = w.engine.store().file(files[0].id).unwrap().unwrap().path.unwrap();
    let calendar = ics::Calendar::read(&std::fs::read(path).unwrap()).unwrap();
    let key = calendar.event().key();
    let me = Address::new("Me", "me@example.com");
    let write = |w: &World, answer: ics::Answer| {
        let calendar = Some(calendar.answer(&me, answer, oauth::now()));
        Draft {
            account: w.account,
            from: me.clone(),
            to: vec![Address::new("Jan", "jan@example.com")],
            subject: "Accepted: Kawa".into(),
            text: "Me accepted.".into(),
            plain: true,
            kind: Kind::Reply,
            source: Some(source),
            calendar,
            ..Draft::default()
        }
    };
    // Taken back in time it was never said, and leaves no draft behind.
    let mut draft = write(&w, ics::Answer::Declined);
    w.engine.send(&mut draft, oauth::now() + 60).unwrap();
    assert_eq!(w.engine.store().said(&key).unwrap(), Some(ics::Answer::Declined));
    w.engine.cancel_send(draft.id).unwrap().unwrap();
    assert_eq!(w.engine.store().said(&key).unwrap(), None);
    assert!(w.engine.store().outbox().unwrap().is_empty() && w.list("Drafts").is_empty());

    w.engine.send(&mut write(&w, ics::Answer::Accepted), oauth::now()).unwrap();
    w.until("the answer to leave", |w| w.fake.state().sent.len() == 1);
    let whole = mime::Whole::parse(w.fake.state().sent[0].raw.clone()).unwrap();
    assert_eq!(whole.body().text, "Me accepted.");
    let (part, bytes) = whole.attachments().remove(0);
    assert_eq!(part.mime, "text/calendar");
    let back = ics::Calendar::read(&bytes).unwrap();
    assert_eq!((back.method, back.event().guests[0].answer), (ics::Method::Reply, Some(ics::Answer::Accepted)));
    assert!(String::from_utf8_lossy(&w.fake.state().sent[0].raw).contains("method=\"REPLY\""));
    assert_eq!(w.engine.store().said(&key).unwrap(), Some(ics::Answer::Accepted));
}

#[test]
fn a_message_sent_on_later_outlives_the_one_in_the_mailbox() {
    let mut w = world("redirect", EVERYTHING, |fake| {
        fake.state().deliver("INBOX", &["\\Seen"], oauth::now(), mail("1", "Jan <jan@example.com>", "Pytanie", "Kiedy?"));
    });
    w.until("mail", |w| w.engine.store().folders().unwrap().iter().any(|folder| folder.path == "INBOX" && folder.total == 1));
    w.settled();
    let account = w.engine.store().account(w.account).unwrap().unwrap();
    let message = w.engine.store().message(w.message("INBOX", "Pytanie")).unwrap().unwrap();
    let whole = w.home.join("whole.eml");
    std::fs::write(&whole, mail("1", "Jan <jan@example.com>", "Pytanie", "Kiedy?")).unwrap();
    let mut draft = compose::redirect(&message, &account, vec![Address::new("", "ola@example.com")], whole.clone());
    w.engine.send(&mut draft, oauth::now() + 60).unwrap();
    std::fs::remove_file(&whole).unwrap();
    assert!(w.engine.store().outgoing_files().unwrap().iter().any(|path| path.exists()), "its copy counts as needed");
    // Taken back, it is no draft of the user's; sent again, it goes out as it came.
    let mut draft = w.engine.cancel_send(draft.id).unwrap().unwrap();
    assert!(w.engine.store().outbox().unwrap().is_empty() && w.list("Drafts").is_empty());
    w.engine.send(&mut draft, oauth::now()).unwrap();
    w.until("the message to leave", |w| w.fake.state().sent.len() == 1);
    let raw = String::from_utf8_lossy(&w.fake.state().sent[0].raw).into_owned();
    assert!(raw.contains("Kiedy?") && raw.contains("Resent-To"), "{raw}");
}

#[test]
fn a_message_waits_for_the_network_and_a_refused_one_says_so() {
    let mut w = world("outbox", EVERYTHING, |fake| fake.state().refused.push("nikt@example.com".into()));
    w.until("the account", |w| w.engine.status(w.account) == Status::Online);
    let draft =
        |to: &str| Draft { account: w.account, from: Address::new("Me", "me@example.com"), to: vec![Address::new("", to)], subject: "x".into(), text: "y".into(), kind: Kind::New, ..Draft::default() };
    let (mut late, mut wrong) = (draft("jan@example.com"), draft("nikt@example.com"));
    w.fake.cut(true);
    w.engine.send(&mut late, oauth::now()).unwrap();
    w.until("a wait", |w| w.engine.store().outbox().unwrap().first().is_some_and(|outgoing| outgoing.error.is_some() && matches!(outgoing.state, DraftState::Queued(at) if at > oauth::now())));
    w.fake.state().down = false;
    w.engine.store().set_draft_state(late.id, DraftState::Queued(0), None).unwrap();
    w.engine.refresh();
    w.until("the message to leave", |w| w.fake.state().sent.len() == 1);
    w.engine.send(&mut wrong, oauth::now()).unwrap();
    w.until("the refusal", |w| w.seen.iter().any(|event| matches!(event, Event::Unsent(id, Error::Refused(_)) if *id == wrong.id)));
    let outbox = w.engine.store().outbox().unwrap();
    assert_eq!((outbox.len(), outbox[0].state), (1, DraftState::Failed));
    assert!(outbox[0].error.as_ref().unwrap().to_string().contains("no such user"));
    assert_eq!(w.fake.state().sent.len(), 1);
}

#[test]
fn a_wrong_password_stops_and_the_right_one_goes_on() {
    let mut w = world("password", EVERYTHING, |fake| {
        fake.state().deliver("INBOX", &[], oauth::now(), mail("1", "jan@example.com", "x", "y"));
        fake.state().password = "inne".into();
    });
    w.until("the refusal", |w| matches!(w.engine.status(w.account), Status::Blocked(Error::SignIn(_))));
    let tries = w.fake.state().log.len();
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(w.fake.state().log.len(), tries, "a wrong password is not tried over and over");
    let account = w.engine.store().account(w.account).unwrap().unwrap();
    assert!(matches!(check(&account, &Kept::Password("hasło".into())), Err((Side::Incoming, Error::SignIn(_)))));
    w.engine.update_account(&account, Some(&Kept::Password("inne".into()))).unwrap();
    w.until("the mail", |w| w.engine.store().folders().unwrap().iter().any(|folder| folder.path == "INBOX" && folder.total == 1));
    assert_eq!(w.secrets.get("me@example.com").unwrap().as_deref(), Some("inne"));
    w.engine.remove_account(w.account).unwrap();
    assert!(w.engine.store().accounts().unwrap().is_empty() && w.secrets.get("me@example.com").unwrap().is_none());
}

#[test]
fn a_check_finds_the_user_name_the_server_wants() {
    let fake = Fake::start("me", "hasło", EVERYTHING, (0, 0)).unwrap();
    let (imap, smtp) = fake.servers();
    let account = Account { email: "me@example.com".into(), imap: Server { user: "me@example.com".into(), ..imap }, smtp: Server { user: String::new(), ..smtp }, ..Account::default() };
    let checked = check(&account, &Kept::Password("hasło".into())).unwrap();
    assert_eq!((checked.imap.user.as_str(), checked.smtp.user.as_str()), ("me", "me"));
    fake.cut(true);
    assert!(matches!(check(&account, &Kept::Password("hasło".into())), Err((Side::Incoming, Error::Offline(_)))));
}

#[test]
fn a_search_brings_what_is_not_here() {
    let mut w = world("search", EVERYTHING, |fake| {
        let mut state = fake.state();
        state.add_folder("Stare", "");
        state.deliver("Stare", &["\\Seen"], 1, mail("igła", "jan@example.com", "Umowa najmu", "igła"));
        for n in 2..=640 {
            state.deliver("Stare", &["\\Seen"], n, mail(&n.to_string(), "jan@example.com", "siano", "siano"));
        }
    });
    w.until("the window", |w| w.engine.store().folders().unwrap().iter().any(|folder| folder.path == "Stare" && folder.total == 500));
    w.settled();
    let place = Place::Search { query: "umowa".into(), scope: Scope::default() };
    assert!(w.engine.store().list(&Listing::of(place.clone()), None, &HashSet::new(), 10).unwrap().is_empty());
    assert_eq!(w.engine.search("umowa", &Scope::default()).unwrap(), 1);
    w.until("the end of the search", |w| w.seen.iter().any(|event| matches!(event, Event::Found { done: true, failure: None, .. })));
    assert_eq!(w.engine.store().list(&Listing::of(place.clone()), None, &HashSet::new(), 10).unwrap()[0].subject, "Umowa najmu");
    // Further down the folder there is more, for whoever scrolls there.
    let place = Place::Folder(w.folder("Stare").id);
    assert!(w.engine.load_older(&place).unwrap());
    w.until("older mail", |w| w.folder("Stare").complete && w.folder("Stare").total == 640);
    assert!(!w.engine.load_older(&place).unwrap());
    assert_eq!(w.list("Stare").len(), 640);
}

#[test]
fn a_mailbox_marked_as_read_can_be_taken_back_with_mail_that_is_only_on_the_server() {
    let mut w = world("read-all", EVERYTHING, |fake| {
        let mut state = fake.state();
        state.add_folder("Stare", "");
        for n in 1..=640 {
            // Two of those the server alone has are unread, and two that are here.
            let flags: &[&str] = if [1, 5, 600, 640].contains(&n) { &[] } else { &["\\Seen"] };
            state.deliver("Stare", flags, n, mail(&n.to_string(), "jan@example.com", &format!("n{n}"), "x"));
        }
    });
    w.until("the window", |w| w.engine.store().folders().unwrap().iter().any(|folder| folder.path == "Stare" && folder.total == 500));
    w.settled();
    assert_eq!(w.folder("Stare").unread, 4);
    let unread = |w: &World| w.fake.state().listing("Stare").into_iter().filter(|line| !line.contains("\\Seen")).collect::<Vec<_>>();
    let undo = w.engine.read_all(w.folder("Stare").id).unwrap();
    w.until("all of it to be read", |w| unread(w).is_empty() && w.folder("Stare").unread == 0);
    w.settled();
    w.engine.undo(&undo).unwrap();
    w.until("what was unread", |w| unread(w) == ["n1", "n5", "n600", "n640"] && w.folder("Stare").unread == 4);
}

#[test]
fn folders_are_made_renamed_emptied_and_deleted() {
    let mut w = world("folders", EVERYTHING, |fake| {
        fake.state().deliver("INBOX", &[], oauth::now(), mail("1", "jan@example.com", "x", "y"));
        fake.state().deliver("Junk", &[], oauth::now(), mail("2", "spam@example.com", "spam", "y"));
    });
    w.until("mail", |w| w.engine.store().folders().unwrap().iter().filter(|folder| folder.total == 1).count() == 2);
    w.settled();
    let folder = w.engine.make_folder(w.account, None, "Ważne").unwrap();
    let message = w.message("INBOX", "x");
    w.engine.change(&[message], Change::Move(folder)).unwrap();
    w.until("the folder with its mail", |w| w.fake.state().folders.iter().any(|folder| folder.path == "Wa&AXw-ne" && folder.items.len() == 1));
    let child = w.engine.make_folder(w.account, Some(folder), "Bardzo").unwrap();
    w.until("the folder in it", |w| w.fake.state().folders.iter().any(|folder| folder.path == "Wa&AXw-ne/Bardzo"));
    assert!(w.engine.make_folder(w.account, None, "a/b").is_err() && w.engine.make_folder(w.account, None, "Ważne").is_err());
    // Out of it, and back in.
    w.engine.move_folder(child, None, &[child, folder]).unwrap();
    w.until("the folder on its own", |w| w.fake.state().folders.iter().any(|folder| folder.path == "Bardzo"));
    let own = |w: &World| w.engine.store().folders().unwrap().into_iter().filter(|folder| folder.role.is_none()).map(|folder| folder.id).collect::<Vec<_>>();
    w.until("it to stand where it was put", |w| own(w) == [child, folder]);
    w.engine.order_folders(&[folder, child]).unwrap();
    assert_eq!(own(&w), [folder, child]);
    assert!(w.engine.move_folder(folder, Some(folder), &[]).is_err());
    w.engine.move_folder(child, Some(folder), &[]).unwrap();
    w.until("the folder back in it", |w| w.fake.state().folders.iter().any(|folder| folder.path == "Wa&AXw-ne/Bardzo"));
    w.settled();
    w.engine.rename_folder(folder, "Pilne").unwrap();
    w.until("the new name", |w| {
        w.engine.store().folder(child).unwrap().is_some_and(|child| child.parents == ["Pilne"]) && w.engine.store().folder(folder).unwrap().is_some_and(|own| own.name == "Pilne" && own.total == 1)
    });
    w.engine.remove_folder(folder).unwrap();
    w.until("its mail in the trash", |w| w.fake.state().listing("Trash") == ["x"] && w.engine.store().folder(folder).unwrap().is_none());
    w.engine.read_all(w.folder("Junk").id).unwrap();
    w.until("the junk to be read", |w| w.fake.state().listing("Junk") == ["spam \\Seen"]);
    w.engine.empty_folder(w.folder("Junk").id).unwrap();
    w.until("an empty junk", |w| w.fake.state().listing("Junk").is_empty() && w.list("Junk").is_empty());
    // There was no archive; the first archived message brings it.
    w.fake.state().deliver("INBOX", &[], oauth::now(), mail("3", "jan@example.com", "z", "y"));
    w.until("the message", |w| w.list("INBOX") == ["z"]);
    w.engine.shelve(&[w.message("INBOX", "z")], Role::Archive).unwrap();
    w.until("the archive", |w| w.fake.state().folders.iter().any(|folder| folder.path == "Archive" && folder.items.len() == 1));
}

#[test]
fn one_broken_message_does_not_stop_the_others() {
    let mut w = world("broken", EVERYTHING, |fake| {
        let mut state = fake.state();
        for n in 1..=5 {
            state.deliver("INBOX", &["\\Seen"], n, mail(&n.to_string(), "jan@example.com", &n.to_string(), "x"));
        }
        // The server fails on the third, alone and in every range with it.
        state.broken = ["UID FETCH 1:5 (UID FLAGS INTERNALDATE", "UID FETCH 3 (UID FLAGS INTERNALDATE RFC822.SIZE BODYSTRUCTURE", "UID FETCH 1:2,4:5 (UID BODY.PEEK[1]"].map(String::from).to_vec();
    });
    w.until("all of them", |w| w.engine.store().folders().unwrap().iter().any(|folder| folder.path == "INBOX" && folder.total == 5));
    w.until("their texts", |w| w.engine.store().bodiless(w.folder("INBOX").id, 10, 10).unwrap().is_empty());
    assert_eq!(w.engine.store().body(w.message("INBOX", "3")).unwrap().unwrap().text, "x");
}

#[test]
fn a_change_the_server_refuses_is_taken_back() {
    let mut w = world("refused", EVERYTHING, |fake| {
        fake.state().deliver("INBOX", &[], oauth::now(), mail("1", "jan@example.com", "x", "y"));
        fake.state().broken = vec!["UID MOVE".into()];
    });
    w.until("mail", |w| w.engine.store().folders().unwrap().iter().any(|folder| folder.path == "INBOX" && folder.total == 1));
    w.settled();
    // The server says nothing while its state is held, so the refusal cannot come before the look.
    let held = w.fake.state();
    w.engine.shelve(&[w.message("INBOX", "x")], Role::Trash).unwrap();
    assert!(w.list("INBOX").is_empty());
    drop(held);
    w.until("the message to come back", |w| w.list("INBOX") == ["x"]);
    w.until("the reason", |w| w.seen.iter().any(|event| matches!(event, Event::Refused(..))));
}

#[test]
fn closing_sends_what_only_waited_to_be_undone() {
    let mut w = world("close", EVERYTHING, |fake| {
        fake.state().deliver("INBOX", &[], oauth::now(), mail("1", "jan@example.com", "x", "y"));
    });
    w.until("mail", |w| w.engine.store().folders().unwrap().iter().any(|folder| folder.path == "INBOX" && folder.total == 1));
    w.settled();
    let draft = |to: &str| Draft { account: w.account, from: Address::new("Me", "me@example.com"), to: vec![Address::new("", to)], subject: "x".into(), text: "y".into(), ..Draft::default() };
    let (mut now, mut tomorrow) = (draft("jan@example.com"), draft("ola@example.com"));
    w.engine.send(&mut tomorrow, oauth::now() + 86_400).unwrap();
    w.engine.send(&mut now, oauth::now() + 10).unwrap();
    w.engine.shelve(&[w.message("INBOX", "x")], Role::Trash).unwrap();
    w.engine.close(Duration::from_secs(10));
    let state = w.fake.state();
    assert_eq!(state.sent.iter().map(|sent| sent.to[0].as_str()).collect::<Vec<_>>(), ["jan@example.com"]);
    drop(state);
    assert_eq!(w.fake.state().listing("Trash"), ["x"]);
}

#[test]
fn rules_sort_new_mail_and_leave_the_old_alone() {
    let mut w = world("rules", EVERYTHING, |fake| {
        let mut state = fake.state();
        state.add_folder("Rachunki", "");
        state.deliver("INBOX", &[], oauth::now(), mail("old", "sklep@example.com", "Faktura stara", "x"));
    });
    w.filled(1);
    let bills = w.folder("Rachunki").id;
    w.engine.save_rule(&mut rule(&[(What::Subject, Test::Begins, "faktura")], vec![Action::Read, Action::Flag(Color::Blue), Action::Move(bills), Action::Sound("Ping".into()), Action::Stop])).unwrap();
    // The one before stopped there, so this one only sees the rest.
    w.engine.save_rule(&mut rule(&[(What::From, Test::Contains, "example.com")], vec![Action::Paint(Color::Green)])).unwrap();
    w.engine.save_rule(&mut rule(&[(What::Header, Test::Is, "X-List: 7"), (What::Content, Test::Contains, "tajne")], vec![Action::Archive])).unwrap();
    w.fake.state().deliver("INBOX", &[], oauth::now(), mail("1", "sklep@example.com", "Faktura 7", "100 zł"));
    w.fake.state().deliver("INBOX", &[], oauth::now(), mail("2", "jan@example.com", "Obiad", "Kiedy?"));
    let secret = String::from_utf8(mail("3", "ola@example.org", "Plan", "To jest TAJNE.")).unwrap().replace("Subject:", "X-List: 7\r\nSubject:");
    w.fake.state().deliver("INBOX", &[], oauth::now(), secret);
    w.until("the sorting", |w| {
        w.fake.state().listing("Rachunki") == ["Faktura 7 $MailFlagBit2 \\Flagged \\Seen"] && w.fake.state().folders.iter().any(|folder| folder.path == "Archive" && folder.items.len() == 1)
    });
    w.settled();
    let lines = w.engine.store().list(&Listing::of(Place::Role(Role::Inbox)), None, &HashSet::new(), 10).unwrap();
    let mut lines: Vec<_> = lines.iter().map(|line| (line.subject.as_str(), line.paint)).collect();
    lines.sort();
    assert_eq!(lines, [("Faktura stara", None), ("Obiad", Some(Color::Green))]);
    assert_eq!(w.announced(), ["Obiad"]);
    assert!(w.seen.iter().any(|event| matches!(event, Event::Asked(_, asked) if asked.sounds == ["Ping"])));
    // Asked for by hand the rules look at old mail too.
    w.engine.apply_rules(&[w.message("INBOX", "Faktura stara")]).unwrap();
    w.until("the old one to go", |w| w.fake.state().listing("Rachunki").len() == 2);
}

#[test]
fn a_rule_answers_and_forwards_but_never_a_machine() {
    let mut w = world("answers", EVERYTHING, |_| {});
    w.until("the account", |w| w.engine.status(w.account) == Status::Online && w.total("INBOX") == 0 && w.engine.store().folders().unwrap().len() > 2);
    let to = vec![Address::new("", "szef@example.com")];
    w.engine
        .save_rule(&mut rule(
            &[(What::Every, Test::Yes, "")],
            vec![Action::Reply("Wracam w poniedziałek.".into()), Action::Forward { to: to.clone(), text: "Do wiadomości".into() }, Action::Redirect(to)],
        ))
        .unwrap();
    w.fake.state().deliver("INBOX", &[], oauth::now(), mail("1", "Jan <jan@example.com>", "Pytanie", "Kiedy?"));
    w.until("three messages", |w| w.fake.state().sent.len() == 3);
    let sent: Vec<(String, String)> = w.fake.state().sent.iter().map(|sent| (sent.to.join(","), String::from_utf8_lossy(&sent.raw).into_owned())).collect();
    let answer = &sent.iter().find(|(to, _)| to == "jan@example.com").unwrap().1;
    assert!(answer.contains("Auto-Submitted: auto-replied") && answer.contains("In-Reply-To: <1@test>") && answer.contains("Subject: Re: Pytanie"));
    let forwarded = &sent.iter().find(|(to, raw)| to == "szef@example.com" && raw.contains("Fwd: Pytanie")).unwrap().1;
    assert!(forwarded.contains("From: Jan <jan@example.com>") && forwarded.contains("Auto-Submitted: auto-generated"), "{forwarded}");
    let redirected = &sent.iter().find(|(to, raw)| to == "szef@example.com" && raw.starts_with("Resent-")).unwrap().1;
    assert!(redirected.contains("\r\nFrom: Jan <jan@example.com>\r\n") && redirected.contains("Resent-To: <szef@example.com>") && redirected.contains("Kiedy?"));
    w.until("the marks", |w| w.fake.state().listing("INBOX") == ["Pytanie $Forwarded Redirected \\Answered"]);
    // A newsletter gets no answer, though it is passed on.
    let news = String::from_utf8(mail("2", "news@example.org", "Nowości", "x")).unwrap().replace("Subject:", "List-Id: <news.example.org>\r\nSubject:");
    w.fake.state().deliver("INBOX", &[], oauth::now(), news);
    w.until("two more", |w| w.fake.state().sent.len() == 5);
    assert!(w.fake.state().sent.iter().all(|sent| sent.to != ["news@example.org"]));
}

#[test]
fn blocked_senders_muted_conversations_and_junk_make_no_noise() {
    let mut w = world("quiet", EVERYTHING, |fake| {
        fake.state().deliver("INBOX", &["\\Seen"], oauth::now(), mail("1", "jan@example.com", "Wątek", "x"));
    });
    w.filled(1);
    w.engine.mark_sender(&Address::new("", "natret@example.com"), Mark::Blocked(true)).unwrap();
    w.engine.mute(&[w.message("INBOX", "Wątek")], true).unwrap();
    w.until("the mark", |w| w.fake.state().listing("INBOX") == ["Wątek $Muted \\Seen"]);
    let marked = String::from_utf8(mail("4", "obcy@example.net", "Wygrałeś", "x")).unwrap().replace("Subject:", "X-Spam-Flag: YES\r\nSubject:");
    {
        let mut state = w.fake.state();
        state.deliver("INBOX", &[], oauth::now(), mail("2", "Natręt <natret@example.com>", "Hej", "x"));
        let answer = String::from_utf8(mail("3", "ola@example.com", "Re: Wątek", "x")).unwrap().replace("Subject:", "In-Reply-To: <1@test>\r\nSubject:");
        state.deliver("INBOX", &[], oauth::now(), answer);
        state.deliver("INBOX", &[], oauth::now(), marked.clone());
        state.deliver("INBOX", &[], oauth::now(), mail("5", "ewa@example.com", "Ważne", "x"));
    }
    w.until("the blocked one in the trash", |w| w.fake.state().listing("Trash") == ["Hej"]);
    w.until("the news", |w| !w.announced().is_empty());
    w.settled();
    assert_eq!(w.announced(), ["Ważne"]);
    assert!(w.fake.state().listing("INBOX").contains(&"Wygrałeś $Junk".to_string()));
    // The settings can send it away at once.
    w.options(|options| options.junk.action = Unwanted::Remove);
    w.fake.state().deliver("INBOX", &[], oauth::now(), marked.replace("4@test", "6@test"));
    w.until("the junk among the junk", |w| w.fake.state().listing("Junk").len() == 1);
    // What the user takes out is no junk, and the filter hears of it.
    let good = w.message("Junk", "Wygrałeś");
    w.engine.shelve(&[good], Role::Inbox).unwrap();
    w.until("the lesson", |w| w.engine.store().learnt(good).unwrap() == Some(false));
    w.until("it to be back", |w| w.fake.state().listing("INBOX").contains(&"Wygrałeś $NotJunk".to_string()));
    // Or it goes through what the user put together.
    w.options(|options| options.junk.custom = vec![Action::Read, Action::Flag(Color::Orange), Action::Archive]);
    w.fake.state().deliver("INBOX", &[], oauth::now(), marked.replace("4@test", "7@test"));
    w.until("the junk in the archive", |w| w.fake.state().folders.iter().any(|folder| folder.path == "Archive"));
    w.until("its marks", |w| w.fake.state().listing("Archive") == ["Wygrałeś $Junk $MailFlagBit0 \\Flagged \\Seen"]);
    w.settled();
    assert_eq!(w.announced(), ["Ważne"]);
}

#[test]
fn messages_travel_between_accounts_and_this_computer() {
    let mut w = world("carry", EVERYTHING, |fake| {
        let mut state = fake.state();
        state.add_folder("Praca", "");
        for n in ["a", "b", "c"] {
            state.deliver("INBOX", &["\\Seen", "\\Flagged"], oauth::now(), mail(n, "jan@example.com", n, n));
        }
    });
    w.filled(3);
    let [a, b, c] = ["a", "b", "c"].map(|subject| w.message("INBOX", subject));
    // A copy in the same account is the server's work.
    w.engine.transfer(&[a], w.folder("Praca").id, true).unwrap();
    w.until("the copy", |w| w.fake.state().listing("Praca") == ["a \\Flagged \\Seen"] && w.total("Praca") == 1);
    assert_eq!(w.total("INBOX"), 3);
    // To this computer and back.
    let local = w.engine.local().unwrap();
    assert_eq!(w.engine.local().unwrap(), local, "there is one");
    let shelf = w.engine.make_folder(local, None, "Półka").unwrap();
    let inside = w.engine.make_folder(local, Some(shelf), "Głębiej").unwrap();
    assert_eq!(w.engine.store().folder(inside).unwrap().unwrap().parents, ["Półka"]);
    w.engine.transfer(&[b, c], shelf, false).unwrap();
    w.until("two on this computer", |w| w.fake.state().listing("INBOX") == ["a \\Flagged \\Seen"] && w.engine.store().folder(shelf).unwrap().unwrap().total == 2);
    let here = w.engine.store().inside(shelf, false).unwrap();
    assert!(w.engine.store().message(here[0]).unwrap().unwrap().flags.has(Flags::STARRED));
    // Undone and done again, it is the same message to the user, whatever its number is by then.
    let undo = w.engine.transfer(&[a], shelf, false).unwrap();
    w.until("the third there", |w| w.fake.state().listing("INBOX").is_empty() && w.engine.store().folder(shelf).unwrap().unwrap().total == 3);
    w.engine.undo(&undo).unwrap();
    w.until("it back on the server", |w| w.fake.state().listing("INBOX") == ["a \\Flagged \\Seen"] && w.engine.store().folder(shelf).unwrap().unwrap().total == 2);
    let again = w.engine.transfer(&[a], shelf, false).unwrap();
    w.until("it there again", |w| w.fake.state().listing("INBOX").is_empty() && w.engine.store().folder(shelf).unwrap().unwrap().total == 3);
    w.engine.undo(&again).unwrap();
    w.until("it back again", |w| w.fake.state().listing("INBOX") == ["a \\Flagged \\Seen"] && w.engine.store().folder(shelf).unwrap().unwrap().total == 2);
    // Called back before it could leave.
    w.settled();
    let first = w.message("INBOX", "a");
    let hasty = w.engine.transfer(&[first], shelf, false).unwrap();
    w.engine.undo(&hasty).unwrap();
    w.settled();
    w.until("rest at home", |w| w.fake.state().listing("INBOX") == ["a \\Flagged \\Seen"] && w.engine.store().folder(shelf).unwrap().unwrap().total == 2);
    w.engine.transfer(&here[..1], w.folder("Praca").id, false).unwrap();
    w.until("one back on the server", |w| w.fake.state().listing("Praca").len() == 2 && w.engine.store().folder(shelf).unwrap().unwrap().total == 1);
    // A folder on this computer goes like any other: what is inside lands in the trash there.
    w.engine.remove_folder(shelf).unwrap();
    w.until("the local trash", |w| w.engine.store().folder_with(local, Role::Trash).unwrap().is_some_and(|trash| trash.total == 1));
    assert_eq!(w.engine.status(local), Status::Online);
}

#[test]
fn files_come_out_of_a_message_and_its_header_can_be_read() {
    let mut w = world("strip", &format!("{EVERYTHING} QUOTA"), |fake| {
        fake.state().deliver("INBOX", &["\\Seen"], oauth::now(), MIXED);
    });
    w.filled(1);
    let message = w.message("INBOX", "Z plikiem");
    w.engine.fetch_headers(message).unwrap();
    w.until("the header", |w| w.seen.contains(&Event::Headers(message)));
    let header = w.engine.store().headers(message).unwrap().unwrap();
    assert!(header.starts_with("From: jan@example.com\nSubject: Z plikiem") && header.ends_with("boundary=b"), "{header}");
    w.engine.fetch_usage(w.account);
    w.until("the usage", |w| w.seen.contains(&Event::Usage(w.account, Some((512 << 10, 2048 << 10)))));
    w.engine.remove_files(message, "Usunięto {name}").unwrap();
    w.until("the message without its file", |w| {
        let mut state = w.fake.state();
        let items = &state.folder("INBOX").items;
        items.len() == 1 && !String::from_utf8_lossy(&items[0].raw).contains("AAEC/w==")
    });
    w.settled();
    let line = &w.engine.store().list(&Listing::of(Place::Role(Role::Inbox)), None, &HashSet::new(), 10).unwrap()[0];
    assert_eq!((line.subject.as_str(), line.unread), ("Z plikiem", false));
    let text = w.engine.store().body(line.messages[0]).unwrap().unwrap().text;
    assert!(text.contains("W załączniku") && text.contains("Usunięto umowa.pdf"), "{text}");
}

#[test]
fn a_pop_account_keeps_its_mail_here() {
    let raw = |id: &str, subject: &str| String::from_utf8(mail(id, "Jan <jan@example.com>", subject, "Treść\r\n.\r\nz kropką")).unwrap();
    let pop = Pop::start("me", "hasło", &[&raw("1", "Pierwsza"), &raw("2", "Druga")]);
    let mut w = world("pop", EVERYTHING, |_| {});
    let smtp = w.fake.servers().1;
    let account = Account { email: "stary@example.com".into(), protocol: Protocol::Pop, imap: pop.server(), smtp, ..Account::default() };
    let secret = Kept::Password("hasło".into());
    assert!(matches!(check(&account, &secret), Err((Side::Incoming, Error::SignIn(_)))));
    let account = Account { imap: Server { user: "me".into(), ..account.imap }, ..account };
    let checked = check(&Account { smtp: Server { user: "me@example.com".into(), ..account.smtp.clone() }, ..account.clone() }, &secret).unwrap();
    assert_eq!((checked.imap.user.as_str(), checked.smtp.user.as_str()), ("me", "me@example.com"));
    let id = w.engine.add_account(&account, &Kept::Password("hasło".into())).unwrap();
    let inbox = |w: &World| w.engine.store().folder_with(id, Role::Inbox).unwrap();
    w.until("two messages", |w| inbox(w).is_some_and(|inbox| inbox.total == 2));
    let text = w.engine.store().body(w.engine.store().inside(inbox(&w).unwrap().id, false).unwrap()[0]).unwrap().unwrap().text;
    assert_eq!(text, "Treść\n.\nz kropką");
    assert!(w.announced().is_empty(), "what waited there for years is no news");
    let late = raw("3", "Trzecia").replace("Mon, 7 Dec 2026 10:00:00 +0100", &jiff::Timestamp::now().strftime("%a, %d %b %Y %H:%M:%S +0000").to_string());
    pop.deliver(&late);
    w.engine.refresh();
    w.until("the third", |w| inbox(w).unwrap().total == 3 && w.announced() == ["Trzecia"]);
    assert_eq!(pop.left(), 3, "nothing is deleted there until the user says so");
    let all = w.engine.store().inside(inbox(&w).unwrap().id, false).unwrap();
    w.engine.shelve(&all[..1], Role::Archive).unwrap();
    w.engine.shelve(&all[1..2], Role::Trash).unwrap();
    w.engine.erase(Role::Trash, Some(id)).unwrap();
    w.until("an empty trash", |w| w.engine.store().folder_with(id, Role::Trash).unwrap().is_some_and(|trash| trash.total == 0));
    let account = w.engine.store().account(id).unwrap().unwrap();
    w.engine.update_account(&Account { pop_days: Some(0), ..account }, None).unwrap();
    w.until("the server to let all of it go", |_| pop.left() == 0);
    assert_eq!((inbox(&w).unwrap().total, w.engine.store().folder_with(id, Role::Archive).unwrap().unwrap().total), (1, 1), "what was deleted here does not come back");
    // The whole message is here for whoever asks.
    w.engine.fetch_source(all[0]).unwrap();
    w.until("the source", |w| w.seen.iter().any(|event| matches!(event, Event::Source(message, Ok(_)) if *message == all[0])));
}

#[test]
fn a_mailbox_goes_into_a_file_and_comes_back() {
    let mut w = world("boxes", EVERYTHING, |fake| {
        for n in 1..=3 {
            fake.state().deliver("INBOX", &["\\Seen"], n, mail(&n.to_string(), "Jan <jan@example.com>", &format!("Nr {n}"), "From the start\r\nkoniec"));
        }
    });
    w.filled(3);
    let folder = w.home.join("wynik");
    std::fs::create_dir_all(&folder).unwrap();
    let done = |w: &World, id: TaskId| w.seen.iter().any(|event| matches!(event, Event::Task(task) if task.id == id && task.state == TaskState::Done));
    let first = w.engine.export(w.folder("INBOX").id, &folder).unwrap();
    w.until("the file", |w| done(w, first));
    let second = w.engine.export(w.folder("INBOX").id, &folder).unwrap();
    w.until("a second file", |w| done(w, second));
    assert!(folder.join("Inbox.mbox/mbox").is_file() && folder.join("Inbox 2.mbox/mbox").is_file());
    let id = w.engine.import(vec![folder.join("Inbox.mbox")], "Import").unwrap();
    w.until("the import", |w| done(w, id));
    let local = w.engine.local().unwrap();
    let made = w.engine.store().folders().unwrap().into_iter().find(|folder| folder.account == local && folder.name == "Inbox").unwrap();
    assert!(w.seen.iter().any(|event| matches!(event, Event::Task(task) if task.id == id && task.made == Some(Made::Folder(made.id)))));
    assert_eq!((made.parents, made.total, made.unread), (vec!["Import".to_string()], 3, 0));
    let message = w.engine.store().inside(made.id, false).unwrap()[0];
    assert!(w.engine.store().body(message).unwrap().unwrap().text.starts_with("From the start"));
    // Back out of this computer it is the same again.
    let third = w.engine.export(made.id, &w.home).unwrap();
    w.until("the third file", |w| done(w, third));
    assert_eq!(std::fs::read(w.home.join("Inbox.mbox/mbox")).unwrap(), std::fs::read(folder.join("Inbox.mbox/mbox")).unwrap());
    let nothing = w.engine.import(vec![folder.join("nie ma")], "Import").unwrap();
    w.until("a failure", |w| w.seen.iter().any(|event| matches!(event, Event::Task(task) if task.id == nothing && matches!(task.state, TaskState::Failed(_)))));
}

#[test]
fn a_message_opened_from_a_file_is_in_no_list_and_gone_at_the_next_start() {
    let mut w = world("opened", EVERYTHING, |_| {});
    let file = w.home.join("List.eml");
    // Written by a program that ends its lines its own way.
    std::fs::write(&file, String::from_utf8(mail("1", "Jan <jan@example.com>", "Z pliku", "pierwsza\r\ndruga")).unwrap().replace("\r\n", "\n")).unwrap();
    let id = w.engine.open_file(&file).unwrap();
    let store = w.engine.store();
    let message = store.message(id).unwrap().unwrap();
    assert_eq!((message.subject.as_str(), message.flags.has(Flags::SEEN)), ("Z pliku", true));
    assert_eq!(store.body(id).unwrap().unwrap().text.trim(), "pierwsza\ndruga");
    let listed = |place: Place| store.list(&Listing::of(place), None, &HashSet::new(), 10).unwrap().len();
    let search = || Place::Search { query: "pliku".into(), scope: Scope::default() };
    assert_eq!((listed(Place::Folder(message.folder)), listed(search())), (1, 0));
    w.engine.change(&[id], Change::Flag(Some(Color::Red))).unwrap();
    assert_eq!((listed(Place::Flagged(None)), store.colors().unwrap().len()), (0, 0));
    assert_eq!(w.engine.open_file(&file).unwrap(), id);
    // One that is moved to a mailbox is mail like any other.
    std::fs::write(&file, mail("2", "Jan <jan@example.com>", "Też z pliku", "x")).unwrap();
    let kept = w.engine.open_file(&file).unwrap();
    let folder = w.engine.make_folder(message.account, None, "Listy").unwrap();
    w.engine.transfer(&[kept], folder, false).unwrap();
    assert_eq!(w.engine.store().list(&Listing::of(search()), None, &HashSet::new(), 10).unwrap().len(), 1);
    // From then on the file is another message.
    assert_ne!(w.engine.open_file(&file).unwrap(), kept);
    w.engine.close(Duration::from_secs(1));
    (w.engine, w.news) = Engine::open(&w.home, w.secrets.clone(), Arc::new(Nobody), Apps::default(), Options::default()).unwrap();
    assert!(w.engine.store().message(id).unwrap().is_none() && w.engine.store().message(kept).unwrap().is_some());
}

#[test]
fn a_reminder_comes_on_time() {
    let mut w = world("remind", EVERYTHING, |fake| {
        fake.state().deliver("INBOX", &["\\Seen"], oauth::now(), mail("1", "jan@example.com", "Oddzwoń", "x"));
    });
    w.filled(1);
    let message = w.message("INBOX", "Oddzwoń");
    w.engine.shelve(&[message], Role::Archive).unwrap();
    w.engine.remind(&[message], Some(oauth::now() + 1)).unwrap();
    assert!(w.engine.store().list(&Listing::of(Place::Role(Role::Inbox)), None, &HashSet::new(), 10).unwrap().is_empty());
    w.until("the reminder", |w| w.seen.contains(&Event::Reminded(vec![message])));
    assert_eq!(w.engine.store().list(&Listing::of(Place::Role(Role::Inbox)), None, &HashSet::new(), 10).unwrap()[0].messages, [message]);
}

#[test]
fn an_account_can_be_off_and_choose_its_folders_and_empty_them_on_quitting() {
    let mut w = world("off", EVERYTHING, |fake| {
        let mut state = fake.state();
        state.add_folder("Wyslane z domu", "");
        state.deliver("Trash", &["\\Seen"], oauth::now(), mail("1", "jan@example.com", "x", "y"));
    });
    w.until("mail", |w| w.total("Trash") == 1);
    w.settled();
    let account = w.engine.store().account(w.account).unwrap().unwrap();
    w.engine.update_account(&Account { off: true, ..account.clone() }, None).unwrap();
    w.fake.state().deliver("INBOX", &[], oauth::now(), mail("2", "jan@example.com", "nowe", "y"));
    w.engine.refresh();
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(w.total("INBOX"), 0);
    w.engine.update_account(&Account { roles: vec![(Role::Sent, "Wyslane z domu".into())], trash_days: Some(0), ..account }, None).unwrap();
    w.until("the new message", |w| w.total("INBOX") == 1);
    assert_eq!((w.folder("Wyslane z domu").role, w.folder("Sent").role), (Some(Role::Sent), None));
    w.settled();
    w.engine.close(Duration::from_secs(10));
    assert!(w.fake.state().listing("Trash").is_empty());
}

#[test]
fn new_mail_is_asked_for_as_often_as_the_user_wants() {
    let mut w = world("byhand", EVERYTHING, |_| {});
    w.until("a watched inbox", |w| w.fake.state().log.iter().any(|line| line == "IDLE"));
    w.settled();
    w.options(|options| options.check = Check::ByHand);
    std::thread::sleep(Duration::from_millis(200));
    w.fake.state().deliver("INBOX", &[], oauth::now(), mail("1", "jan@example.com", "x", "y"));
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(w.total("INBOX"), 0);
    w.engine.refresh();
    w.until("the message", |w| w.total("INBOX") == 1);
    w.options(|options| options.check = Check::Always);
    w.fake.state().deliver("INBOX", &[], oauth::now(), mail("2", "jan@example.com", "z", "y"));
    w.until("the second", |w| w.total("INBOX") == 2);
}

#[test]
fn attachments_come_ahead_for_whoever_wants_them() {
    let mut w = world("ahead", EVERYTHING, |fake| {
        fake.state().deliver("INBOX", &["\\Seen"], oauth::now(), MIXED);
    });
    w.filled(1);
    let message = w.message("INBOX", "Z plikiem");
    w.until("the list of files", |w| !w.engine.store().files(message).unwrap().is_empty());
    assert!(w.engine.store().files(message).unwrap()[0].path.is_none());
    let account = w.engine.store().account(w.account).unwrap().unwrap();
    w.engine.update_account(&Account { files: crate::model::FilesAhead::All, ..account }, None).unwrap();
    w.until("the file", |w| w.engine.store().files(message).unwrap()[0].path.is_some());
}

#[test]
fn offline_nothing_goes_out_and_everything_waits() {
    let mut w = world("rest", EVERYTHING, |fake| {
        let mut state = fake.state();
        state.add_folder("Praca", "");
        state.deliver("INBOX", &["\\Seen"], oauth::now(), mail("1", "Jan <jan@example.com>", "Stara", "Treść"));
        state.deliver("INBOX", &["\\Seen"], oauth::now(), MIXED);
    });
    w.until("a watched inbox", |w| w.fake.state().log.iter().any(|line| line == "IDLE"));
    w.filled(2);
    let old = w.message("INBOX", "Stara");
    w.until("the text", |w| w.engine.store().body(old).unwrap().is_some());
    w.settled();
    let local = w.engine.local().unwrap();
    w.engine.set_offline(true);
    w.until("rest", |w| w.engine.status(w.account) == Status::Paused);
    w.until("the last words", |w| w.fake.state().open == 0);
    assert_ne!(w.engine.status(local), Status::Paused, "this computer is always there");
    let heard = w.fake.state().log.len();

    // The user goes on reading, sorting and writing.
    w.engine.change(&[old], Change::Add(Flags::STARRED)).unwrap();
    let shelf = w.engine.make_folder(w.account, None, "Nowy").unwrap();
    w.engine.transfer(&[old], shelf, false).unwrap();
    let draft = |subject: &str| Draft {
        account: w.account,
        from: Address::new("Me", "me@example.com"),
        to: vec![Address::new("", "ola@example.com")],
        subject: subject.into(),
        text: "y".into(),
        ..Draft::default()
    };
    let (mut letter, mut later) = (draft("List"), draft("Szkic"));
    w.engine.send(&mut letter, oauth::now()).unwrap();
    w.engine.keep_draft(&mut later).unwrap();
    // What cannot be had without the server says so at once.
    let file = w.engine.store().files(w.message("INBOX", "Z plikiem")).unwrap().remove(0);
    w.engine.fetch_file(file.id).unwrap();
    w.until("the refusal of the file", |w| w.seen.contains(&Event::File(file.id, Err(Error::Paused))));
    w.engine.rename_folder(w.folder("Praca").id, "Robota").unwrap();
    w.until("the refusal of the name", |w| w.seen.contains(&Event::Refused(w.account, Error::Paused)));
    assert_eq!(w.engine.load_older(&Place::Role(Role::Inbox)), Err(Error::Paused));
    assert_eq!(w.engine.search("umowa", &Scope::default()), Ok(0));
    w.engine.refresh();
    w.fake.state().deliver("INBOX", &[], oauth::now(), mail("2", "Jan <jan@example.com>", "Nowa", "Treść"));
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(w.fake.state().log[heard..], [] as [String; 0], "not a word to the server");
    assert_eq!((w.engine.status(w.account), w.fake.state().sent.len(), w.engine.store().outbox().unwrap().len()), (Status::Paused, 0, 1));
    assert_eq!((w.list("Nowy"), w.list("Drafts")), (vec!["Stara".to_string()], vec!["Szkic".to_string()]));

    // And all of it reaches the server when they are back.
    w.engine.set_offline(false);
    w.until("the letter to leave", |w| w.fake.state().sent.len() == 1);
    w.until("the new folder with the old message", |w| w.fake.state().folders.iter().any(|folder| folder.path == "Nowy") && w.fake.state().listing("Nowy") == ["Stara \\Flagged \\Seen"]);
    w.until("the draft", |w| w.fake.state().listing("Drafts") == ["Szkic \\Draft \\Seen"]);
    w.until("the new message", |w| w.announced() == ["Nowa"]);
    w.settled();
    // The watching connection is back as well.
    w.fake.state().deliver("INBOX", &[], oauth::now(), mail("3", "Jan <jan@example.com>", "Jeszcze jedna", "Treść"));
    w.until("the next one", |w| w.announced().len() == 2);
}

#[test]
fn a_pop_account_offline_is_still_tidied() {
    let raw = |id: &str, subject: &str| String::from_utf8(mail(id, "Jan <jan@example.com>", subject, "Treść")).unwrap();
    let pop = Pop::start("me", "hasło", &[&raw("1", "Pierwsza")]);
    let mut w = world("pop-rest", EVERYTHING, |_| {});
    let account = Account { email: "stary@example.com".into(), protocol: Protocol::Pop, imap: Server { user: "me".into(), ..pop.server() }, smtp: w.fake.servers().1, ..Account::default() };
    let id = w.engine.add_account(&account, &Kept::Password("hasło".into())).unwrap();
    let inbox = |w: &World| w.engine.store().folder_with(id, Role::Inbox).unwrap();
    w.until("a message", |w| inbox(w).is_some_and(|inbox| inbox.total == 1));
    w.engine.set_offline(true);
    w.until("rest", |w| w.engine.status(id) == Status::Paused);
    pop.deliver(&raw("2", "Druga"));
    w.engine.refresh();
    let folder = w.engine.make_folder(id, None, "Teczka").unwrap();
    w.engine.rename_folder(folder, "Segregator").unwrap();
    w.until("the new name", |w| w.engine.store().folder(folder).unwrap().is_some_and(|folder| folder.name == "Segregator"));
    assert_eq!((inbox(&w).unwrap().total, w.engine.status(id)), (1, Status::Paused));
    w.engine.set_offline(false);
    w.until("the second", |w| inbox(w).unwrap().total == 2);
}

#[test]
fn quitting_offline_keeps_the_mail_for_the_next_start() {
    let mut w = world("rest-quit", EVERYTHING, |_| {});
    w.until("the account", |w| w.engine.status(w.account) == Status::Online);
    w.settled();
    w.engine.set_offline(true);
    let mut draft =
        Draft { account: w.account, from: Address::new("Me", "me@example.com"), to: vec![Address::new("", "ola@example.com")], subject: "List".into(), text: "y".into(), ..Draft::default() };
    w.engine.send(&mut draft, oauth::now() + 10).unwrap();
    let start = Instant::now();
    w.engine.close(Duration::from_secs(10));
    assert!(start.elapsed() < Duration::from_secs(3), "there is nothing to wait for");
    assert!(w.fake.state().sent.is_empty());
    // It says when it was to go, and a program that starts is online.
    w.engine.store().set_draft_state(draft.id, DraftState::Queued(0), None).unwrap();
    (w.engine, w.news) = Engine::open(&w.home, w.secrets.clone(), Arc::new(Nobody), Apps::default(), Options::default()).unwrap();
    assert!(!w.engine.is_offline());
    w.until("the message to leave", |w| w.fake.state().sent.len() == 1);
}

#[test]
fn mail_a_server_filter_put_aside_is_told_as_well() {
    let mut w = world("elsewhere", EVERYTHING, |fake| {
        let mut state = fake.state();
        state.add_folder("Listy", "");
        state.deliver("Listy", &["\\Seen"], oauth::now(), mail("0", "Jan <jan@example.com>", "Stara", "x"));
    });
    w.until("the folder", |w| w.total("Listy") == 1);
    w.settled();
    let elsewhere = |w: &World| -> Vec<String> {
        let ids = w.seen.iter().filter_map(|event| if let Event::Elsewhere(_, messages) = event { Some(messages.clone()) } else { None }).flatten();
        ids.filter_map(|id| w.engine.store().message(id).unwrap()).map(|message| message.subject).collect()
    };
    {
        let mut state = w.fake.state();
        state.deliver("Listy", &[], oauth::now(), mail("1", "Jan <jan@example.com>", "Z listy", "x"));
        state.deliver("Listy", &["\\Seen"], oauth::now(), mail("2", "Jan <jan@example.com>", "Przeczytana gdzie indziej", "x"));
        state.deliver("Junk", &[], oauth::now(), mail("3", "Jan <jan@example.com>", "Śmieć", "x"));
    }
    w.engine.refresh();
    w.until("news of it", |w| elsewhere(w) == ["Z listy"]);
    w.settled();
    assert_eq!(elsewhere(&w), ["Z listy"]);
    assert!(w.announced().is_empty(), "it is not in the inbox");
}

/// Somebody's signature on a message.
fn signed(ring: &Ring, by: &Cert, raw: &[u8]) -> Vec<u8> {
    smime::dressed(raw, &smime::sign(&smime::entity(raw), by, &[], None, oauth::now(), ring).unwrap())
}

fn encrypted(raw: &[u8], readers: &[&Cert]) -> Vec<u8> {
    smime::dressed(raw, &smime::encrypt(&smime::entity(raw), &readers.iter().copied().cloned().collect::<Vec<_>>()).unwrap())
}

/// Whether these words lie open in any file of a folder.
fn lies_open(folder: &Path, words: &str) -> bool {
    std::fs::read_dir(folder).unwrap().flatten().any(|entry| {
        let path = entry.path();
        if path.is_dir() { lies_open(&path, words) } else { std::fs::read(&path).unwrap().windows(words.len()).any(|own| own == words.as_bytes()) }
    })
}

impl World {
    fn line(&self, path: &str, subject: &str) -> Conversation {
        let lines = self.engine.store().list(&Listing::of(Place::Folder(self.folder(path).id)), None, &HashSet::new(), 10_000).unwrap();
        lines.into_iter().find(|line| line.subject == subject).unwrap_or_else(|| panic!("no {subject} in {path}"))
    }

    /// What there is to know of a sealed message, once somebody comes to it.
    fn looked(&mut self, message: MessageId) -> Opened {
        self.engine.unseal(message);
        self.until("the seal to be looked at", |w| w.engine.store().opened(message).is_some());
        self.engine.store().opened(message).unwrap()
    }
}

#[test]
fn a_signed_message_is_read_at_once_and_checked_when_somebody_comes() {
    let ring = Arc::new(Ring::new());
    let now = oauth::now();
    let (jan, ola) = (ring.add("Jan", "jan@example.com", false), ring.add("Ola", "ola@example.com", false));
    let obcy = ring.make(&Wish { name: "Jan", email: "jan@example.com", kind: KeyKind::Rsa, usage: None, span: (now - 1000, now + 1000), vouched: false, own: false });
    let raw = |id: &str, subject: &str| mail(id, "Jan <jan@example.com>", subject, "Zapłać 100 zł");
    let mut w = world_with("signed", EVERYTHING, ring.clone(), |fake| {
        let mut state = fake.state();
        state.deliver("INBOX", &["\\Seen"], now - 5, signed(&ring, &jan, &raw("1", "Dobra")));
        state.deliver("INBOX", &["\\Seen"], now - 4, String::from_utf8(signed(&ring, &jan, &raw("2", "Zmieniona"))).unwrap().replace("100", "900"));
        state.deliver("INBOX", &["\\Seen"], now - 3, signed(&ring, &obcy, &raw("3", "Obca")));
        state.deliver("INBOX", &["\\Seen"], now - 2, signed(&ring, &ola, &raw("4", "Cudza")));
        state.deliver("INBOX", &["\\Seen"], now - 1, smime::tests::closed(MIXED.as_bytes(), &jan, now, &ring));
        state.deliver("INBOX", &["\\Seen"], now, raw("6", "Zwykła"));
    });
    w.filled(6);
    let ids = ["Dobra", "Zmieniona", "Obca", "Cudza", "Z plikiem", "Zwykła"].map(|subject| w.message("INBOX", subject));
    w.until("the texts", |w| ids.iter().all(|id| w.engine.store().body(*id).unwrap().is_some()));
    let store = w.engine.store();
    assert_eq!(ids.map(|id| store.message(id).unwrap().unwrap().seal), [Seal::Signed, Seal::Signed, Seal::Signed, Seal::Signed, Seal::Closed, Seal::None]);
    assert_eq!(store.body(ids[1]).unwrap().unwrap().text, "Zapłać 900 zł", "it can be read, whoever signed it");
    assert!(ids.iter().all(|id| store.opened(*id).is_none()), "nobody has asked");

    let [good, changed, strange, other, closed] = [0, 1, 2, 3, 4].map(|n| w.looked(ids[n]).signed.unwrap());
    assert_eq!((good.standing, &good.certs[0]), (Standing::Good, &jan));
    assert!(good.at.is_some_and(|at| (now - 60..now + 60).contains(&at)));
    assert_eq!((changed.standing, strange.standing), (Standing::Changed, Standing::Distrusted(Distrust::Issuer)));
    assert_eq!((other.standing, &other.certs[0]), (Standing::Another, &ola));
    assert_eq!(closed.standing, Standing::Good);
    // Answers can be encrypted for a sender who can be believed, and for no other.
    let store = w.engine.store();
    let kept = |email: &str| store.certificates(email).unwrap().into_iter().flatten().collect::<Vec<_>>();
    assert_eq!((kept("Jan@Example.com"), kept("ola@example.com")), (vec![jan.clone()], vec![]));

    // The file inside a signature is there as if nobody had signed it.
    let line = w.line("INBOX", "Z plikiem");
    assert_eq!((line.seal, line.attachments), (Seal::Closed, true));
    let file = store.files(ids[4]).unwrap().remove(0);
    assert_eq!((file.name.as_str(), file.path.as_ref()), ("umowa.pdf", None));
    w.engine.fetch_file(file.id).unwrap();
    w.until("the file", |w| w.engine.store().file(file.id).unwrap().unwrap().path.is_some());
    assert_eq!(std::fs::read(w.engine.store().file(file.id).unwrap().unwrap().path.unwrap()).unwrap(), [0, 1, 2, 255]);

    // Checked once, it is only judged again after that, for which nothing has to come.
    w.settled();
    let heard = w.fake.state().log.len();
    w.engine.store().forget_opened(ids[0]);
    assert_eq!(w.looked(ids[0]).signed.unwrap().standing, Standing::Good);
    assert!(!w.fake.state().log[heard..].iter().any(|line| line.contains("FETCH")), "{:?}", &w.fake.state().log[heard..]);
}

#[test]
fn an_encrypted_message_lies_open_only_in_memory() {
    let ring = Arc::new(Ring::new());
    let (me, jan) = (ring.add("Me", "me@example.com", true), ring.add("Jan", "jan@example.com", false));
    let now = oauth::now();
    // The subject is said inside as well, as some programs do.
    let words = [b"Subject: Prawdziwy temat\r\n", &smime::entity(MIXED.as_bytes())[..]].concat();
    let words = smime::sign(&words, &jan, &[], None, now, &*ring).unwrap();
    let sealed = smime::dressed(MIXED.as_bytes(), &smime::encrypt(&words, &[me.clone(), jan.clone()]).unwrap());
    let mut w = world_with("encrypted", EVERYTHING, ring.clone(), |fake| {
        let mut state = fake.state();
        state.deliver("INBOX", &["\\Seen"], now - 1, sealed);
        state.deliver("INBOX", &["\\Seen"], now, encrypted(&mail("2", "Jan <jan@example.com>", "Nie dla mnie", "ściśle tajne"), &[&jan]));
    });
    w.filled(2);
    let [own, other] = ["Z plikiem", "Nie dla mnie"].map(|subject| w.message("INBOX", subject));
    w.until("both to be here", |w| [own, other].iter().all(|id| w.engine.store().message(*id).unwrap().unwrap().body == BodyState::Sealed));
    let line = w.line("INBOX", "Z plikiem");
    assert_eq!((line.seal, line.snippet.as_str(), line.attachments), (Seal::Encrypted, "", false));
    assert!(w.engine.store().body(own).unwrap().is_none() && w.engine.store().files(own).unwrap().is_empty());

    // Whoever asks for its text gets it opened.
    w.engine.fetch_body(own).unwrap();
    w.until("the open message", |w| w.seen.contains(&Event::Body(own)));
    let opened = w.engine.store().opened(own).unwrap();
    let from = opened.signed.clone().unwrap();
    assert_eq!((opened.is_open(), &opened.failure, from.standing, &from.certs[0]), (true, &None, Standing::Good, &jan));
    assert_eq!(w.engine.store().body(own).unwrap().unwrap().text.trim(), "W załączniku");
    assert_eq!(w.engine.store().subject_outside(own).unwrap().as_deref(), Some("Z plikiem"));
    let line = w.line("INBOX", "Prawdziwy temat");
    assert_eq!((line.snippet.as_str(), line.attachments, line.messages), ("W załączniku", true, vec![own]));
    let file = w.engine.store().files(own).unwrap().remove(0);
    assert!(file.id < 0 && file.path.is_none());
    w.engine.fetch_file(file.id).unwrap();
    w.until("the file", |w| w.seen.iter().any(|event| matches!(event, Event::File(id, Ok(_)) if *id == file.id)));
    let path = w.engine.store().file(file.id).unwrap().unwrap().path.unwrap();
    assert_eq!((std::fs::read(&path).unwrap(), path.file_name().unwrap().to_str()), (vec![0, 1, 2, 255], Some("umowa.pdf")));
    for words in ["załączniku", "Prawdziwy temat", "umowa.pdf"] {
        assert!(!lies_open(&w.home, words), "{words} is on the disk");
    }

    // The file counts for the whole conversation, also when an answer to it is the newest.
    w.fake.state().deliver("INBOX", &["\\Seen"], now + 1, "From: jan@example.com\r\nSubject: Re: Z plikiem\r\nMessage-ID: <later@test>\r\nReferences: <file@test>\r\n\r\nDotarło?\r\n");
    w.engine.refresh();
    w.until("the answer", |w| w.list("INBOX").contains(&"Re: Z plikiem".to_string()));
    let line = w.line("INBOX", "Re: Z plikiem");
    assert_eq!((line.seal, line.attachments, line.messages.len()), (Seal::None, true, 2));

    // Somebody else's stays closed and says why, each time it is asked.
    assert_eq!(w.looked(other), Opened::failed(Error::Refused(Reason::NoKey.into())));
    assert!(w.engine.store().body(other).unwrap().is_none());

    // The next time it is opened from this computer, whatever became of the network; and the file is gone until then.
    w.settled();
    w.engine.close(Duration::from_secs(5));
    assert!(!path.exists());
    (w.engine, w.news) = Engine::open(&w.home, w.secrets.clone(), ring.clone(), Apps::default(), Options::default()).unwrap();
    w.engine.set_offline(true);
    assert_eq!((w.engine.store().opened(own), w.engine.store().body(own).unwrap(), w.list("INBOX").contains(&"Re: Z plikiem".to_string())), (None, None, true));
    assert!(w.looked(own).is_open());
}

#[test]
fn the_words_of_an_opened_message_can_be_searched_if_the_user_wants_that() {
    let ring = Arc::new(Ring::new());
    let me = ring.add("Me", "me@example.com", true);
    let mut w = world_with("sealed-words", EVERYTHING, ring, |fake| {
        fake.state().deliver("INBOX", &["\\Seen"], oauth::now(), encrypted(&mail("1", "Jan <jan@example.com>", "List", "Skarb jest pod jabłonią"), &[&me]));
    });
    w.filled(1);
    let message = w.message("INBOX", "List");
    let found = |w: &World| w.engine.store().list(&Listing::of(Place::Search { query: "jabłonią".into(), scope: Scope::default() }), None, &HashSet::new(), 10).unwrap().len();
    assert!(w.looked(message).is_open());
    assert_eq!(found(&w), 0);
    w.options(|options| options.search_sealed = true);
    w.until("the words of what lies open", |w| found(w) == 1);
    w.options(|options| options.search_sealed = false);
    w.until("the words to be forgotten", |w| found(w) == 0);
    w.engine.store().forget_opened(message);
    w.options(|options| options.search_sealed = true);
    assert!(w.looked(message).is_open());
    assert_eq!(found(&w), 1, "and from then on as they are opened");
    // What is done without the user goes by what the disk has, which nobody can read.
    let (closed, body) = w.engine.store().kept(message).unwrap().unwrap();
    assert_eq!((closed.body, closed.snippet.as_str(), body), (BodyState::Sealed, "", None));
    let mut forward = rule(&[(What::Subject, Test::Contains, "List")], vec![Action::Forward { to: vec![Address::new("", "ola@example.com")], text: "Patrz".into() }]);
    w.engine.save_rule(&mut forward).unwrap();
    w.engine.apply_rules(&[message]).unwrap();
    w.until("the message forwarded", |w| w.fake.state().sent.len() == 1);
    let sent = crate::mime::Whole::parse(w.fake.state().sent[0].raw.clone()).unwrap();
    assert!(sent.body().text.contains("Patrz") && !sent.body().text.contains("Skarb"), "{}", sent.body().text);
}

#[test]
fn a_seal_that_needs_the_server_waits_for_it() {
    let ring = Arc::new(Ring::new());
    let jan = ring.add("Jan", "jan@example.com", false);
    let mut w = world_with("sealed-offline", EVERYTHING, ring.clone(), |fake| {
        fake.state().deliver("INBOX", &["\\Seen"], oauth::now(), signed(&ring, &jan, &mail("1", "Jan <jan@example.com>", "Podpisana", "x")));
    });
    w.filled(1);
    let message = w.message("INBOX", "Podpisana");
    w.until("the text", |w| w.engine.store().body(message).unwrap().is_some());
    w.settled();
    w.engine.set_offline(true);
    w.until("rest", |w| w.engine.status(w.account) == Status::Paused);
    assert_eq!(w.looked(message), Opened::failed(Error::Paused));
    w.seen.clear();
    w.engine.set_offline(false);
    w.until("a word that it can be tried again", |w| w.seen.contains(&Event::Body(message)));
    assert_eq!(w.engine.store().opened(message), None);
    assert_eq!(w.looked(message).signed.unwrap().standing, Standing::Good);
}

#[test]
fn mail_goes_out_signed_and_encrypted_and_names_nobody_in_secret() {
    let ring = Arc::new(Ring::new());
    let me = ring.add("Me", "me@example.com", true);
    let [jan, ola, ewa] = ["jan", "ola", "ewa"].map(|name| ring.add(name, &format!("{name}@example.com"), false));
    let mut w = world_with("sealed-out", EVERYTHING, ring.clone(), |_| {});
    w.until("the account", |w| w.engine.status(w.account) == Status::Online);
    let to = |name: &str| Address::new("", format!("{name}@example.com"));
    let mut draft = Draft {
        account: w.account,
        from: Address::new("Me", "me@example.com"),
        to: vec![to("jan")],
        cc: vec![to("ola")],
        bcc: vec![to("ewa")],
        subject: "Umowa".into(),
        text: "Hasło to jabłoń.".into(),
        sign: Some(true),
        ..Draft::default()
    };
    std::fs::write(w.home.join("plan.txt"), "tajny plan").unwrap();
    draft.files = vec![w.engine.attach(&w.home.join("plan.txt")).unwrap()];
    assert_eq!(w.engine.means("me@example.com", &[to("jan"), to("ewa")]).unwrap(), Means { signer: Some(me.clone()), reader: Some(me.clone()), missing: vec![] });
    assert_eq!(w.engine.means("me@example.com", &[to("nikt"), to("ewa")]).unwrap().missing, [to("nikt")]);
    let nobody = w.engine.means("inny@example.com", &[to("jan")]).unwrap();
    assert!(!nobody.can_sign() && !nobody.can_encrypt());

    // Signed alone it is one message for everybody.
    let mut open = draft.clone();
    w.engine.send(&mut open, oauth::now()).unwrap();
    w.until("the signed message to leave", |w| w.seen.contains(&Event::Sent(open.id)));
    let sent = w.fake.state().sent.remove(0);
    assert_eq!((sent.to.len(), w.fake.state().sent.len()), (3, 0));
    let found = smime::unseal(&sent.raw, &*ring).unwrap().unwrap();
    assert_eq!((found.encrypted, found.signature.unwrap().check), (false, smime::Check::Holds));
    let shown = String::from_utf8_lossy(&sent.raw).into_owned();
    assert!(shown.contains("multipart/signed") && !shown.contains("ewa@") && !shown.contains("Bcc:"), "{shown}");

    // Encrypted, whoever gets it in secret gets one of their own, and the others cannot tell.
    draft.encrypt = Some(true);
    draft.files = vec![w.engine.attach(&w.home.join("plan.txt")).unwrap()];
    w.engine.send(&mut draft, oauth::now()).unwrap();
    w.until("the encrypted message to leave", |w| w.seen.contains(&Event::Sent(draft.id)));
    let sent = w.fake.state().sent.clone();
    assert_eq!(sent.iter().map(|own| own.to.clone()).collect::<Vec<_>>(), [vec!["jan@example.com".to_string(), "ola@example.com".to_string()], vec!["ewa@example.com".to_string()]]);
    let opens = |raw: &[u8], cert: &Cert| smime::unseal(raw, &ring.at(cert)).ok().flatten();
    let readers = |raw: &[u8]| [&me, &jan, &ola, &ewa].map(|cert| opens(raw, cert).is_some());
    assert_eq!((readers(&sent[0].raw), readers(&sent[1].raw)), ([true, true, true, false], [false, false, false, true]));
    for own in &sent {
        let shown = String::from_utf8_lossy(&own.raw).into_owned();
        assert!(shown.contains("Subject: Umowa") && !shown.contains("Bcc:") && !shown.contains("plan.txt") && !shown.contains("multipart"), "{shown}");
    }
    let found = opens(&sent[1].raw, &ewa).unwrap();
    assert_eq!((found.encrypted, found.signature.unwrap().check), (true, smime::Check::Holds));
    let whole = crate::mime::Whole::parse(found.message.unwrap()).unwrap();
    assert_eq!((whole.body().text.trim(), whole.attachments()[0].1.as_slice()), ("Hasło to jabłoń.", &b"tajny plan"[..]));

    // The user can read what they sent, and whom they sent it to.
    w.until("the copies", |w| w.fake.state().listing("Sent").len() == 2 && w.total("Sent") == 2);
    w.settled();
    let filed = w.fake.state().folder("Sent").items.iter().map(|item| item.raw.clone()).find(|raw| String::from_utf8_lossy(raw).contains("enveloped-data")).unwrap();
    assert!(readers(&filed)[0] && String::from_utf8_lossy(&filed).contains("Bcc: <ewa@example.com>"));
    let own = w.engine.store().list(&Listing::of(Place::Folder(w.folder("Sent").id)), None, &HashSet::new(), 10).unwrap();
    let own = own.into_iter().flat_map(|line| line.messages).find(|id| w.engine.store().message(*id).unwrap().unwrap().seal == Seal::Encrypted).unwrap();
    assert!(w.looked(own).is_open());
    assert_eq!(w.engine.store().body(own).unwrap().unwrap().text.trim(), "Hasło to jabłoń.");
}

#[test]
fn a_message_that_cannot_be_encrypted_for_everybody_stays_here() {
    let ring = Arc::new(Ring::new());
    ring.add("Me", "me@example.com", true);
    ring.add("Jan", "jan@example.com", false);
    let mut w = world_with("sealed-missing", EVERYTHING, ring, |_| {});
    w.until("the account", |w| w.engine.status(w.account) == Status::Online);
    let to = ["jan@example.com", "ktos@example.com"].map(|email| Address::new("", email)).to_vec();
    let mut draft = Draft { account: w.account, from: Address::new("Me", "me@example.com"), to, subject: "x".into(), text: "y".into(), encrypt: Some(true), ..Draft::default() };
    w.engine.send(&mut draft, oauth::now()).unwrap();
    let missing = Error::Refused(Reason::NoCertificate("ktos@example.com".into()).into());
    w.until("the refusal", |w| w.seen.contains(&Event::Unsent(draft.id, missing.clone())));
    assert_eq!((w.fake.state().sent.len(), w.engine.store().outbox().unwrap()[0].state), (0, DraftState::Failed));
}

#[test]
fn a_draft_to_be_encrypted_does_not_lie_open_on_the_server() {
    let ring = Arc::new(Ring::new());
    ring.add("Me", "me@example.com", true);
    let mut w = world_with("sealed-draft", EVERYTHING, ring.clone(), |_| {});
    w.until("the account", |w| w.engine.status(w.account) == Status::Online);
    let mut draft = Draft { account: w.account, from: Address::new("Me", "me@example.com"), subject: "Szkic".into(), text: "tajne".into(), sign: Some(true), encrypt: Some(true), ..Draft::default() };
    w.engine.keep_draft(&mut draft).unwrap();
    w.until("the draft on the server", |w| w.fake.state().listing("Drafts") == ["Szkic \\Draft \\Seen"]);
    let raw = w.fake.state().folder("Drafts").items[0].raw.clone();
    let found = smime::unseal(&raw, &*ring).unwrap().unwrap();
    assert!(found.encrypted && found.signature.is_none(), "the key to sign with is asked for once, when it leaves");
    w.settled();
    let line = w.line("Drafts", "Szkic");
    assert_eq!((line.seal, w.engine.store().draft_of(line.messages[0]).unwrap().map(|own| own.draft.id)), (Seal::Encrypted, Some(draft.id)));
    // Without the user's certificate only a note goes there, and the words stay here.
    draft.from.email = "inny@example.com".into();
    w.engine.keep_draft(&mut draft).unwrap();
    w.until("the note on the server", |w| w.fake.state().folder("Drafts").items.iter().any(|item| String::from_utf8_lossy(&item.raw).contains("inny@")) && w.fake.state().listing("Drafts").len() == 1);
    let raw = w.fake.state().folder("Drafts").items[0].raw.clone();
    let shown = crate::mime::Whole::parse(raw).unwrap().body().text;
    assert!(shown.contains("only be read on the computer") && !shown.contains("tajne"), "{shown}");
    w.settled();
    let line = w.line("Drafts", "Szkic");
    assert_eq!(w.engine.store().draft_of(line.messages[0]).unwrap().map(|own| own.draft.text).as_deref(), Some("tajne"));
}

#[test]
fn files_leave_a_sealed_message_and_a_rule_forwards_what_is_in_it() {
    let ring = Arc::new(Ring::new());
    let (me, jan) = (ring.add("Me", "me@example.com", true), ring.add("Jan", "jan@example.com", false));
    let now = oauth::now();
    let mut w = world_with("sealed-strip", EVERYTHING, ring.clone(), |fake| {
        let mut state = fake.state();
        state.deliver("INBOX", &["\\Seen"], now - 2, signed(&ring, &jan, MIXED.replace("file@test", "a@test").replace("Z plikiem", "Podpisana").as_bytes()));
        state.deliver("INBOX", &["\\Seen"], now - 1, encrypted(MIXED.replace("file@test", "b@test").replace("Z plikiem", "Szyfrowana").as_bytes(), &[&me]));
    });
    w.filled(2);
    let raw = |w: &World, subject: &str| {
        let mut state = w.fake.state();
        state.folder("INBOX").items.iter().map(|item| item.raw.clone()).find(|raw| String::from_utf8_lossy(raw).contains(subject)).unwrap()
    };
    let before = raw(&w, "Szyfrowana");
    let sealed = w.message("INBOX", "Szyfrowana");
    w.until("it to be here", |w| w.engine.store().message(sealed).unwrap().unwrap().body == BodyState::Sealed);
    w.engine.remove_files(w.message("INBOX", "Podpisana"), "Usunięto {name}").unwrap();
    w.until("the signed one without its file", |w| !String::from_utf8_lossy(&raw(w, "Podpisana")).contains("AAEC/w=="));
    assert_eq!(smime::unseal(&raw(&w, "Podpisana"), &*ring), Ok(None), "it is not what was signed any more");
    // An encrypted one has to lie open first.
    assert!(w.looked(sealed).is_open());
    w.engine.remove_files(sealed, "Usunięto {name}").unwrap();
    w.until("the encrypted one without its file", |w| w.fake.state().folder("INBOX").items.len() == 2 && raw(w, "Szyfrowana") != before);
    let found = smime::unseal(&raw(&w, "Szyfrowana"), &*ring).unwrap().unwrap();
    let whole = crate::mime::Whole::parse(found.message.unwrap()).unwrap();
    assert!(found.encrypted && !whole.body().text.is_empty() && whole.attachments().iter().all(|(file, _)| file.name != "umowa.pdf"), "{:?}", whole.body().text);

    // What stands inside a signature is what a rule forwards, with its files.
    let mut forward = rule(&[(What::Subject, Test::Contains, "Zamknięta")], vec![Action::Forward { to: vec![Address::new("", "ola@example.com")], text: String::new() }]);
    w.engine.save_rule(&mut forward).unwrap();
    w.settled();
    let words = MIXED.replace("file@test", "c@test").replace("Z plikiem", "=?utf-8?q?Zamkni=C4=99ta?=");
    w.fake.state().deliver("INBOX", &[], now, smime::tests::closed(words.as_bytes(), &jan, now, &ring));
    w.until("the message forwarded", |w| w.fake.state().sent.len() == 1);
    let sent = crate::mime::Whole::parse(w.fake.state().sent[0].raw.clone()).unwrap();
    assert!(sent.body().text.contains("W załączniku"), "{}", sent.body().text);
    assert_eq!(sent.attachments().iter().map(|(file, bytes)| (file.name.as_str(), bytes.len())).collect::<Vec<_>>(), [("umowa.pdf", 4)]);
}
