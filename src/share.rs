//! The system's own way of handing something over: AirDrop, Messages, Notes, and whatever else on this computer takes it.

use std::path::{Path, PathBuf};

use gpui_kit::{Pixels, Point, Window};

/// Whether there is such a thing here.
pub const HERE: bool = cfg!(target_os = "macos");

/// A new folder for files that are made only to be handed over. The system clears it in its own time.
pub fn folder() -> std::io::Result<PathBuf> {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    let folder = std::env::temp_dir().join("betterletter-share").join(format!("{:x}", now.as_micros()));
    std::fs::create_dir_all(&folder)?;
    Ok(folder)
}

/// Where one such file goes.
pub fn place(name: &str) -> std::io::Result<PathBuf> {
    Ok(folder()?.join(name))
}

/// Lets the user say who gets the file, in a menu that opens at `at`, a place in the window.
#[cfg(all(target_os = "macos", not(feature = "driver")))]
pub fn offer(path: &Path, at: Point<Pixels>, window: &Window) {
    use objc2::AllocAnyThread as _;
    use objc2::runtime::AnyObject;
    use objc2_app_kit::NSSharingServicePicker;
    use objc2_foundation::{NSArray, NSPoint, NSRect, NSRectEdge, NSSize, NSString, NSURL};
    let Some(view) = crate::native::view(window) else { return };
    let address = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
    let address: &AnyObject = &address;
    // SAFETY: an address of a file is one of the things the menu takes.
    let picker = unsafe { NSSharingServicePicker::initWithItems(NSSharingServicePicker::alloc(), &NSArray::from_slice(&[address])) };
    let (x, y) = (f64::from(f32::from(at.x)), f64::from(f32::from(at.y)));
    let y = if view.isFlipped() { y } else { view.bounds().size.height - y };
    picker.showRelativeToRect_ofView_preferredEdge(NSRect::new(NSPoint::new(x, y), NSSize::new(1., 1.)), &view, NSRectEdge::MinY);
}

/// The driver works behind the user's back and must not open menus over their screen.
#[cfg(not(all(target_os = "macos", not(feature = "driver"))))]
pub fn offer(path: &Path, at: Point<Pixels>, _: &Window) {
    eprintln!("would share {} at {at:?}", path.display());
}
