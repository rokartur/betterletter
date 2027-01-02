//! System notifications, the app's sounds and the icon in the Dock or the taskbar with its count.

use std::collections::BTreeSet;

use gpui_kit::{App, SharedString};

use crate::settings::Settings;

#[cfg(all(target_os = "linux", not(any(test, feature = "driver"))))]
mod linux;

/// What the sending of a message sounds like, and a failure.
const SENT: &str = if cfg!(target_os = "macos") { "Submarine" } else { "complete" };
const FAILED: &str = if cfg!(target_os = "macos") { "Sosumi" } else { "dialog-error" };
/// What new mail sounds like until the user picks another, and what a new rule plays.
pub const ARRIVED: &str = if cfg!(target_os = "macos") { "Pop" } else { "message-new-instant" };
pub const RULE: &str = if cfg!(target_os = "macos") { "Glass" } else { "message" };

/// A notification about mail.
pub struct Note {
    /// Comes back with a click on it or on one of `actions`. A newer one of the same tag takes the place of an older one.
    pub tag: String,
    pub title: String,
    /// The first line under the title, and what follows it; either may be empty.
    pub lead: String,
    pub text: String,
    /// The name of the person it comes from.
    #[cfg_attr(not(all(target_os = "linux", not(any(test, feature = "driver")))), expect(dead_code, reason = "only the desktops of Linux show it"))]
    pub from: Option<String>,
    /// The address it came to, where the user has several.
    #[cfg_attr(not(all(target_os = "linux", not(any(test, feature = "driver")))), expect(dead_code, reason = "only the desktops of Linux show it"))]
    pub account: Option<String>,
    /// It is taken back once the user has seen the mail.
    #[cfg_attr(not(all(target_os = "linux", not(any(test, feature = "driver")))), expect(dead_code, reason = "only the desktops of Linux take one back"))]
    pub fades: bool,
    /// Each an id and its label.
    pub actions: Vec<(&'static str, SharedString)>,
}

#[cfg(all(target_os = "linux", not(any(test, feature = "driver"))))]
pub use linux::{listen, post, shown, take_back};

#[cfg(not(all(target_os = "linux", not(any(test, feature = "driver")))))]
pub fn post(note: Note, cx: &mut App) {
    request_badges();
    let body = [note.lead, note.text].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join("\n");
    // The desktops of Linux read markup in the body: a mail could put a link of its own there, and `Q&A <draft>` would break.
    let body = if cfg!(target_os = "linux") { betterletter_core::html::escape(&body) } else { body };
    let actions = note.actions.into_iter().map(|(id, label)| gpui_kit::SystemNotificationAction { id: id.into(), label }).collect();
    cx.show_system_notification(gpui_kit::SystemNotification { tag: note.tag.into(), title: note.title.into(), body: body.into(), actions });
}

/// Calls `answered` with the tag of a notification and the button, or none for a click on the notification itself.
#[cfg(not(all(target_os = "linux", not(any(test, feature = "driver")))))]
pub fn listen(answered: fn(&str, Option<&str>, &mut App), cx: &mut App) {
    cx.on_system_notification_response(move |response, cx| answered(&response.tag, response.action_id.as_deref(), cx));
}

/// `text` in one line of at most `most` characters, cut between two words if it can be.
#[cfg(target_os = "linux")]
#[cfg_attr(all(feature = "driver", not(test)), expect(dead_code, reason = "GPUI shows the notifications of the driver"))]
fn shorten(text: &str, most: usize) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let Some((end, _)) = text.char_indices().nth(most) else { return text };
    let cut = &text[..end];
    let cut = cut.rfind(' ').filter(|at| *at > end / 2).map_or(cut, |at| &cut[..at]);
    format!("{}…", cut.trim_end_matches([' ', ',', '.', ':', ';']))
}

/// A message left.
pub fn sent(cx: &App) {
    if cx.global::<Settings>().sounds {
        play(SENT);
    }
}

/// Something the user asked for did not work.
pub fn failed(cx: &App) {
    if cx.global::<Settings>().sounds {
        play(FAILED);
    }
}

/// The names of the sounds of this computer, the user's own too.
#[cfg(not(target_os = "linux"))]
pub fn sounds() -> Vec<String> {
    let mut folders = vec![std::path::PathBuf::from("/System/Library/Sounds"), std::path::PathBuf::from("/Library/Sounds")];
    folders.extend(std::env::home_dir().map(|home| home.join("Library/Sounds")));
    let files = folders.iter().filter_map(|folder| std::fs::read_dir(folder).ok()).flatten().flatten().map(|entry| entry.path());
    let sound = |path: &std::path::Path| path.extension().is_some_and(|extension| matches!(extension.to_string_lossy().to_lowercase().as_str(), "aiff" | "aif" | "wav" | "caf" | "m4a" | "mp3"));
    let names: BTreeSet<String> = files.filter(|path| sound(path)).filter_map(|path| Some(path.file_stem()?.to_string_lossy().into_owned())).collect();
    names.into_iter().collect()
}

