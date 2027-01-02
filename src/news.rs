//! What mail does outside the window: a notification with its sound, the count on the Dock icon, and what rules ask for.

use betterletter_core::engine::Event;
use betterletter_core::store::{Change, Store};
use betterletter_core::{Flags, Message, MessageId, Place, Role};
use gpui_kit::{App, Entity};
use rust_i18n::t;

use crate::acts::Act;
use crate::notify::Note;
use crate::post::{self, Post};
use crate::settings::{Badge, Discard, Notify, Settings};
use crate::{downloads, notify, tr, windows};

/// More messages at once than this come as one notification.
const FEW: usize = 3;
const TAG: &str = "message:";

pub fn follow(post: &Entity<Post>, cx: &mut App) {
    cx.subscribe(post, |post, event: &Event, cx| match event {
        Event::Arrived(_, messages) => arrived(&post, messages, cx),
        Event::Elsewhere(_, messages) if cx.global::<Settings>().notify == Notify::All => arrived(&post, messages, cx),
        Event::Asked(_, asked) => {
            asked.sounds.iter().for_each(|sound| notify::play(sound));
            if asked.bounce {
                notify::bounce(cx);
            }
            tell(&messages(&post, &asked.notify, cx), cx);
        }
        Event::Reminded(ids) => {
            for message in messages(&post, ids, cx) {
                let title = t!("news.reminder", name = message.from.display()).to_string();
                notify::post(note(&message, title, cx), cx);
            }
            notify::play(&cx.global::<Settings>().sound);
        }
        _ => {}
    })
    .detach();
    count(post, cx);
    cx.observe(post, |post, cx| count(&post, cx)).detach();
    let counted = post.clone();
    cx.observe_global::<Settings>(move |cx| count(&counted, cx)).detach();
    #[cfg(all(target_os = "linux", not(any(test, feature = "driver"))))]
    cx.observe(post, |post, cx| settle(&post, cx)).detach();
    notify::listen(answered, cx);
}

/// Takes back what tells of mail the user has seen by now, here or on another computer.
#[cfg(all(target_os = "linux", not(any(test, feature = "driver"))))]
fn settle(post: &Entity<Post>, cx: &mut App) {
    for tag in notify::shown(cx) {
        let Some(id) = tag.strip_prefix(TAG).and_then(|id| id.parse::<MessageId>().ok()) else { continue };
        let message = post.read(cx).engine.store().message(id);
        if message.is_ok_and(|message| message.is_none_or(|message| !waits(&message))) {
            notify::take_back(&tag, cx);
        }
    }
}

/// Whether the user has yet to see it. A rule can tell of mail that it marked as read itself.
fn waits(message: &Message) -> bool {
    !message.flags.has(Flags::SEEN) || message.raised.is_some()
}

fn answered(tag: &str, action: Option<&str>, cx: &mut App) {
    let Some(id) = tag.strip_prefix(TAG).and_then(|id| id.parse::<MessageId>().ok()) else {
        return windows::with_main(cx, |_, _, _| {});
    };
    match action {
        Some("reply") => windows::with_main(cx, move |betterletter, window, cx| betterletter.answer_message(id, window, cx)),
        Some("read") => without_window(id, cx, |post, cx| post.read(cx).engine.change(&[id], Change::Add(Flags::SEEN)).map(|_| ())),
        Some("discard") => without_window(id, cx, |post, cx| {
            let role = if Act::discard(cx) == Act::Archive { Role::Archive } else { Role::Trash };
            post.read(cx).engine.shelve(&[id], role)?;
            if role == Role::Trash {
                downloads::deleted(&[id], cx);
            }
            Ok(())
        }),
        _ => windows::with_main(cx, move |betterletter, window, cx| betterletter.open_message(id, window, cx)),
    }
}

/// What a button on a notification does needs no window, and must not bring one up.
fn without_window(id: MessageId, cx: &mut App, run: impl FnOnce(&Entity<Post>, &mut App) -> betterletter_core::Result<()>) {
    let post = Post::of(cx);
    if let Err(error) = run(&post, cx) {
        eprintln!("betterletter: message {id}: {error}");
    }
}

fn count(post: &Entity<Post>, cx: &App) {
    let post = post.read(cx);
    let unread = match cx.global::<Settings>().badge {
        Badge::Inbox => post.count(&Place::Role(Role::Inbox)),
        // Mail that lies in the junk, the trash or in two places at once is not waiting for anyone.
        Badge::All => post.folders.iter().filter(|folder| matches!(folder.role, None | Some(Role::Inbox | Role::Archive))).map(|folder| folder.unread).sum(),
        Badge::Nothing => 0,
    };
    notify::set_badge(unread as usize);
}

fn messages(post: &Entity<Post>, ids: &[MessageId], cx: &App) -> Vec<Message> {
    let store = post.read(cx).engine.store();
    ids.iter().filter_map(|id| store.message(*id).ok().flatten()).collect()
}

/// Whether the settings want the user to hear of a message.
fn wanted(message: &Message, notify: Notify, store: &Store) -> bool {
    let from = &message.from.email;
    match notify {
        Notify::Inbox | Notify::All => true,
        Notify::Vips => store.sender(from).is_ok_and(|sender| sender.vip),
        Notify::Contacts => store.sender(from).is_ok_and(|sender| sender.vip || sender.known) || store.knows(from).unwrap_or(false),
        Notify::Nothing => false,
    }
}

fn arrived(post: &Entity<Post>, ids: &[MessageId], cx: &mut App) {
    let notify = cx.global::<Settings>().notify;
    let mut messages = messages(post, ids, cx);
    messages.retain(|message| wanted(message, notify, post.read(cx).engine.store()));
    if !messages.is_empty() {
        tell(&messages, cx);
        notify::play(&cx.global::<Settings>().sound);
    }
}

fn note(message: &Message, title: String, cx: &App) -> Note {
    let accounts = &Post::of(cx).read(cx).accounts;
    let account = accounts.iter().find(|account| accounts.len() > 1 && account.id == message.account).map(|account| account.email.clone());
    Note {
        tag: format!("{TAG}{}", message.id),
        title,
        lead: post::subject_of(&message.subject, message.seal).to_string(),
        text: post::start_of(&message.snippet, message.seal).to_string(),
        from: Some(message.from.display().to_string()),
        account,
        fades: waits(message),
        actions: actions(cx),
    }
}

fn actions(cx: &App) -> Vec<(&'static str, gpui_kit::SharedString)> {
    let discard = if cx.global::<Settings>().discard == Discard::Archive { tr!("command.archive") } else { tr!("command.trash") };
    vec![("reply", tr!("command.reply")), ("read", tr!("list.mark_read")), ("discard", discard)]
}

fn tell(messages: &[Message], cx: &mut App) {
    let Some(newest) = messages.iter().max_by_key(|message| message.date) else { return };
    if messages.len() > FEW {
        let names = messages.iter().map(|message| message.from.short().to_string()).fold(Vec::new(), |mut names, name| {
            if !names.contains(&name) {
                names.push(name);
            }
            names
        });
        let body = names.iter().take(FEW).cloned().collect::<Vec<_>>().join(", ");
        let title = t!("news.several", count = messages.len()).to_string();
        return notify::post(Note { tag: format!("{TAG}{}", newest.id), title, lead: String::new(), text: body, from: None, account: None, fades: waits(newest), actions: Vec::new() }, cx);
    }
    for message in messages {
        notify::post(note(message, message.from.display().to_string(), cx), cx);
    }
}
