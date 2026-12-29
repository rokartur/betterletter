//! System notifications, the app's sounds, and the Dock icon with its count.

use std::collections::BTreeSet;

use gpui_kit::{App, SharedString, SystemNotification, SystemNotificationAction};

use crate::settings::Settings;

/// What the sending of a message sounds like, and a failure.
const SENT: &str = "Submarine";
const FAILED: &str = "Sosumi";

/// Posts `title` and `body`; `tag` comes back with a click on it or on one of `actions`, each an id and its label. A
/// newer post of the same tag takes the place of an older one.
pub fn post(tag: String, title: String, body: String, actions: Vec<(&'static str, SharedString)>, cx: &App) {
    request_badges();
    let actions = actions.into_iter().map(|(id, label)| SystemNotificationAction { id: id.into(), label }).collect();
    cx.show_system_notification(SystemNotification { tag: SharedString::from(tag), title: title.into(), body: body.into(), actions });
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
pub fn sounds() -> Vec<String> {
    let mut folders = vec![std::path::PathBuf::from("/System/Library/Sounds"), std::path::PathBuf::from("/Library/Sounds")];
    folders.extend(std::env::home_dir().map(|home| home.join("Library/Sounds")));
    let files = folders.iter().filter_map(|folder| std::fs::read_dir(folder).ok()).flatten().flatten().map(|entry| entry.path());
    let sound = |path: &std::path::Path| path.extension().is_some_and(|extension| matches!(extension.to_string_lossy().to_lowercase().as_str(), "aiff" | "aif" | "wav" | "caf" | "m4a" | "mp3"));
    let names: BTreeSet<String> = files.filter(|path| sound(path)).filter_map(|path| Some(path.file_stem()?.to_string_lossy().into_owned())).collect();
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
pub fn request_badges() {}

#[cfg(all(target_os = "macos", not(any(test, feature = "driver"))))]
pub fn play(sound: &str) {
    if let Some(sound) = Some(sound).filter(|sound| !sound.is_empty()).and_then(|sound| objc2_app_kit::NSSound::soundNamed(&objc2_foundation::NSString::from_str(sound))) {
        sound.play();
    }
}

/// The driver works behind the user's back and is not to be heard either.
#[cfg(not(all(target_os = "macos", not(any(test, feature = "driver")))))]
pub fn play(_: &str) {}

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

#[cfg(not(all(target_os = "macos", not(test))))]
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

/// Lets the Dock icon jump until the user looks, as a rule asks for.
#[cfg(all(target_os = "macos", not(any(test, feature = "driver"))))]
pub fn bounce() {
    application().requestUserAttention(objc2_app_kit::NSRequestUserAttentionType::CriticalRequest);
}

#[cfg(not(all(target_os = "macos", not(any(test, feature = "driver")))))]
pub fn bounce() {}