/// The files of the sounds of this computer: the user's own first, and those every desktop has last.
#[cfg(target_os = "linux")]
fn sound_files() -> impl Iterator<Item = std::path::PathBuf> {
    use gtk::glib;
    let inside = |folder: std::path::PathBuf| std::fs::read_dir(folder).into_iter().flatten().flatten().map(|entry| entry.path());
    let folders = std::iter::once(glib::user_data_dir()).chain(glib::system_data_dirs()).map(|folder| folder.join("sounds"));
    folders
        .flat_map(move |folder| {
            let mut themes: Vec<_> = inside(folder.clone()).filter(|path| path.is_dir()).collect();
            themes.sort_by_key(|theme| (theme.ends_with("freedesktop"), theme.clone()));
            std::iter::once(folder).chain(themes.into_iter().map(|theme| theme.join("stereo")))
        })
        .flat_map(inside)
        .filter(|path| path.extension().is_some_and(|extension| matches!(extension.to_string_lossy().to_lowercase().as_str(), "oga" | "ogg" | "wav" | "flac")))
}

/// The names of the sounds of this computer, the user's own too. Those for testing loudspeakers are not meant for this.
#[cfg(target_os = "linux")]
pub fn sounds() -> Vec<String> {
    let names: BTreeSet<String> = sound_files().filter_map(|path| Some(path.file_stem()?.to_string_lossy().into_owned())).filter(|name| !name.starts_with("audio-")).collect();
    names.into_iter().collect()
}

/// Asks for badges beside alerts and sounds: macOS hides the Dock badge of an app that posts notifications without the
/// badge permission.
#[cfg(all(target_os = "macos", not(test)))]
pub fn request_badges() {
    use objc2_user_notifications::{UNAuthorizationOptions, UNUserNotificationCenter};
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        // UserNotifications aborts outside an app bundle.
        if !crate::native::is_bundled() {
            return;
        }
        // The notification service answers slowly, so the request waits off the main thread.
        std::thread::spawn(|| {
            let done = block2::RcBlock::new(|_: objc2::runtime::Bool, _: *mut objc2_foundation::NSError| {});
            let options = UNAuthorizationOptions::Alert | UNAuthorizationOptions::Sound | UNAuthorizationOptions::Badge;
            UNUserNotificationCenter::currentNotificationCenter().requestAuthorizationWithOptions_completionHandler(options, &done);
        });
    });
}

#[cfg(not(all(target_os = "macos", not(test))))]
#[cfg_attr(all(target_os = "linux", not(any(test, feature = "driver"))), expect(dead_code, reason = "Linux posts through D-Bus directly"))]
pub fn request_badges() {}

#[cfg(all(target_os = "macos", not(any(test, feature = "driver"))))]
pub fn play(sound: &str) {
    if let Some(sound) = Some(sound).filter(|sound| !sound.is_empty()).and_then(|sound| objc2_app_kit::NSSound::soundNamed(&objc2_foundation::NSString::from_str(sound))) {
        sound.play();
    }
}

/// The driver works behind the user's back and is not to be heard either.
#[cfg(any(test, feature = "driver", not(any(target_os = "macos", target_os = "linux"))))]
pub fn play(_: &str) {}

#[cfg(all(target_os = "linux", not(any(test, feature = "driver"))))]
pub fn play(sound: &str) {
    use std::process::{Command, Stdio};
    use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
    /// More at once are only noise.
    const MOST: usize = 4;
    static PLAYING: AtomicUsize = AtomicUsize::new(0);
    if sound.is_empty() || PLAYING.try_update(Relaxed, Relaxed, |playing| (playing < MOST).then_some(playing + 1)).is_err() {
        return;
    }
    let sound = sound.to_string();
    std::thread::spawn(move || {
        if let Some(file) = sound_files().find(|path| path.file_stem().is_some_and(|name| name.to_string_lossy() == sound)) {
            let play = |player: &str| Command::new(player).arg(&file).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|status| status.success());
            // PipeWire's own player, or the one of PulseAudio.
            let _ = play("pw-play") || play("paplay");
        }
        PLAYING.fetch_sub(1, Relaxed);
    });
}

