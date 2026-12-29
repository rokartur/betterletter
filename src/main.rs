//! BetterLetter, a mail client for any address: iCloud, Outlook, Google or a custom domain.

mod a11y;
mod accent;
mod acts;
mod app;
mod contacts;
mod crash;
mod dates;
#[cfg(any(test, feature = "demo"))]
mod demo;
mod detect;
mod downloads;
mod errors;
mod files;
mod given;
#[cfg(target_os = "linux")]
mod instance;
mod keys;
mod mailer;
mod menus;
#[cfg(target_os = "macos")]
mod native;
mod news;
mod notify;
mod paper;
mod pictures;
mod post;
mod settings;
mod share;
mod spelling;
#[cfg(test)]
mod trial;
mod ui;
mod update;
#[cfg(target_os = "linux")]
mod webkit;
mod windows;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use betterletter_core::engine::{Engine, Event};
use betterletter_core::secrets::{self, Secrets};
use betterletter_core::{Condition, Conditions, Error, Place, Role as Purpose, Smart, Test, What};
use gpui_kit::*;
use rust_i18n::t;

use crate::post::Post;
use crate::settings::Settings;

rust_i18n::i18n!("locales", fallback = "en");

/// `t!` as text an element takes.
macro_rules! tr {
    ($($text:tt)*) => { gpui_kit::SharedString::from(rust_i18n::t!($($text)*).into_owned()) };
}
pub(crate) use tr;

/// The key of a text that speaks of something only a Mac has, or of the one that stands for it elsewhere.
const fn here_or(mac: &'static str, here: &'static str) -> &'static str {
    if cfg!(target_os = "macos") { mac } else { here }
}

pub(crate) const APP_ID: &str = "com.rokartur.BetterLetter";

/// The folder of the mail and the settings; `BETTERLETTER_HOME` names another one, to try things in.
fn home() -> PathBuf {
    if let Some(home) = std::env::var_os("BETTERLETTER_HOME").filter(|home| !home.is_empty()) {
        return PathBuf::from(home);
    }
    let user = std::env::home_dir().expect("a home directory");
    if cfg!(target_os = "macos") {
        user.join("Library/Application Support/BetterLetter")
    } else if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA").map_or_else(|| user.join("AppData/Local"), PathBuf::from).join("BetterLetter")
    } else {
        std::env::var_os("XDG_DATA_HOME").map_or_else(|| user.join(".local/share"), PathBuf::from).join("betterletter")
    }
}

/// Makes the folder, for nobody else on this computer to look into.
fn make_home(home: &Path) -> std::io::Result<()> {
    let mut folder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut folder, 0o700);
    folder.recursive(true).create(home)
}

fn say_and_leave(problem: impl std::fmt::Display) -> ! {
    eprintln!("betterletter: {problem}");
    #[cfg(target_os = "macos")]
    native::alert(&t!("start.failed"), &problem.to_string());
    std::process::exit(1)
}

fn start_engine(home: &Path, settings: &Settings) -> betterletter_core::Result<(Engine, async_channel::Receiver<Event>)> {
    #[cfg(feature = "demo")]
    if std::env::var_os("BETTERLETTER_HOME").is_none() {
        return demo::engine(home, settings);
    }
    // A home of one's own keeps its passwords to itself, so that trying things never touches the real ones.
    let secrets: Arc<dyn Secrets> = if std::env::var_os("BETTERLETTER_HOME").is_some() { Arc::new(secrets::File::new(home.join("secrets.json"))) } else { Arc::new(secrets::Keychain) };
    // Nor does a build made for trying things ask for the keys in the user's keychain.
    #[cfg(all(target_os = "macos", not(feature = "driver")))]
    let keyring = Arc::new(betterletter_core::keyring::System);
    #[cfg(not(all(target_os = "macos", not(feature = "driver"))))]
    let keyring = Arc::new(betterletter_core::keyring::Nobody);
    Engine::open(home, secrets, keyring, settings.apps(), settings.options())
}

