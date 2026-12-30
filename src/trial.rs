//! The whole app on the sample accounts: clicks and keys go in, and what its windows show and the servers get comes out.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Arc, MutexGuard};
use std::time::{Duration, Instant};

use betterletter_core::engine::{Engine, Status};
use betterletter_core::fake::{EVERYTHING, Fake, Pop};
use betterletter_core::{Conversation, Listing, Place, Role, marks};
use gpui_kit::test::{ElementSnapshot, TestEventExt as _, TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Bounds, ClipboardItem, ElementId, Entity, ExternalPaths, FileDropEvent, Image, ImageFormat, MouseButton, Pixels, PlatformInput, Point, Role as Purpose,
    ScrollDelta, ScrollEvent, SystemNotificationResponse, TestAppContext, Window, point, px, size,
};

use crate::crash::Crash;
use crate::post::Post;
use crate::settings::{self, Notify, Reading, Settings};
use crate::update::{Release, Stage, Updates};
use crate::{demo, ui, windows};

/// How long anything may take on a computer that has other things to do.
const PATIENCE: Duration = Duration::from_secs(30);
/// The server of nowak.example, the last of the four.
const OWN: usize = 3;
const TEXT: &str = "Message text";

struct Trial {
    cx: TestAppContext,
    post: Entity<Post>,
    /// The window that clicks and keys go to.
    window: AnyWindowHandle,
    /// The mail servers of the four accounts.
    servers: Vec<Arc<Fake>>,
    home: PathBuf,
    /// The app speaks one language at a time, so tries take turns.
    _language: MutexGuard<'static, ()>,
}

/// The key of this system that does what `key` does on a Mac.
fn native(key: &str) -> String {
    match key {
        _ if cfg!(target_os = "macos") => key.to_string(),
        "cmd-left" => "home".to_string(),
        "cmd-down" => "ctrl-end".to_string(),
        "ctrl-shift-m" => "m".to_string(),
        "ctrl-cmd-a" => "e".to_string(),
        _ => key.replace("cmd-", "ctrl-"),
    }
}