#[cfg(all(target_os = "macos", not(test)))]
fn application() -> objc2::rc::Retained<objc2_app_kit::NSApplication> {
    objc2_app_kit::NSApplication::sharedApplication(objc2_foundation::MainThreadMarker::new().expect("gpui runs on the main thread"))
}

/// The Dock icon's badge: the count, or none at 0.
#[cfg(all(target_os = "macos", not(test)))]
pub fn set_badge(count: usize) {
    let label = (count > 0).then(|| objc2_foundation::NSString::from_str(&count.to_string()));
    application().dockTile().setBadgeLabel(label.as_deref());
}

/// The count on the icon in the taskbar, in the words of Unity, which KDE's taskbar and the docks of others know too.
#[cfg(all(target_os = "linux", not(any(test, feature = "driver"))))]
pub fn set_badge(count: usize) {
    use std::collections::HashMap;

    use gtk::gio;
    use gtk::glib::prelude::*;
    thread_local! {
        /// Kept, for the taskbar forgets the count of one that hangs up.
        static BUS: Option<gio::DBusConnection> = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE).ok().inspect(|bus| {
            // Else the end of the bus would be the end of the app.
            bus.set_exit_on_close(false);
        });
        static SHOWN: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }
    if SHOWN.replace(count) == count {
        return;
    }
    let Some(bus) = BUS.with(Clone::clone) else { return };
    let what = HashMap::from([("count", (count as i64).to_variant()), ("count-visible", (count > 0).to_variant())]);
    let news = (format!("application://{}.desktop", crate::APP_ID), what).to_variant();
    if let Err(error) = bus.emit_signal(None, "/com/rokartur/BetterLetter", "com.canonical.Unity.LauncherEntry", "Update", Some(&news)) {
        eprintln!("betterletter: {error}");
    }
}

#[cfg(any(test, all(feature = "driver", not(target_os = "macos")), not(any(target_os = "macos", target_os = "linux"))))]
pub fn set_badge(_: usize) {}

/// The look of `LOOKS` the Dock icon has while the app runs. The first is left to the system, which draws the bundle's
/// icon with glass, and dark or tinted when the user has icons that way.
#[cfg(all(target_os = "macos", not(test)))]
pub fn set_icon(look: &str) {
    use objc2::AnyThread as _;
    use objc2_app_kit::NSImage;
    let picture = crate::ui::icons::LOOKS.iter().skip(1).find(|(own, _)| *own == look);
    let picture = picture.and_then(|(_, picture)| NSImage::initWithData(NSImage::alloc(), &objc2_foundation::NSData::with_bytes(picture)));
    // SAFETY: AppKit takes None: the property is null_resettable.
    unsafe { application().setApplicationIconImage(picture.as_deref()) };
}

#[cfg(not(all(target_os = "macos", not(test))))]
pub fn set_icon(_: &str) {}

/// Lets the icon in the Dock jump, or the one in the taskbar light up, until the user looks, as a rule asks for.
#[cfg(all(target_os = "macos", not(any(test, feature = "driver"))))]
pub fn bounce(_: &mut App) {
    application().requestUserAttention(objc2_app_kit::NSRequestUserAttentionType::CriticalRequest);
}

#[cfg(not(all(target_os = "macos", not(any(test, feature = "driver")))))]
pub fn bounce(cx: &mut App) {
    if !cfg!(feature = "driver") {
        crate::windows::in_main(cx, |_, window, _| window.request_attention());
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use gpui_kit::TestAppContext;

    #[gpui_kit::test]
    fn a_mail_puts_no_markup_into_a_notification(cx: &mut TestAppContext) {
        cx.update(|cx| {
            cx.set_app_identity("id", "BetterLetter");
            super::post(super::Note { tag: "1".into(), title: "Ola".into(), lead: String::new(), text: "Q&A <a href=\"https://evil.example\">x</a>".into(), from: None, account: None, fades: true, actions: Vec::new() }, cx);
        });
        assert_eq!(cx.shown_system_notifications()[0].body, "Q&amp;A &lt;a href=&quot;https://evil.example&quot;&gt;x&lt;/a&gt;");
    }

    #[test]
    fn a_long_text_ends_between_two_words() {
        assert_eq!(super::shorten(" Do\n jutra ", 20), "Do jutra");
        assert_eq!(super::shorten("Zażółć gęślą, jaźń", 14), "Zażółć gęślą…");
        assert_eq!(super::shorten("Zażółćgęślą", 6), "Zażółć…");
    }
}