fn main() {
    #[cfg(feature = "demo")]
    let home = demo::home().unwrap_or_else(home);
    #[cfg(not(feature = "demo"))]
    let home = home();
    crash::watch(&home);
    let settings = Settings::read(&home);
    rust_i18n::set_locale(settings.language.code());
    dates::follow_system();
    // Two of them on the same mail would send everything twice. The lock goes with the process.
    let lock = make_home(&home).and_then(|()| std::fs::File::create(home.join("lock")));
    let lock = lock.unwrap_or_else(|error| say_and_leave(errors::explain(&Error::file(&home, error))));
    if matches!(lock.try_lock(), Err(std::fs::TryLockError::WouldBlock)) {
        #[cfg(target_os = "macos")]
        if native::show_running(APP_ID) {
            return;
        }
        #[cfg(target_os = "linux")]
        if instance::hand_over(&home, &std::env::args().skip(1).filter_map(|word| given::anywhere(&word)).collect::<Vec<_>>()) {
            return;
        }
        say_and_leave(t!("start.running"));
    }
    let (engine, news) = start_engine(&home, &settings).unwrap_or_else(|error| say_and_leave(errors::explain(&error)));

    let (hand, handed) = async_channel::unbounded();
    let given: Vec<String> = std::env::args().skip(1).filter(|word| given::is_given(word)).collect();
    if !given.is_empty() {
        let _ = hand.try_send(given);
    }
    #[cfg(target_os = "linux")]
    if let Err(error) = instance::listen(&home, hand.clone()) {
        eprintln!("betterletter: {}: {error}", home.display());
    }
    let app = gpui_kit::application().with_assets(ui::icons::Icons);
    // Registered before run: what launches the app arrives before its window exists and waits in the channel.
    app.on_open_urls(move |urls| _ = hand.try_send(urls));
    // A click on the Dock icon with every window closed.
    app.on_reopen(|cx| {
        if cx.windows().is_empty() {
            windows::with_main(cx, |_, _, _| {});
        }
    });
    app.run(move |cx| {
        set_up(engine, news, home, settings, cx);
        if !cfg!(target_os = "macos") {
            cx.on_window_closed(|cx, _| {
                #[cfg(target_os = "linux")]
                webkit::quit_if_done(cx);
                #[cfg(not(target_os = "linux"))]
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();
        }
        windows::with_main(cx, |_, _, _| {});
        cx.spawn(async move |cx| {
            while let Ok(given) = handed.recv().await {
                cx.update(|cx| given::open(given, cx));
            }
        })
        .detach();
        // A bundle comes to the front by itself, unless whoever opened it wants it to stay behind.
        #[cfg(target_os = "macos")]
        let behind = native::is_bundled();
        #[cfg(not(target_os = "macos"))]
        let behind = false;
        if !behind {
            cx.activate(true);
        }
        // Held until the process ends.
        std::mem::forget(lock);
    });
}

/// Everything a window needs around it.
fn set_up(engine: Engine, news: async_channel::Receiver<Event>, home: PathBuf, settings: Settings, cx: &mut App) -> Entity<Post> {
    speak_with_the_kit();
    gpui_kit::init(cx);
    cx.set_app_identity(APP_ID, "BetterLetter");
    cx.set_global(settings);
    windows::install(cx);
    a11y::follow_reduced_motion(cx);
    #[cfg(all(target_os = "linux", not(test)))]
    accent::follow(cx);
    ui::theme::load_fonts(cx);
    keys::bind(&keys::read(&home), cx);
    pictures::Pictures::install(&home, cx);
    crash::install(&home, cx);
    let post = Post::install(engine.clone(), news, home, cx);
    update::Updates::install(cx);
    contacts::Contacts::install(cx);
    settle_in(&post, cx);
    app_actions(cx);
    menus::install(cx);
    notify::set_icon(&cx.global::<Settings>().icon);
    news::follow(&post, cx);
    cx.on_app_quit(move |cx| {
        downloads::quit(cx);
        let (engine, update) = (engine.clone(), update::waiting(cx));
        // In the future, not before it: the windows close in between, and their drafts are saved as they do.
        async move {
            engine.close(Duration::from_secs(2));
            if let Some(staged) = update {
                update::finish(&staged);
            }
        }
    })
    .detach();
    let awake = post.clone();
    cx.on_system_wake(move |cx| awake.read(cx).engine.refresh()).detach();
    post
}

/// Gives the controls of the kit the words of `locales/kit.json`: it knows no Polish, and its English shouts Every Word.
fn speak_with_the_kit() {
    use gpui_kit::component as gpui_component;
    // Tests start the app many times over, and the kit takes words only once.
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        rust_i18n::extend!(gpui_component);
    });
}

