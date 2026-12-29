//! What went wrong inside the app, kept in a file until the next start, and the message that reports it. Nothing leaves this
//! computer by itself: a report is a message the user reads and sends.

use std::backtrace::Backtrace;
use std::fmt::Write as _;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use gpui_kit::{App, Global};
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use rust_i18n::t;

use crate::post::Post;
use crate::{ui, update, windows};

/// Where reports go, set when the app is built. Without it the user picks who gets one.
const REPORTS: Option<&str> = option_env!("BETTERLETTER_REPORTS");
/// A fault that comes back with every message must not fill the disk.
const MOST: u64 = 64 << 10;

/// What the last run left behind, for as long as the user has neither reported nor dismissed it.
pub struct Crash(pub Option<String>);

impl Global for Crash {}

fn file(home: &Path) -> PathBuf {
    home.join("crash.txt")
}

/// Writes every panic down from now on, also one the app survives.
pub fn watch(home: &Path) {
    let file = file(home);
    let before = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic| {
        before(panic);
        if std::fs::metadata(&file).is_ok_and(|known| known.len() > MOST) {
            return;
        }
        let place = panic.location().map(ToString::to_string).unwrap_or_default();
        let thread = std::thread::current().name().unwrap_or("?").to_string();
        let text = format!("BetterLetter {}, {thread}, {place}\n{}\n{}\n", update::CURRENT, without_quotes(panic.payload_as_str().unwrap_or_default()), Backtrace::force_capture());
        let opened = std::fs::OpenOptions::new().create(true).append(true).open(&file);
        // Inside a panic there is nobody left to tell.
        let _ = opened.and_then(|mut file| file.write_all(text.as_bytes()));
    }));
}

/// The message of a panic may quote the text it failed on, and that may be someone's mail.
fn without_quotes(message: &str) -> String {
    let line = message.lines().next().unwrap_or_default();
    let mut clean = String::new();
    let mut rest = line;
    while let Some(start) = rest.find(['`', '"']) {
        let mark = &rest[start..=start];
        let end = rest[start + 1..].rfind(mark).map_or(rest.len(), |end| start + 1 + end + 1);
        clean += &rest[..start];
        clean += "[...]";
        rest = &rest[end..];
    }
    clean + rest
}

/// Takes what the last run wrote.
pub fn install(home: &Path, cx: &mut App) {
    let file = file(home);
    let crash = std::fs::read(&file).ok().map(|text| String::from_utf8_lossy(&text).into_owned());
    let _ = std::fs::remove_file(file);
    cx.set_global(Crash(crash));
}

/// Opens a message to the makers of the app, with what the last run left behind.
pub fn report(cx: &mut App) {
    // Without an account there is no message to write it in, and adding one comes first.
    if Post::of(cx).read(cx).accounts.is_empty() {
        return ui::accounts::add(cx);
    }
    let crash = cx.global_mut::<Crash>().0.take();
    let link = link(REPORTS.unwrap_or_default(), crash.as_deref());
    // The command comes from a window that is in use until it is done with.
    cx.defer(move |cx| windows::with_main(cx, move |app, window, cx| app.open_link(&link, window, cx)));
}

pub fn dismiss(cx: &mut App) {
    cx.global_mut::<Crash>().0 = None;
}

fn link(to: &str, crash: Option<&str>) -> String {
    let mut text = format!("{}\n\n\n--\nBetterLetter {}, {}, {}\n", t!("report.what_happened"), update::CURRENT, system(), std::env::consts::ARCH);
    if let Some(crash) = crash {
        let _ = write!(text, "\n{crash}");
    }
    let encode = |text: &str| utf8_percent_encode(text, NON_ALPHANUMERIC).to_string();
    format!("mailto:{to}?subject={}&body={}", encode(&t!("report.subject", version = update::CURRENT)), encode(&text))
}

fn system() -> String {
    if cfg!(target_os = "macos")
        && let Ok(output) = std::process::Command::new("/usr/bin/sw_vers").arg("-productVersion").output()
    {
        return format!("macOS {}", String::from_utf8_lossy(&output.stdout).trim());
    }
    #[cfg(target_os = "linux")]
    if let Some(name) = gtk::glib::os_info("PRETTY_NAME") {
        return name.into();
    }
    std::env::consts::OS.into()
}

#[cfg(test)]
mod tests {
    use super::{link, without_quotes};
    use crate::tests::language;

    #[test]
    fn a_report_keeps_the_words_of_mail_to_itself() {
        assert_eq!(
            without_quotes("byte index 1 is not a char boundary; it is inside 'ż' (bytes 0..2) of `żal \"mi\" `tego` domu`"),
            "byte index 1 is not a char boundary; it is inside 'ż' (bytes 0..2) of [...]"
        );
        assert_eq!(without_quotes("called `Option::unwrap()` on a `None` value"), "called [...] value");
        assert_eq!(without_quotes("index out of bounds: the len is 3\nmore"), "index out of bounds: the len is 3");
        assert_eq!(without_quotes("cut off \"here"), "cut off [...]");
    }

    #[test]
    fn a_report_is_a_message_with_what_went_wrong() {
        let _turn = language("en");
        let account = betterletter_core::Account { email: "anna@example.org".into(), ..Default::default() };
        let draft = betterletter_core::compose::mailto(&link("help@example.org", Some("panic, a & b = 100%")), &account).unwrap();
        assert_eq!(draft.to[0].email, "help@example.org");
        assert!(draft.subject.contains(crate::update::CURRENT));
        assert!(draft.text.ends_with("panic, a & b = 100%"), "{}", draft.text);
        assert!(betterletter_core::compose::mailto(&link("", None), &account).unwrap().to.is_empty());
    }
}
