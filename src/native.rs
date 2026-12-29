//! The way from a window of GPUI to the one the system knows.

use gpui_kit::{Pixels, Point, Window};
use objc2::rc::Retained;
use objc2_app_kit::{NSAlert, NSAlertStyle, NSApplication, NSApplicationActivationPolicy, NSFont, NSFontAttributeName, NSRunningApplication, NSView, NSWorkspace};
use objc2_foundation::{MainThreadMarker, NSAttributedString, NSBundle, NSDictionary, NSPoint, NSString};
use wry::raw_window_handle::{HasWindowHandle, RawWindowHandle};

/// Whether the app runs from its bundle. The system lets nobody else send notices or read the address book.
pub fn is_bundled() -> bool {
    NSBundle::mainBundle().bundleIdentifier().is_some()
}

pub fn view(window: &Window) -> Option<Retained<NSView>> {
    let RawWindowHandle::AppKit(handle) = HasWindowHandle::window_handle(window).ok()?.as_raw() else { return None };
    // SAFETY: the handle is of a window that is there, and gpui runs on the main thread.
    unsafe { Retained::retain(handle.ns_view.cast::<NSView>().as_ptr()) }
}

/// Says why the app cannot start, when there is no window yet to say it in.
pub fn alert(title: &str, text: &str) {
    if cfg!(any(test, feature = "driver")) {
        return;
    }
    let Some(main) = MainThreadMarker::new() else { return };
    let app = NSApplication::sharedApplication(main);
    app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
    let alert = NSAlert::new(main);
    alert.setAlertStyle(NSAlertStyle::Critical);
    alert.setMessageText(&NSString::from_str(title));
    alert.setInformativeText(&NSString::from_str(text));
    alert.runModal();
}

/// Brings the app of this name that runs already to the front, as a click on its icon does; whether there is one.
pub fn show_running(id: &str) -> bool {
    let running = NSRunningApplication::runningApplicationsWithBundleIdentifier(&NSString::from_str(id));
    let other = running.iter().find(|app| app.processIdentifier().unsigned_abs() != std::process::id());
    other.and_then(|app| app.bundleURL()).is_some_and(|place| NSWorkspace::sharedWorkspace().openURL(&place))
}

/// Shows what the system's dictionary says of `words`, which stand with their baseline at `at`.
pub fn look_up(words: &str, at: Point<Pixels>, window: &Window) {
    // It comes up over whatever the user does while the tests run.
    if cfg!(any(test, feature = "driver")) {
        eprintln!("would look up {words}");
        return;
    }
    let Some(view) = view(window) else { return };
    let font = NSFont::systemFontOfSize(14.);
    // SAFETY: the attribute is a font, as its name asks for.
    let words = unsafe { NSAttributedString::new_with_attributes(&NSString::from_str(words), &NSDictionary::from_slices(&[NSFontAttributeName], &[font.as_ref()])) };
    // The view counts from its lower edge.
    let at = NSPoint::new(f64::from(at.x), view.bounds().size.height - f64::from(at.y));
    view.showDefinitionForAttributedString_atPoint(Some(&words), at);
}