impl Trial {
    /// The app as somebody new finds it, but for what `change` does to the settings, once the inbox is there.
    fn start(name: &str, cx: &TestAppContext, change: impl FnOnce(&mut Settings)) -> Trial {
        let language = crate::tests::language("en");
        let home = std::env::temp_dir().join(format!("betterletter-trial-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        // High enough for every line of the inbox, also on a day that puts more headings between them.
        let mut settings = Settings::read(&home);
        settings.window = Some([0., 0., 1240., 2000.]);
        change(&mut settings);
        let (engine, news, servers) = demo::start(&home, &settings).unwrap();
        // The servers and the engine have threads of their own.
        cx.executor().allow_parking();
        let post = cx.update(|cx| {
            let post = crate::set_up(engine, news, home.clone(), settings, cx);
            windows::with_main(cx, |_, _, _| {});
            post
        });
        cx.run_until_parked();
        let mut app = Trial { cx: cx.clone(), post, window: cx.windows()[0], servers, home, _language: language };
        // Until all four accounts are in, the list moves under the pointer.
        app.until("the whole inbox", |app| {
            let engine = app.engine();
            let store = engine.store();
            let settled = store.accounts().unwrap().iter().all(|account| engine.status(account.id) == Status::Online);
            let complete = store.folders().unwrap().iter().all(|folder| store.folder_state(folder.id).unwrap().complete);
            let inbox = store.list(&Listing::of(Place::Role(Role::Inbox)), None, &HashSet::new(), 100).unwrap().len();
            let there = app.within(|window, _| lines(window).len());
            settled && complete && there == inbox
        });
        app
    }

    fn has_update(&mut self, stage: Stage) {
        self.cx.update(|cx| {
            Updates::of(cx).update(cx, |updates, cx| {
                updates.stage = stage;
                cx.notify();
            })
        });
    }

    fn within<R>(&mut self, run: impl FnOnce(&mut Window, &mut App) -> R) -> R {
        self.cx.update_window(self.window, |_, window, cx| run(window, cx)).unwrap()
    }

    /// The words of the message as a reader without looks gets them.
    #[track_caller]
    fn written(&mut self) -> String {
        marks::bare(&self.text(TEXT).unwrap())
    }

    /// Lets what waits be done, and the clock of the windows go on a little, as that of the wall does by itself.
    fn step(&mut self) {
        self.cx.run_until_parked();
        self.cx.executor().advance_clock(Duration::from_millis(20));
        self.cx.run_until_parked();
        // What was clicked may have closed the window.
        let _ = self.cx.update_window(self.window, |_, window, cx| window.render_frame(cx));
    }

    fn wait(&mut self, time: Duration) {
        (0..time.as_millis() / 20).for_each(|_| self.step());
    }

    /// Lets everything go on until `is` says so.
    #[track_caller]
    fn until(&mut self, what: &str, mut is: impl FnMut(&mut Trial) -> bool) {
        let started = Instant::now();
        loop {
            self.step();
            if is(self) {
                return;
            }
            if started.elapsed() > PATIENCE {
                let there = self.cx.update_window(self.window, |_, window, _| window.elements().iter().filter_map(|element| element.label().map(str::to_string)).collect::<Vec<_>>());
                panic!("waited in vain for {what}; there is {there:#?}");
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    #[track_caller]
    fn until_there(&mut self, id: impl Into<ElementId>) {
        let id = id.into();
        self.until(&format!("{id:?}"), |app| app.within(|window, _| window.try_find(id.clone()).is_some_and(|element| element.visible())));
    }

    #[track_caller]
    fn click(&mut self, id: impl Into<ElementId>) {
        let id = id.into();
        self.until_there(id.clone());
        self.within(|window, cx| window.click(id, cx));
        self.step();
    }

    /// Clicks the line of the list that says `words`.
    #[track_caller]
    fn choose(&mut self, words: &str) {
        let at = self.line(words).center();
        self.within(|window, cx| {
            window.pointer_move(at, None, cx);
            window.pointer_down(at, MouseButton::Left, cx);
            window.pointer_up(at, MouseButton::Left, cx);
        });
        self.step();
    }

    fn press(&mut self, key: &str) {
        self.within(|window, cx| window.press(&native(key), cx));
        self.step();
    }

    /// Takes hold of what is at `from` and lets it go at `to`.
    fn drag(&mut self, from: Point<Pixels>, to: Point<Pixels>) {
        self.within(|window, cx| {
            window.pointer_move(from, None, cx);
            window.pointer_down(from, MouseButton::Left, cx);
            // The drag begins on the way, and what is under it hears of it then.
            for part in [0.1, 0.5, 1., 1.] {
                window.pointer_move(from + (to - from) * part, Some(MouseButton::Left), cx);
            }
            window.pointer_up(to, MouseButton::Left, cx);
        });
        self.step();
    }

    /// Where the line of the list is that says `words`, once it stands still: a click on its way there lands beside it.
    #[track_caller]
    fn line(&mut self, words: &str) -> Bounds<Pixels> {
        let mut stood = None;
        self.until(words, |app| {
            let stands = app.within(|window, _| line(window, words).map(|line| line.bounds()));
            let before = std::mem::replace(&mut stood, stands);
            stood.is_some() && stood == before
        });
        stood.unwrap()
    }

    /// Where the topmost row of the sidebar with this name is.
    #[track_caller]
    fn row(&mut self, name: &str) -> Bounds<Pixels> {
        self.until(name, |app| app.within(|window, _| row(window, name).is_some()));
        self.within(|window, _| row(window, name).unwrap())
    }

    /// Types `words` letter by letter, as a keyboard does.
    fn write(&mut self, words: &str) {
        // Each in a turn of its own: the text answers to a letter before the next one comes.
        for letter in words.chars() {
            self.within(|window, cx| window.input(letter.encode_utf8(&mut [0; 4]), cx));
        }
        self.step();
    }

    /// Puts `words` in place of what stands in the field of this name, the one at `nth` where there are several.
    #[track_caller]
    fn fill(&mut self, name: &str, nth: usize, words: &str) {
        self.until(name, |app| app.within(|window, _| fields(window, name).len() > nth));
        self.within(|window, cx| {
            let at = fields(window, name)[nth].bounds().center();
            window.pointer_move(at, None, cx);
            window.pointer_down(at, MouseButton::Left, cx);
            window.pointer_up(at, MouseButton::Left, cx);
            window.press(&native("cmd-a"), cx);
            window.input(words, cx);
        });
        self.step();
    }

    /// Clicks what has this name, the one at `nth` where there are several.
    #[track_caller]
    fn click_named(&mut self, name: &str, nth: usize) {
        let named = |window: &Window| window.find_all_by_label(name).into_iter().filter(|element| element.visible()).nth(nth);
        self.until(name, |app| app.within(|window, _| named(window).is_some()));
        self.within(|window, cx| {
            let at = named(window).unwrap().bounds().center();
            window.pointer_move(at, None, cx);
            window.pointer_down(at, MouseButton::Left, cx);
            window.pointer_up(at, MouseButton::Left, cx);
        });
        self.step();
    }

    /// Goes on in the window that was opened last, made high enough for everything in it.
    fn turn_to_new_window(&mut self) {
        self.cx.run_until_parked();
        self.window = *self.cx.windows().last().unwrap();
        let width = self.within(|window, _| window.viewport_size().width);
        self.cx.simulate_window_resize(self.window, size(width, px(1700.)));
        self.step();
    }

    /// Whether the window has a control of this name.
    fn has(&mut self, name: &str) -> bool {
        self.within(|window, _| window.find_all_by_label(name).iter().any(|element| element.visible()))
    }

    /// What stands in the field of this name; none where there is no such field.
    fn text(&mut self, name: &str) -> Option<String> {
        self.within(|window, _| field(window, name).map(|field| field.value().unwrap_or_default().to_string()))
    }

    /// Whether the keyboard goes to the field of this name.
    fn writes_in(&mut self, name: &str) -> bool {
        self.within(|window, _| field(window, name).is_some_and(|field| field.focused() == Some(true)))
    }

    fn engine(&self) -> Engine {
        self.post.read_with(&self.cx, |post, _| post.engine.clone())
    }

    /// The line of `place` whose subject says `words`.
    fn found(&self, place: Role, words: &str) -> Option<Conversation> {
        self.engine().store().list(&Listing::of(Place::Role(place)), None, &HashSet::new(), 100).unwrap().into_iter().find(|line| line.subject.contains(words))
    }

    /// New mail for nowak.example.
    fn deliver(&self, id: &str, from: &str, subject: &str, text: &str) {
        let raw = format!(
            "From: {from}\r\nTo: Anna Nowak <anna@nowak.example>\r\nSubject: {subject}\r\nMessage-ID: <{id}@try.example>\r\nMIME-Version: 1.0\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n{text}\r\n"
        );
        self.servers[OWN].state().deliver("INBOX", &[], betterletter_core::oauth::now(), raw);
    }

    /// The marks a message has in this folder of the server of nowak.example; none when it is not there.
    fn marks(&self, path: &str, words: &str) -> Option<Vec<String>> {
        let mut state = self.servers[OWN].state();
        let item = state.folder(path).items.iter().find(|item| betterletter_core::mime::headers(&item.raw).subject.contains(words))?;
        Some(item.flags.iter().cloned().collect())
    }

    /// What the server of nowak.example sent on, as it got it.
    fn sent(&self) -> Vec<String> {
        self.servers[OWN].state().sent.iter().map(|sent| String::from_utf8_lossy(&sent.raw).into_owned()).collect()
    }
}

impl Drop for Trial {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.home);
    }
}

fn lines(window: &Window) -> Vec<ElementSnapshot> {
    window.find_all_by_role(Purpose::ListItem).into_iter().filter(|line| line.visible()).collect()
}

fn line(window: &Window, words: &str) -> Option<ElementSnapshot> {
    lines(window).into_iter().find(|line| line.label().is_some_and(|label| label.contains(words)))
}

fn row(window: &Window, name: &str) -> Option<Bounds<Pixels>> {
    let named = |row: &ElementSnapshot| row.visible() && row.label().is_some_and(|label| label == name);
    let rows = window.find_all_by_role(Purpose::TreeItem).into_iter().filter(named).map(|row| row.bounds());
    rows.min_by(|a, b| f32::from(a.top()).total_cmp(&b.top().into()))
}

fn fields(window: &Window, name: &str) -> Vec<ElementSnapshot> {
    // What stands in the field of a password is not told.
    window.find_all_by_label(name).into_iter().filter(|element| element.visible() && (element.value().is_some() || element.role() == Some(Purpose::PasswordInput))).collect()
}

fn field(window: &Window, name: &str) -> Option<ElementSnapshot> {
    fields(window, name).into_iter().next()
}

#[gpui_kit::test]
fn an_invitation_shows_its_event_at_the_first_click(cx: &mut TestAppContext) {
    let mut app = Trial::start("invitation", cx, |_| {});
    app.choose("Zaproszenie: Przegląd planu biura");
    app.until("the answers to it", |app| app.has("Accept"));
}

#[gpui_kit::test]
fn a_message_counts_as_read_once_it_was_in_view_for_long_enough(cx: &mut TestAppContext) {
    let mut app = Trial::start("reading", cx, |settings| settings.reading = Reading::After(20));
    app.within(|window, _| window.activate_window());
    let unread = |app: &mut Trial, words: &str| app.found(Role::Inbox, words).unwrap().unread;
    app.choose("Strona pracowni");
    app.until_there("answer");
    app.wait(Duration::from_secs(1));
    assert!(unread(&mut app, "Strona pracowni"));
    app.until("the message to count as read", |app| !unread(app, "Strona pracowni"));
    // Whoever takes that back wants it to stay so, also with the message still open.
    app.press("cmd-shift-u");
    app.until("the message to be unread again", |app| unread(app, "Strona pracowni"));
    app.wait(Duration::from_secs(3));
    assert!(unread(&mut app, "Strona pracowni"));

    app.within(|_, cx| settings::change(cx, |settings| settings.reading = Reading::ByHand));
    app.choose("Sync keeps the scroll position");
    app.wait(Duration::from_secs(3));
    assert!(unread(&mut app, "Sync keeps the scroll position"));
}

#[gpui_kit::test]
fn what_is_done_to_a_message_reaches_the_server_and_can_be_taken_back(cx: &mut TestAppContext) {
    const WORDS: &str = "Strona pracowni";
    let mut app = Trial::start("acts", cx, |_| {});
    let before = app.marks("INBOX", WORDS).unwrap();
    for (key, folder, mark) in [
        ("cmd-shift-u", "INBOX", "\\Seen"),
        ("cmd-shift-l", "INBOX", "\\Flagged"),
        ("ctrl-shift-m", "INBOX", "$muted"),
        ("ctrl-cmd-a", "Archive", ""),
        ("cmd-shift-j", "Junk", ""),
        ("backspace", "Trash", ""),
    ] {
        app.choose(WORDS);
        app.press(key);
        let done = |app: &mut Trial| app.marks(folder, WORDS).is_some_and(|marks| mark.is_empty() || marks.iter().any(|own| own.eq_ignore_ascii_case(mark)));
        app.until(&format!("{key} to reach the server"), done);
        let undone = |app: &mut Trial| app.marks("INBOX", WORDS).as_ref() == Some(&before) && (folder == "INBOX" || app.marks(folder, WORDS).is_none());
        app.press("cmd-z");
        app.until(&format!("{key} to be taken back"), undone);
        app.press("cmd-shift-z");
        app.until(&format!("{key} to be done again"), done);
        app.press("cmd-z");
        app.until(&format!("{key} to be taken back again"), undone);
    }
}

#[gpui_kit::test]
fn a_notification_says_who_writes_and_its_buttons_act(cx: &mut TestAppContext) {
    let mut app = Trial::start("notice", cx, |settings| settings.notify = Notify::Inbox);
    app.deliver("notice", "Helena Maj <helena@pracowniamaj.example>", "Zdjecia do galerii", "Przesle je jutro rano.");
    app.until("the notification", |app| !app.cx.shown_system_notifications().is_empty());
    let notice = app.cx.shown_system_notifications().remove(0);
    assert_eq!((notice.title.as_ref(), notice.body.as_ref()), ("Helena Maj", "Zdjecia do galerii\nPrzesle je jutro rano."));
    assert_eq!(notice.actions.iter().map(|action| action.label.as_ref()).collect::<Vec<_>>(), ["Reply", "Mark as read", "Move to trash"]);
    let act = |app: &Trial, action: &'static str| app.cx.simulate_system_notification_response(SystemNotificationResponse { tag: notice.tag.clone(), action_id: Some(action.into()) });

    assert!(app.found(Role::Inbox, "Zdjecia").unwrap().unread);
    act(&app, "read");
    app.until("the message to be read", |app| !app.found(Role::Inbox, "Zdjecia").unwrap().unread);
    act(&app, "reply");
    app.until("the answer to have the keyboard", |app| app.writes_in(TEXT));
    app.write("Dziekuje");
    assert!(app.text(TEXT).unwrap().starts_with("Dziekuje"));
    act(&app, "discard");
    app.until("the message to be in the trash", |app| app.found(Role::Inbox, "Zdjecia").is_none() && app.found(Role::Trash, "Zdjecia").is_some());
}

#[gpui_kit::test]
fn letters_are_commands_for_the_list_and_words_for_a_field(cx: &mut TestAppContext) {
    let mut app = Trial::start("letters", cx, |_| {});
    app.press("cmd-alt-f");
    app.write("umowa jezioro");
    assert_eq!(app.text("Search mail").as_deref(), Some("umowa jezioro"));
    app.press("escape");
    app.press("escape");
    app.choose("Kawa w tym tygodniu");
    app.press("e");
    app.until("the conversation to be archived", |app| app.found(Role::Inbox, "Kawa").is_none());
}

#[gpui_kit::test]
fn a_search_goes_into_one_mailbox_and_stays_as_a_smart_one(cx: &mut TestAppContext) {
    let mut app = Trial::start("kept", cx, |_| {});
    app.press("cmd-alt-f");
    app.write("umowa sen");
    app.press("down");
    app.press("enter");
    app.until("the search in Sent", |app| app.within(|window, _| window.try_find("search-scope").is_some_and(|button| button.label() == Some("Sent"))));
    assert_eq!(app.text("Search mail").as_deref(), Some("umowa "));

    app.press("cmd-alt-f");
    app.press("cmd-a");
    app.write("is:unread");
    app.press("enter");
    app.until_there("keep-search");
    app.click("keep-search");
    app.until("the name to have the keyboard", |app| app.writes_in("Name"));
    app.press("enter");
    app.until("the smart mailbox", |app| app.cx.read(|cx| app.post.read(cx).smarts.iter().any(|smart| smart.name == "is:unread")));
}

#[gpui_kit::test]
fn an_answer_has_the_keyboard_and_every_key_reaches_it(cx: &mut TestAppContext) {
    let mut app = Trial::start("keys", cx, |_| {});
    app.choose("Strona pracowni");
    app.until_there("answer");
    app.press("r");
    app.until("the answer", |app| app.writes_in(TEXT));
    app.write("Tak, jutro. j k e # s");
    assert!(app.text(TEXT).unwrap().starts_with("Tak, jutro. j k e # s\n"), "{:?}", app.text(TEXT));
    assert!(app.found(Role::Inbox, "Strona pracowni").is_some());
}

#[gpui_kit::test]
fn words_get_their_looks_while_they_are_typed(cx: &mut TestAppContext) {
    let mut app = Trial::start("looks", cx, |settings| settings.undo_send = 0);
    app.choose("Strona pracowni");
    app.until_there("answer");
    app.press("r");
    app.until("the answer", |app| app.writes_in(TEXT));
    app.write("To jest ");
    for (key, words) in
        [("cmd-b", "gruby "), ("cmd-i", "i pochyly"), ("cmd-i", ""), ("cmd-b", " tekst."), ("enter", ""), ("cmd-u", "Kreska"), ("enter", "- raz"), ("enter", "dwa"), ("enter", ""), ("enter", "koniec")]
    {
        app.press(key);
        app.write(words);
    }
    let typed = marks::from_html("<div>To jest <b>gruby <i>i pochyly</i></b> tekst.</div><div><u>Kreska</u></div><ul><li>raz</li><li>dwa</li></ul><div>koniec</div>");
    assert!(app.text(TEXT).unwrap().starts_with(&typed), "{:?}", app.text(TEXT));
    app.press("cmd-z");
    assert!(app.written().starts_with("To jest *gruby _i pochyly_* tekst.\nKreska\n- raz\n- dwa\n\n"), "{:?}", app.written());
    app.press("cmd-shift-z");
    assert!(app.text(TEXT).unwrap().starts_with(&typed), "{:?}", app.text(TEXT));
    app.press("cmd-enter");
    app.until("the message to leave", |app| !app.sent().is_empty());
    let sent = betterletter_core::mime::Whole::parse(app.sent().remove(0).into_bytes()).unwrap().body();
    let html = sent.html.unwrap_or_default();
    assert!(html.contains("To jest <b>gruby <i>i pochyly</i></b> tekst.") && html.contains("<u>Kreska</u>") && html.contains("<li>dwa</li></ul><div>koniec</div>"), "{html}");
}

/// A new message with the keyboard in its text.
fn blank(name: &str, cx: &TestAppContext) -> Trial {
    let mut app = Trial::start(name, cx, |_| {});
    app.press("cmd-n");
    app.until("the composer", |app| app.writes_in("To"));
    app.write("bartek@sowa.example");
    (0..3).for_each(|_| app.press("tab"));
    app.until("the text", |app| app.writes_in(TEXT));
    app.press("cmd-a");
    app.press("backspace");
    app
}

#[gpui_kit::test]
fn a_list_ends_and_opens_again_with_the_keys_of_every_editor(cx: &mut TestAppContext) {
    let mut app = blank("lists", cx);
    app.write("1. raz");
    app.press("enter");
    app.write("dwa");
    app.press("tab");
    assert_eq!(app.text(TEXT).unwrap(), marks::typed("1. raz\n   1. dwa"));
    app.press("shift-tab");
    app.press("enter");
    // On an empty item Backspace leaves the list, and once more it goes back up into it.
    app.press("backspace");
    assert_eq!(app.written(), "1. raz\n2. dwa\n");
    app.press("backspace");
    app.write("!");
    assert_eq!(app.written(), "1. raz\n2. dwa!");
    // Before the first word the caret goes to the line above in one step.
    app.press("cmd-left");
    app.press("left");
    app.write("?");
    assert_eq!(app.written(), "1. raz?\n2. dwa!");
    // What a sign became is taken back alone, with the sign there again.
    app.press("cmd-down");
    app.press("enter");
    app.press("enter");
    app.write("- ");
    assert!(app.text(TEXT).unwrap().ends_with(&marks::typed("\n- ")));
    app.press("cmd-z");
    assert_eq!(app.written(), "1. raz?\n2. dwa!\n- ");
}

#[gpui_kit::test]
fn copied_words_keep_their_looks_and_lose_them_when_asked(cx: &mut TestAppContext) {
    let mut app = blank("clipboard", cx);
    app.press("cmd-b");
    app.write("gruby");
    app.press("cmd-b");
    app.press("enter");
    app.press("cmd-a");
    app.press("cmd-c");
    assert_eq!(app.cx.read_from_clipboard().and_then(|item| item.text()).as_deref(), Some("gruby\n"));
    app.press("cmd-down");
    app.press("cmd-v");
    assert_eq!(app.text(TEXT).unwrap(), marks::typed("**gruby**\n**gruby**\n"));
    app.press("cmd-alt-shift-v");
    assert_eq!(app.text(TEXT).unwrap(), marks::typed("**gruby**\n**gruby**\ngruby\n"));
    app.press("cmd-shift-v");
    assert_eq!(app.text(TEXT).unwrap(), marks::typed("**gruby**\n**gruby**\ngruby\n> **gruby**\n"));
    app.press("cmd-a");
    app.press("cmd-x");
    assert_eq!(app.text(TEXT).unwrap(), "");
    app.press("cmd-z");
    assert_eq!(app.text(TEXT).unwrap(), marks::typed("**gruby**\n**gruby**\ngruby\n> **gruby**\n"));
    // Words from elsewhere, with letters that say nothing there and would be marks here.
    app.cx.write_to_clipboard(ClipboardItem::new_string("obce\u{E0180}\r\nslowa".into()));
    app.press("cmd-a");
    app.press("cmd-v");
    // They look like those they take the place of.
    assert_eq!(app.text(TEXT).unwrap(), marks::typed("**obce**\n**slowa**"));
}

#[gpui_kit::test]
fn a_picture_is_pasted_into_the_text_and_a_dropped_file_goes_along(cx: &mut TestAppContext) {
    let mut app = blank("files", cx);
    app.write("Plan:");
    app.press("enter");
    // One white dot.
    let dot = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01\x08\0\0\0\0:~\x9bU\0\0\0\nIDATx\x9cc\xf8\x0f\0\x01\x01\x01\0\xb18\xf6\x14\0\0\0\0IEND\xaeB`\x82";
    app.cx.write_to_clipboard(ClipboardItem::new_image(&Image::from_bytes(ImageFormat::Png, dot.to_vec())));
    app.press("cmd-v");
    app.until("the picture in the text", |app| app.text(TEXT).is_some_and(|text| text.contains('\u{FFFC}')));
    app.until_there(("remove-file", 0usize));

    let file = app.home.join("wycena.pdf");
    std::fs::write(&file, "%PDF-1.4").unwrap();
    let at = app.within(|window, _| field(window, TEXT).unwrap().bounds().center());
    let paths = ExternalPaths([file].into_iter().collect());
    app.within(|window, cx| {
        for event in [FileDropEvent::Entered { position: at, paths }, FileDropEvent::Pending { position: at }, FileDropEvent::Submit { position: at }] {
            window.dispatch_event(PlatformInput::FileDrop(event), cx);
        }
    });
    app.until_there(("remove-file", 1usize));
}

#[gpui_kit::test]
fn a_link_gets_its_address_from_a_dialog(cx: &mut TestAppContext) {
    let mut app = blank("link", cx);
    app.write("Zobacz tutaj");
    app.press("alt-shift-left");
    app.press("cmd-k");
    app.until("the dialog", |app| app.writes_in("Address"));
    app.write("bez sensu");
    app.press("enter");
    app.until_there("failure");
    app.press("cmd-a");
    app.write("example.org");
    app.press("enter");
    app.until("the link", |app| app.text(TEXT).is_some_and(|text| text == marks::typed("Zobacz [tutaj](https://example.org)")));
}

#[gpui_kit::test]
fn what_went_wrong_the_last_time_becomes_a_message_once_the_user_wants_it(cx: &mut TestAppContext) {
    let mut app = Trial::start("crash", cx, |_| {});
    app.cx.update(|cx| cx.set_global(Crash(Some("main, src/some.rs:1:2\nindex out of bounds".into()))));
    app.until_there("report");
    // The box opens slowly, and its button moves until it is open.
    app.wait(Duration::from_millis(400));
    app.click("report");
    app.until("the report", |app| app.text(TEXT).is_some_and(|text| text.contains("src/some.rs:1:2")));
    app.until("the note to go", |app| app.within(|window, _| window.try_find("crash").is_none()));
}

#[gpui_kit::test]
fn a_downloaded_version_says_what_is_new_in_it(cx: &mut TestAppContext) {
    let mut app = Trial::start("update", cx, |_| {});
    app.has_update(Stage::Ready { release: release(), staged: PathBuf::new() });
    app.until_there("show-update");
    // The box opens slowly, and its button moves until it is open.
    app.wait(Duration::from_millis(400));
    app.click("show-update");
    app.until_there("release-notes");
    app.press("escape");
    app.until("the dialog to go", |app| app.within(|window, _| window.try_find("release-notes").is_none()));
}

fn release() -> Release {
    Release { version: "9.0.0".parse().unwrap(), zip: String::new(), notes: "- **faster**".into() }
}

#[gpui_kit::test]
fn an_account_gets_a_description_from_its_menu(cx: &mut TestAppContext) {
    let mut app = Trial::start("describe", cx, |_| {});
    let account = app.engine().store().accounts().unwrap().into_iter().next().unwrap();
    // Its inbox has the same name, higher up.
    let at = app.within(|window, _| {
        let rows = window.find_all_by_role(Purpose::TreeItem).into_iter().filter(|row| row.visible() && row.label().is_some_and(|label| label == account.title()));
        rows.map(|row| row.bounds().center()).max_by(|one, other| f32::from(one.y).total_cmp(&other.y.into())).unwrap()
    });
    app.within(|window, cx| {
        window.pointer_move(at, None, cx);
        window.pointer_down(at, MouseButton::Right, cx);
        window.pointer_up(at, MouseButton::Right, cx);
    });
    app.click_named("Change description…", 0);
    app.fill("Description", 0, "Praca");
    app.click_named("Save", 0);
    app.until("the new name", |app| app.has("Praca"));
    let kept = app.engine().store().accounts().unwrap().into_iter().find(|own| own.id == account.id).unwrap();
    assert_eq!((kept.label.as_str(), kept.email), ("Praca", account.email));
}

#[gpui_kit::test]
fn an_app_that_cannot_be_replaced_says_where_the_new_one_is(cx: &mut TestAppContext) {
    let mut app = Trial::start("update-by-hand", cx, |_| {});
    app.has_update(Stage::ByHand(release()));
    app.cx.update(|cx| ui::settings::open(ui::settings::Page::General, cx));
    app.turn_to_new_window();
    app.click("show-version");
    app.window = app.cx.windows()[0];
    app.until_there("by-hand");
    app.until("the way to download it", |app| app.has("Download"));
    app.click_named("Download", 0);
    app.until("the dialog to go", |app| app.within(|window, _| window.try_find("by-hand").is_none()));
}

#[gpui_kit::test]
fn a_version_somebody_asked_for_shows_how_far_it_is(cx: &mut TestAppContext) {
    let mut app = Trial::start("update-progress", cx, |_| {});
    app.has_update(Stage::Loading { version: "9.0.0".parse().unwrap(), share: 0.4 });
    app.wait(Duration::from_millis(400));
    assert!(app.within(|window, _| window.try_find("update-task").is_none()));
    app.cx.update(|cx| {
        Updates::of(cx).update(cx, |updates, cx| {
            updates.asked = true;
            cx.notify();
        })
    });
    app.until_there("update-task");
}

#[gpui_kit::test]
fn a_waiting_version_is_put_in_place_at_the_end_unless_updates_are_off(cx: &mut TestAppContext) {
    let mut app = Trial::start("update-quit", cx, |_| {});
    let waiting = |app: &mut Trial| app.cx.update(|cx| crate::update::waiting(cx));
    assert_eq!(waiting(&mut app), None);
    app.has_update(Stage::Ready { release: release(), staged: "/stage".into() });
    assert_eq!(waiting(&mut app), Some("/stage".into()));
    app.cx.update(|cx| crate::settings::change(cx, |settings| settings.updates = false));
    assert_eq!(waiting(&mut app), None);
}

#[gpui_kit::test]
fn plain_text_has_signs_in_place_of_looks_and_gets_them_back(cx: &mut TestAppContext) {
    let mut app = blank("plain", cx);
    app.write("**gruby** tekst");
    app.press("enter");
    app.write("- raz");
    let dressed = app.text(TEXT).unwrap();
    assert_eq!(dressed, marks::typed("**gruby** tekst\n- raz"));
    app.press("cmd-shift-t");
    assert_eq!(app.text(TEXT).unwrap(), "*gruby* tekst\n- raz");
    app.press("cmd-shift-t");
    assert_eq!(app.text(TEXT).unwrap(), dressed);
    app.press("cmd-shift-t");
    app.press("cmd-down");
    app.press("enter");
    app.write("**dwa**");
    assert_eq!(app.text(TEXT).unwrap(), "*gruby* tekst\n- raz\n- **dwa**");
}

#[gpui_kit::test]
fn a_message_can_be_taken_back_and_leaves_once(cx: &mut TestAppContext) {
    // These seconds pass on the clock of the wall, and a busy computer needs some to get to the button.
    let mut app = Trial::start("send", cx, |settings| settings.undo_send = 10);
    app.choose("Strona pracowni");
    app.until_there("answer");
    app.press("r");
    app.until("the answer", |app| app.writes_in(TEXT));
    app.write("Pierwsza wersja w poniedzialek.");
    app.click("send");
    app.click("take-back");
    app.until("the answer to come back", |app| app.text(TEXT).is_some_and(|text| text.starts_with("Pierwsza wersja")));
    assert!(app.sent().is_empty());
    app.within(|window, cx| {
        window.press(&native("cmd-enter"), cx);
        window.press(&native("cmd-enter"), cx);
    });
    app.until("the message to leave", |app| !app.sent().is_empty());
    app.until("its copy", |app| app.found(Role::Sent, "Strona pracowni").is_some());
    app.wait(Duration::from_secs(3));
    let sent = app.sent();
    assert_eq!(sent.len(), 1);
    assert!(sent[0].contains("Pierwsza wersja w poniedzialek.") && sent[0].contains("To: \"Helena Maj\" <helena@pracowniamaj.example>"), "{}", sent[0]);
    assert!(!app.has(TEXT));
}

#[gpui_kit::test]
fn a_draft_is_saved_as_it_grows_and_stays_open(cx: &mut TestAppContext) {
    let mut app = Trial::start("draft", cx, |_| {});
    app.press("cmd-n");
    app.until("the composer", |app| app.writes_in("To"));
    app.write("bartek@sowa.example");
    app.press("tab");
    app.press("tab");
    app.write("Wycieczka");
    app.press("tab");
    app.write("Pociag o 7:15");
    app.until("the draft to be saved", |app| app.found(Role::Drafts, "Wycieczka").is_some());
    assert!(app.writes_in(TEXT), "the text lost the keyboard");
    app.write(", wracamy w niedziele.");
    app.until("the rest to be saved", |app| app.found(Role::Drafts, "Wycieczka").is_some_and(|draft| draft.snippet.contains("wracamy w niedziele")));
    assert!(app.text(TEXT).unwrap().starts_with("Pociag o 7:15, wracamy w niedziele."));
    assert_eq!(app.found(Role::Drafts, "Wycieczka").unwrap().count, 1);
    // Escape puts it aside, and it can be gone on with from there.
    app.press("escape");
    app.until("the composer to close", |app| app.text(TEXT).is_none());
    app.click("go-on");
    app.until("the draft", |app| app.text(TEXT).is_some_and(|text| text.starts_with("Pociag o 7:15, wracamy w niedziele.")));
}

#[gpui_kit::test]
fn a_field_has_the_menu_of_the_app(cx: &mut TestAppContext) {
    let mut app = Trial::start("menu", cx, |_| {});
    app.press("cmd-n");
    app.until("the composer", |app| app.has(TEXT));
    app.within(|window, cx| {
        let at = field(window, TEXT).unwrap().bounds().center();
        window.pointer_move(at, None, cx);
        window.pointer_down(at, MouseButton::Right, cx);
        window.pointer_up(at, MouseButton::Right, cx);
    });
    app.until("the menu", |app| app.has("Paste") && app.has("Paste as quotation"));
}

#[cfg(target_os = "macos")]
#[gpui_kit::test]
fn the_icon_takes_the_look_the_mouse_or_the_arrows_pick(cx: &mut TestAppContext) {
    let mut app = Trial::start("icon", cx, |_| {});
    let icon = |app: &mut Trial| app.cx.update(|cx| cx.global::<Settings>().icon.clone());
    app.cx.update(|cx| ui::settings::open(ui::settings::Page::Looks, cx));
    app.turn_to_new_window();
    app.click_named("Fog", 0);
    assert_eq!(icon(&mut app), "look.fog");
    app.press("right");
    assert_eq!(icon(&mut app), "look.snow");
}

#[gpui_kit::test]
fn a_message_opens_in_its_own_looks_and_asks_for_its_pictures(cx: &mut TestAppContext) {
    let mut app = Trial::start("original", cx, |_| {});
    app.choose("Trzy zimowe trasy");
    app.until_there("answer");
    app.within(|window, cx| window.dispatch_action(Box::new(crate::keys::ShowOriginal), cx));
    app.until("the second window", |app| app.cx.windows().len() == 2);
    app.turn_to_new_window();
    app.click("show-pictures");
    app.until("its pictures", |app| app.within(|window, _| window.try_find("show-pictures").is_none()));
}

#[gpui_kit::test]
fn every_window_closes_at_once(cx: &mut TestAppContext) {
    let mut app = Trial::start("windows", cx, |_| {});
    app.press("cmd-alt-n");
    app.until("the second window", |app| app.cx.windows().len() == 2);
    app.press("cmd-alt-w");
    app.until("no window", |app| app.cx.windows().is_empty());
}

#[gpui_kit::test]
fn the_compact_view_has_columns_and_goes_back(cx: &mut TestAppContext) {
    let mut app = Trial::start("compact", cx, |_| {});
    let height = |app: &mut Trial| f32::from(app.line("Strona pracowni").size.height);
    let comfortable = height(&mut app);
    app.within(|window, cx| window.dispatch_action(Box::new(crate::keys::ToggleCompact), cx));
    app.until("the columns", |app| height(app) < 30.);
    assert!(comfortable > 60.);
    app.choose("Kawa w tym tygodniu");
    app.until_there("answer");
    app.within(|window, cx| window.dispatch_action(Box::new(crate::keys::ToggleCompact), cx));
    app.until("the lines", |app| height(app) == comfortable);
}

#[gpui_kit::test]
fn mail_dragged_out_of_the_window_becomes_a_file(cx: &mut TestAppContext) {
    let mut app = Trial::start("out", cx, |_| {});
    let subject = format!("Klucze: {} / 2", std::process::id());
    app.deliver("out", "Helena Maj <helena@pracowniamaj.example>", &subject, "Sa u portiera.");
    let from = app.line(&subject).center();
    app.drag(from, point(px(-30.), from.y));
    let made = std::fs::read_dir(std::env::temp_dir())
        .unwrap()
        .flatten()
        .filter(|folder| folder.file_name().to_string_lossy().starts_with("betterletter-share-"))
        .map(|folder| folder.path().join(format!("{}.eml", subject.replace([':', '/'], "-"))))
        .find(|path| path.exists());
    let made = made.expect("a file named by the subject");
    let text = std::fs::read_to_string(&made).unwrap();
    assert!(text.contains("Message-ID: <out@try.example>") && text.ends_with("Sa u portiera.\r\n"), "{text}");
    assert!(app.found(Role::Inbox, &subject).is_some(), "it stays where it is");
    std::fs::remove_dir_all(made.parent().unwrap()).unwrap();
}

#[gpui_kit::test]
fn mail_dropped_on_a_mailbox_goes_there_and_comes_back(cx: &mut TestAppContext) {
    let mut app = Trial::start("drop", cx, |_| {});
    let from = app.line("Kawa w tym tygodniu").center();
    let to = app.row("Archive").center();
    app.drag(from, to);
    app.until("the conversation to be archived", |app| app.found(Role::Inbox, "Kawa").is_none() && app.found(Role::Archive, "Kawa").is_some());
    app.press("cmd-z");
    app.until("the conversation to come back", |app| app.found(Role::Inbox, "Kawa").is_some() && app.found(Role::Archive, "Kawa").is_none());
}

#[gpui_kit::test]
fn a_folder_goes_where_it_is_dragged(cx: &mut TestAppContext) {
    let mut app = Trial::start("folders", cx, |_| {});
    let names = |app: &Trial| -> Vec<String> {
        let folders = app.engine().store().folders().unwrap();
        folders
            .into_iter()
            .filter(|folder| folder.role.is_none() && ["Projekty", "Latarnia", "Rachunki"].contains(&folder.name.as_str()))
            .map(|folder| [folder.parents, vec![folder.name]].concat().join("/"))
            .collect()
    };
    app.until("the folders", |app| names(app) == ["Projekty", "Projekty/Latarnia", "Rachunki"]);
    let (bills, projects) = (app.row("Rachunki"), app.row("Projekty"));
    // Over the upper edge of another one it stands before that.
    app.drag(bills.center(), point(projects.center().x, projects.top() + px(3.)));
    app.until("the other order", |app| names(app) == ["Rachunki", "Projekty", "Projekty/Latarnia"]);
    // In the middle it goes into it.
    let (bills, projects) = (app.row("Rachunki"), app.row("Projekty"));
    app.drag(bills.center(), projects.center());
    app.until("the folder to be inside", |app| names(app) == ["Projekty", "Projekty/Latarnia", "Projekty/Rachunki"]);
    assert!(app.servers[2].state().folders.iter().any(|folder| folder.path == "Projekty/Rachunki"), "the server has it there too");
}

#[gpui_kit::test]
fn a_find_bar_replaces_words_and_sends_nothing(cx: &mut TestAppContext) {
    let mut app = Trial::start("find", cx, |settings| settings.undo_send = 0);
    app.choose("Strona pracowni");
    app.until_there("answer");
    app.press("r");
    app.until("the answer", |app| app.writes_in(TEXT));
    app.write("kawa, kawa i kawa");
    app.press("cmd-f");
    app.write("kawa");
    app.click("find-replace");
    app.until("the field for the other words", |app| app.writes_in("Replace with"));
    app.write("herbata");
    app.press("cmd-enter");
    app.until("the words to be replaced", |app| app.text(TEXT).unwrap().starts_with("herbata, herbata i herbata"));
    app.wait(Duration::from_secs(1));
    assert!(app.sent().is_empty());
}

#[gpui_kit::test]
fn a_message_sealed_for_a_lost_key_says_why_it_stays_closed(cx: &mut TestAppContext) {
    let mut app = Trial::start("sealed", cx, |_| {});
    app.choose("Signing keys for the release");
    app.until("the way to try once more", |app| app.has("Try again"));
    let line = app.found(Role::Inbox, "Signing keys").unwrap();
    let failure = app.engine().store().opened(line.messages[0]).unwrap().failure;
    assert_eq!(failure.map(|error| crate::errors::explain(&error)).as_deref(), Some("This message is encrypted for a key that is not on this computer."));
    // An answer to what cannot be read quotes nothing.
    app.press("r");
    app.until("the answer", |app| app.writes_in(TEXT));
    assert!(!app.has("Show the quoted text"));
}

#[gpui_kit::test]
fn a_long_list_goes_on_below_its_first_page(cx: &mut TestAppContext) {
    let mut app = Trial::start("long", cx, |_| {});
    for nth in 0..450 {
        let raw = format!("From: Ewa <ewa@example.org>\r\nTo: Anna Nowak <anna@nowak.example>\r\nSubject: Ulotka {nth:03}\r\nMessage-ID: <ulotka-{nth}@try.example>\r\n\r\nTekst.\r\n");
        app.servers[OWN].state().deliver("Trash", &["\\Seen"], betterletter_core::oauth::now() - 60 * nth, raw);
    }
    let trash = app.row("Trash").center();
    app.within(|window, cx| {
        window.pointer_move(trash, None, cx);
        window.pointer_down(trash, MouseButton::Left, cx);
        window.pointer_up(trash, MouseButton::Left, cx);
    });
    let position = app.line("Ulotka 002").center();
    app.until("the last message", |app| {
        app.within(|window, cx| {
            let delta = ScrollDelta::Pixels(point(px(0.), px(-3000.)));
            window.dispatch_event(PlatformInput::Scroll(ScrollEvent { position, delta, ..ScrollEvent::default() }), cx);
        });
        app.within(|window, _| line(window, "Ulotka 449").is_some())
    });
}

#[gpui_kit::test]
fn an_account_with_a_pop_server_is_added_by_hand(cx: &mut TestAppContext) {
    let mut app = Trial::start("pop", cx, |_| {});
    let main = app.window;
    let ola = "ola@poczta.example";
    let pop = Pop::start(ola, "haslo", &["From: Ewa <ewa@example.org>\r\nTo: Ola <ola@poczta.example>\r\nSubject: Klucze do piwnicy\r\nMessage-ID: <1@try.example>\r\n\r\nSa u portiera.\r\n"]);
    let smtp = Fake::start(ola, "haslo", EVERYTHING, (0, 0)).unwrap();
    app.cx.update(ui::accounts::add);
    app.turn_to_new_window();
    app.fill("Email address", 0, ola);
    app.fill("Your name", 0, "Ola");
    app.click("go-on");
    // Nobody knows the domain, so the servers are asked for.
    app.click_named("Kind of server: IMAP", 0);
    app.click_named("POP", 0);
    for (nth, server) in [pop.server(), smtp.servers().1].into_iter().enumerate() {
        app.click_named("Security: TLS", 0);
        app.click_named("None", 0);
        app.fill("Host", nth, &server.host);
        app.fill("Port", nth, &server.port.to_string());
    }
    app.fill("Password", 0, "zle haslo");
    app.click("go-on");
    app.until_there("failure");
    app.fill("Password", 0, "haslo");
    app.click("go-on");
    app.until("the window to close", |app| app.cx.windows() == [main]);
    app.window = main;
    app.until("the mail", |app| app.found(Role::Inbox, "Klucze do piwnicy").is_some());
}