/// Someone new finds a first smart mailbox already made: what they looked at today.
fn settle_in(post: &Entity<Post>, cx: &mut App) {
    if cx.global::<Settings>().settled_in {
        return;
    }
    let looked_at = Condition::new(What::Viewed, Test::Within, "1");
    let mut today = Smart { name: tr!("smart.today").to_string(), conditions: Conditions { all: true, list: vec![looked_at] }, ..Smart::default() };
    if let Err(error) = post.read(cx).engine.save_smart(&mut today) {
        eprintln!("betterletter: {error}");
    }
    settings::change(cx, |settings| settings.settled_in = true);
}

/// What works without a window too; on macOS the app lives on when the last one closes.
fn app_actions(cx: &mut App) {
    cx.on_action(|_: &keys::Quit, cx| cx.quit());
    cx.on_action(|_: &keys::HideApp, cx| cx.hide());
    cx.on_action(|_: &keys::HideOthers, cx| cx.hide_other_apps());
    cx.on_action(|_: &keys::ShowAll, cx| cx.unhide_other_apps());
    cx.on_action(|_: &keys::About, cx| menus::about(cx));
    cx.on_action(|_: &keys::OpenSettings, cx| ui::settings::open(ui::settings::Page::General, cx));
    cx.on_action(|_: &keys::AddAccount, cx| ui::accounts::add(cx));
    cx.on_action(|_: &keys::ShowActivity, cx| ui::activity::open(cx));
    cx.on_action(|_: &keys::CheckConnection, cx| ui::doctor::open(cx));
    cx.on_action(|_: &keys::CheckForUpdates, cx| update::Updates::of(cx).update(cx, |updates, cx| updates.look(true, cx)));
    cx.on_action(|_: &keys::ReportProblem, cx| crash::report(cx));
    cx.on_action(|_: &keys::ToggleOffline, cx| post::set_offline(!Post::of(cx).read(cx).is_offline(), cx));
    cx.on_action(|_: &keys::NewMessage, cx| windows::with_main(cx, |betterletter, window, cx| betterletter.new_message(window, cx)));
    cx.on_action(|_: &keys::ShowMain, cx| windows::with_main(cx, |_, _, _| {}));
    cx.on_action(|_: &keys::ShowInbox, cx| windows::with_main(cx, |betterletter, window, cx| betterletter.go(Place::Role(Purpose::Inbox), window, cx)));
    cx.on_action(|_: &keys::NewWindow, cx| windows::open_main(Place::Role(Purpose::Inbox), None, false, cx));
    cx.on_action(|_: &keys::NewTab, cx| windows::open_tab(cx));
    cx.on_action(|_: &keys::MinimizeWindow, cx| in_active_window(cx, |window| window.minimize_window()));
    cx.on_action(|_: &keys::ZoomWindow, cx| in_active_window(cx, |window| window.zoom_window()));
    cx.on_action(|_: &keys::FullScreen, cx| in_active_window(cx, |window| window.toggle_fullscreen()));
    cx.on_action(|_: &keys::CloseWindow, cx| in_active_window(cx, |window| window.remove_window()));
    cx.on_action(|_: &keys::CloseAllWindows, cx| {
        // The window the command came from is in use until then.
        cx.defer(|cx| {
            for window in cx.windows() {
                let _ = window.update(cx, |_, window, _| window.remove_window());
            }
        });
    });
}

