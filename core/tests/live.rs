//! The engine against a real mail server on this computer, between two of its mailboxes. It moves and deletes mail, so
//! it takes nothing but `localhost`:
//!
//!     BETTERLETTER_LIVE="anna@example.org:password jan@example.org:password" BETTERLETTER_PORTS="993 143 465 587" \
//!         cargo test -p betterletter-core --test live -- --ignored --nocapture

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use betterletter_core::compose;
use betterletter_core::engine::{Apps, Engine, Event, Kept, Options, Side, Status, check};
use betterletter_core::keyring::Nobody;
use betterletter_core::secrets::Memory;
use betterletter_core::store::Change;
use betterletter_core::{Account, AccountId, Conversation, Draft, Error, Flags, Folder, Listing, MessageId, Place, Role, Scope, Security, Server, marks};

struct Desk {
    engine: Engine,
    news: async_channel::Receiver<Event>,
    seen: Vec<Event>,
    home: PathBuf,
}

impl Drop for Desk {
    fn drop(&mut self) {
        self.engine.close(Duration::from_secs(2));
        let _ = std::fs::remove_dir_all(&self.home);
    }
}

impl Desk {
    fn new(name: &str) -> Desk {
        let home = std::env::temp_dir().join(format!("betterletter-live-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let (engine, news) = Engine::open(&home, Arc::new(Memory::default()), Arc::new(Nobody), Apps::default(), Options::default()).unwrap();
        Desk { engine, news, seen: Vec::new(), home }
    }

    fn until<T>(&mut self, what: &str, mut done: impl FnMut(&mut Desk) -> Option<T>) -> T {
        let start = Instant::now();
        loop {
            while let Ok(event) = self.news.try_recv() {
                self.seen.push(event);
            }
            if let Some(found) = done(self) {
                println!("  {what}: {} ms", start.elapsed().as_millis());
                return found;
            }
            if start.elapsed() > Duration::from_secs(40) {
                let accounts = self.engine.store().accounts().unwrap();
                panic!("no {what}; {:?}; last events {:?}", accounts.iter().map(|account| self.engine.status(account.id)).collect::<Vec<_>>(), self.seen.iter().rev().take(12).collect::<Vec<_>>());
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn settled(&mut self, what: &str) {
        self.until(what, |desk| {
            let store = desk.engine.store();
            store.accounts().unwrap().iter().all(|account| desk.engine.status(account.id) == Status::Online && store.unsettled(account.id).unwrap().is_empty()).then_some(())
        });
    }

    fn folder(&self, account: AccountId, role: Role) -> Option<Folder> {
        self.engine.store().folders().unwrap().into_iter().find(|folder| folder.account == account && folder.role == Some(role))
    }

    fn list(&self, place: &Place) -> Vec<Conversation> {
        self.engine.store().list(&Listing::of(place.clone()), None, &HashSet::new(), 1000).unwrap()
    }

    fn inside(&self, account: AccountId, role: Role) -> Vec<Conversation> {
        self.folder(account, role).map(|folder| self.list(&Place::Folder(folder.id))).unwrap_or_default()
    }

    fn find(&self, account: AccountId, role: Role, subject: &str) -> Option<MessageId> {
        self.inside(account, role).into_iter().find(|line| line.subject == subject).map(|line| line.messages[0])
    }
}

#[test]
#[ignore = "needs a mail server on this computer"]
fn two_mailboxes_of_a_real_server() {
    let people: Vec<(String, String)> = std::env::var("BETTERLETTER_LIVE")
        .expect("BETTERLETTER_LIVE")
        .split_whitespace()
        .map(|entry| entry.split_once(':').unwrap())
        .map(|(email, password)| (email.into(), password.into()))
        .collect();
    let ports: Vec<u16> = std::env::var("BETTERLETTER_PORTS").expect("BETTERLETTER_PORTS").split_whitespace().map(|port| port.parse().unwrap()).collect();
    let [(anna, anna_password), (jan, jan_password)] = &people[..] else { panic!("two mailboxes") };
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();

    println!("sign-in");
    let server = |port, security| Server::new("localhost", port, security, "");
    let of = |email: &str, name: &str, imap, smtp| Account { email: email.into(), name: name.into(), imap, smtp, ..Account::default() };
    let mut anna = of(anna, "Anna Nowak", server(ports[0], Security::Tls), server(ports[3], Security::StartTls));
    let mut jan = of(jan, "Jan Kowalski", server(ports[1], Security::StartTls), server(ports[2], Security::Tls));
    // The certificate is the server's own, so the user has to look at it first.
    match check(&anna, &Kept::Password(anna_password.clone())) {
        Err((Side::Incoming, Error::Certificate(certificate))) => {
            println!("  asks about {certificate:?}");
            anna.accepted = vec![certificate.fingerprint.clone()];
            jan.accepted = vec![certificate.fingerprint];
        }
        Ok(_) => println!("  the certificate is a trusted one"),
        other => panic!("{other:?}"),
    }
    assert!(matches!(check(&anna, &Kept::Password("wrong".into())), Err((Side::Incoming, Error::SignIn(_)))));
    let anna = check(&anna, &Kept::Password(anna_password.clone())).unwrap();
    let jan = check(&jan, &Kept::Password(jan_password.clone())).unwrap();
    println!("  signs in as {} and {}", anna.imap.user, jan.imap.user);

    println!("first sync");
    let mut desk = Desk::new("one");
    let from = desk.engine.add_account(&anna, &Kept::Password(anna_password.clone())).unwrap();
    let to = desk.engine.add_account(&jan, &Kept::Password(jan_password.clone())).unwrap();
    let (anna, jan) = (Account { id: from, ..anna }, Account { id: to, ..jan });
    desk.until("both online", |desk| (desk.engine.status(from) == Status::Online && desk.engine.status(to) == Status::Online).then_some(()));
    desk.until("both inboxes", |desk| (desk.folder(from, Role::Inbox)?.complete && desk.folder(to, Role::Inbox)?.complete).then_some(()));
    for folder in desk.engine.store().folders().unwrap() {
        println!("    {} {:?} {:?} {} of {}", folder.account, folder.path, folder.role, folder.unread, folder.total);
    }

    println!("a message with a file");
    let subject = format!("Umowa na żółty wóz {stamp}");
    let bytes: Vec<u8> = (0..200_000u32).map(|n| (n * 7 % 251) as u8).collect();
    let mut draft = Draft {
        account: from,
        from: anna.identities()[0].clone(),
        to: vec![jan.identities()[0].clone()],
        subject: subject.clone(),
        text: marks::typed("Cześć Janie,\n\nw załączniku **umowa**. Zobacz też https://example.org/umowa\n\n- pierwszy punkt\n- drugi punkt\n\nAnna"),
        files: vec![desk.engine.attach_bytes("Umowa żółta.pdf", &bytes).unwrap()],
        ..Draft::default()
    };
    desk.engine.keep_draft(&mut draft).unwrap();
    desk.until("the draft on the server", |desk| {
        let folder = desk.folder(from, Role::Drafts)?;
        (desk.engine.store().uploads(from, i64::MAX).unwrap().is_empty() && !desk.engine.store().uids(folder.id, 0).unwrap().is_empty()).then_some(())
    });
    desk.engine.send(&mut draft, 0).unwrap();
    desk.until("sent", |desk| desk.seen.iter().any(|event| matches!(event, Event::Sent(_))).then_some(()));
    let got = desk.until("arrived by push", |desk| {
        let arrived = desk.seen.iter().any(|event| matches!(event, Event::Arrived(account, messages) if *account == to && !messages.is_empty()));
        desk.find(to, Role::Inbox, &subject).filter(|_| arrived)
    });
    let body = desk.until("its text", |desk| desk.engine.store().body(got).unwrap());
    assert!(body.html.as_ref().is_some_and(|html| html.contains("<strong>umowa</strong>") || html.contains("<b>umowa</b>")), "{body:?}");
    assert!(body.text.contains("drugi punkt"), "{}", body.text);
    let file = desk.until("its file's name", |desk| desk.engine.store().files(got).unwrap().into_iter().next());
    assert_eq!(file.name, "Umowa żółta.pdf");
    desk.engine.fetch_file(file.id).unwrap();
    let path = desk.until("the file", |desk| {
        desk.seen.iter().find_map(|event| match event {
            Event::File(id, Ok(path)) if *id == file.id => Some(path.clone()),
            Event::File(id, Err(error)) if *id == file.id => panic!("{error}"),
            _ => None,
        })
    });
    assert_eq!(std::fs::read(path).unwrap(), bytes);
    desk.until("one copy in Sent, no draft", |desk| {
        (desk.inside(from, Role::Sent).iter().filter(|line| line.subject == subject).count() == 1 && desk.find(from, Role::Drafts, &subject).is_none()).then_some(())
    });

    println!("an answer");
    let message = desk.engine.store().message(got).unwrap().unwrap();
    let mut answer = compose::reply(&message, &body, &jan, false, "On Monday, Anna wrote:".into());
    answer.text = "Dziękuję, *podpisuję*.".into();
    desk.engine.send(&mut answer, 0).unwrap();
    let thread = desk.until("the answer in Anna's inbox", |desk| {
        let id = desk.find(from, Role::Inbox, &format!("Re: {subject}")).or_else(|| desk.find(from, Role::Inbox, &subject))?;
        Some(desk.engine.store().message(id).unwrap()?.thread)
    });
    let inbox = desk.folder(from, Role::Inbox).unwrap();
    desk.until("one conversation", |desk| (desk.engine.store().conversation(thread, &Place::Folder(inbox.id)).unwrap().len() == 2).then_some(()));
    desk.settled("rest");
    assert!(desk.engine.store().message(got).unwrap().unwrap().flags.has(Flags::ANSWERED));

    println!("another computer sees the same");
    let mut other = Desk::new("two");
    let there = other.engine.add_account(&jan, &Kept::Password(jan_password.clone())).unwrap();
    let copy = other.until("the message there", |desk| desk.find(there, Role::Inbox, &subject));
    assert!(other.engine.store().message(copy).unwrap().unwrap().flags.has(Flags::ANSWERED));
    other.settled("rest there");
    desk.engine.change(&[got], Change::Add(Flags::SEEN)).unwrap();
    desk.engine.change(&[got], Change::Add(Flags::STARRED)).unwrap();
    other.until("read and starred there", |desk| {
        let flags = desk.engine.store().message(copy).unwrap()?.flags;
        (flags.has(Flags::SEEN) && flags.has(Flags::STARRED)).then_some(())
    });
    other.engine.shelve(&[copy], Role::Archive).unwrap();
    other.settled("archived there");
    desk.until("gone from the inbox here", |desk| desk.find(to, Role::Inbox, &subject).is_none().then_some(()));
    desk.engine.refresh();
    let archived = desk.until("in the archive here", |desk| desk.find(to, Role::Archive, &subject));
    println!("    the archive is {:?}", desk.folder(to, Role::Archive).unwrap().path);

    println!("back, junk, trash and undo");
    desk.engine.shelve(&[archived], Role::Inbox).unwrap();
    desk.settled("moved back");
    let undo = desk.engine.shelve(&[archived], Role::Trash).unwrap();
    desk.settled("in the trash");
    other.engine.refresh();
    other.until("in the trash there", |desk| desk.find(there, Role::Trash, &subject));
    desk.engine.undo(&undo).unwrap();
    desk.settled("undone");
    assert!(desk.find(to, Role::Inbox, &subject).is_some());

    println!("search on the server");
    desk.engine.search(&format!("from:anna {stamp}"), &Scope { account: Some(to), ..Scope::default() }).unwrap();
    desk.until("the hit", |desk| desk.seen.iter().any(|event| matches!(event, Event::Found { messages, .. } if messages.contains(&archived))).then_some(()));
    desk.until("the end of the search", |desk| {
        let failed: Vec<_> = desk
            .seen
            .iter()
            .filter_map(|event| match event {
                Event::Found { failure: Some(failure), .. } => Some(failure.clone()),
                _ => None,
            })
            .collect();
        assert!(failed.is_empty(), "{failed:?}");
        desk.seen.iter().any(|event| matches!(event, Event::Found { done: true, .. })).then_some(())
    });

    println!("folders");
    let name = format!("Faktury żółte {stamp}");
    let folder = desk.engine.make_folder(to, None, &name).unwrap();
    desk.engine.change(&[archived], Change::Move(folder)).unwrap();
    desk.settled("a new folder with a message");
    other.engine.refresh();
    other.until("the folder there", |desk| {
        let folder = desk.engine.store().folders().unwrap().into_iter().find(|folder| folder.name == name)?;
        desk.engine.look(&Place::Folder(folder.id)).unwrap();
        (folder.total == 1).then_some(())
    });
    let renamed = format!("Rachunki {stamp}");
    desk.engine.rename_folder(folder, &renamed).unwrap();
    desk.until("the new name", |desk| desk.engine.store().folder(folder).unwrap().filter(|folder| folder.name == renamed));
    desk.settled("rest");
    desk.engine.remove_folder(folder).unwrap();
    desk.until("no folder", |desk| desk.engine.store().folder(folder).unwrap().is_none().then_some(()));
    desk.until("its message in the trash", |desk| desk.find(to, Role::Trash, &subject));
    let trash = desk.folder(to, Role::Trash).unwrap();
    desk.engine.empty_folder(trash.id).unwrap();
    desk.until("an empty trash", |desk| (desk.folder(to, Role::Trash)?.total == 0 && desk.inside(to, Role::Trash).is_empty()).then_some(()));
    desk.settled("rest");

    println!("a wrong address");
    let mut lost = Draft {
        account: from,
        from: anna.identities()[0].clone(),
        to: vec![betterletter_core::Address { name: String::new(), email: format!("nobody-{stamp}@example.org") }],
        subject: "Nikt".into(),
        text: "?".into(),
        ..Draft::default()
    };
    desk.engine.send(&mut lost, 0).unwrap();
    let error = desk.until("the refusal", |desk| {
        desk.seen.iter().find_map(|event| match event {
            Event::Unsent(_, error) => Some(error.to_string()),
            _ => None,
        })
    });
    println!("    {error}");
    let refused: Vec<_> = desk.seen.iter().chain(&other.seen).filter(|event| matches!(event, Event::Refused(..))).collect();
    assert!(refused.is_empty(), "{refused:?}");
}

/// How long the first sync of a full mailbox takes, and how fast its list then reads.
#[test]
#[ignore = "needs a mail server on this computer with some thousands of messages"]
fn a_full_mailbox() {
    let entry = std::env::var("BETTERLETTER_LIVE").expect("BETTERLETTER_LIVE");
    let (email, password) = entry.split_whitespace().next().and_then(|entry| entry.split_once(':')).unwrap();
    let ports: Vec<u16> = std::env::var("BETTERLETTER_PORTS").expect("BETTERLETTER_PORTS").split_whitespace().map(|port| port.parse().unwrap()).collect();
    let mut account = Account { email: email.into(), imap: Server::new("localhost", ports[0], Security::Tls, ""), smtp: Server::new("localhost", ports[2], Security::Tls, ""), ..Account::default() };
    let kept = Kept::Password(password.into());
    if let Err((_, Error::Certificate(certificate))) = check(&account, &kept) {
        account.accepted = vec![certificate.fingerprint];
    }
    let account = check(&account, &kept).unwrap();
    let mut desk = Desk::new("full");
    let id = desk.engine.add_account(&account, &kept).unwrap();
    desk.until("the first messages", |desk| (!desk.inside(id, Role::Inbox).is_empty()).then_some(()));
    desk.until("the whole window", |desk| {
        let inbox = desk.folder(id, Role::Inbox)?;
        let here = desk.engine.store().count(inbox.id).unwrap();
        (here as u32 >= inbox.total.min(2000)).then(|| println!("    {here} of {}", inbox.total))
    });
    let inbox = desk.folder(id, Role::Inbox).unwrap();
    desk.until("the newest 1000 texts", |desk| desk.engine.store().bodiless(inbox.id, 1000, 10).unwrap().is_empty().then_some(()));
    while desk.engine.load_older(&Place::Folder(inbox.id)).unwrap() {
        desk.settled("older ones");
    }
    println!("    {} here", desk.engine.store().count(inbox.id).unwrap());
    for place in [Place::Folder(inbox.id), Place::Role(Role::Inbox), Place::Search { query: "faktura raport".into(), scope: Scope::default() }] {
        let start = Instant::now();
        let lines = desk.engine.store().list(&Listing::of(place.clone()), None, &HashSet::new(), 300).unwrap();
        println!("  300 lines of {place:?}: {} in {:.1} ms", lines.len(), start.elapsed().as_secs_f64() * 1000.);
    }
}