fn in_active_window(cx: &mut App, run: fn(&mut Window)) {
    // The command may have come from that very window, which is in use until the keys are done with.
    cx.defer(move |cx| {
        if let Some(window) = cx.active_window() {
            let _ = window.update(cx, |_, window, _| run(window));
        }
    });
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};
    use std::path::Path;
    use std::sync::{Mutex, MutexGuard};

    static LANGUAGE: Mutex<()> = Mutex::new(());

    /// The language is one for the whole process, so tests that read text take turns.
    pub fn language(code: &str) -> MutexGuard<'static, ()> {
        let turn = LANGUAGE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        rust_i18n::set_locale(code);
        turn
    }

    fn sources(folder: &Path, text: &mut String) {
        for entry in std::fs::read_dir(folder).unwrap().flatten() {
            if entry.path().is_dir() {
                sources(&entry.path(), text);
            } else if entry.path().extension().is_some_and(|extension| extension == "rs") {
                *text += &std::fs::read_to_string(entry.path()).unwrap();
            }
        }
    }

    /// Every `"word.word_word"` in the sources; not all are keys, but every key looks like that. Names of files do too.
    fn quoted(text: &str) -> BTreeSet<&str> {
        let key = |word: &&str| {
            word.split_once('.').is_some_and(|(first, rest)| !first.is_empty() && !matches!(rest, "" | "json"))
                && word.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '_'))
        };
        text.split('"').filter(key).collect()
    }

    #[test]
    fn every_text_is_there_in_both_languages_and_used() {
        let mut file: BTreeMap<String, serde_json::Value> = serde_json::from_str(include_str!("../locales/app.json")).unwrap();
        file.remove("_version");
        let mut code = String::new();
        sources(Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/src")), &mut code);
        let used = quoted(&code);
        for (key, texts) in &file {
            let (en, pl) = (texts["en"].as_str().unwrap_or_default(), texts["pl"].as_str().unwrap_or_default());
            assert!(!en.is_empty() && !pl.is_empty(), "{key} lacks a language");
            let blanks = |text: &str| text.split("%{").skip(1).map(|rest| rest.split('}').next().unwrap().to_string()).collect::<BTreeSet<_>>();
            assert_eq!(blanks(en), blanks(pl), "{key} fills other blanks in Polish");
            assert!(used.contains(key.as_str()), "{key} is used nowhere");
        }
        // The other way round: what the sources ask for by a family's name must exist.
        let families: BTreeSet<&str> = file.keys().filter_map(|key| key.split('.').next()).collect();
        let missing: Vec<_> = used.iter().filter(|key| families.contains(key.split('.').next().unwrap()) && !file.contains_key(**key)).collect();
        assert!(missing.is_empty(), "no text for {missing:?}");
    }

    #[test]
    fn every_text_field_has_the_menu_of_the_app() {
        // The kit's own call up one of the system's; `ui::field` is where they get this one.
        let mut code = String::new();
        sources(Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/src")), &mut code);
        for kind in ["Input", "Textarea", "Editor"] {
            let made = format!("{kind}::new(");
            assert_eq!(code.match_indices(&made).filter(|(at, _)| !code[..*at].ends_with(char::is_alphanumeric)).count(), 1, "{kind}");
        }
    }

    #[test]
    fn the_kit_still_asks_for_every_word_it_is_given() {
        use gpui_kit::component as kit;
        let file: BTreeMap<String, serde_json::Value> = serde_json::from_str(include_str!("../locales/kit.json")).unwrap();
        for (key, texts) in file.iter().filter(|(key, _)| *key != "_version") {
            let key = key.strip_prefix("gpui_component.").expect("the kit's name in front");
            assert!(kit::_rust_i18n_try_translate("en", key).is_some(), "the kit has no {key}");
            assert!(texts["pl"].as_str().is_some_and(|text| !text.is_empty()), "{key} lacks Polish");
        }
        super::speak_with_the_kit();
        assert_eq!(kit::_rust_i18n_translate("pl", "Input.Select All"), "Zaznacz wszystko");
        assert_eq!(kit::_rust_i18n_translate("en", "Input.Cut"), "Cut");
    }
}
