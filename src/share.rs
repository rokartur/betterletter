//! The system's own way of handing something over: AirDrop, Messages, Notes, and whatever else on this computer takes it.

use std::hash::{BuildHasher as _, RandomState};
use std::path::{Path, PathBuf};

use gpui_kit::{Pixels, Point, Window};

/// Whether there is such a thing here.
pub const HERE: bool = cfg!(target_os = "macos");

/// A new folder for files that are made only to be handed over. The system clears it in its own time.
pub fn folder() -> std::io::Result<PathBuf> {
    // On Linux everyone on the computer shares `/tmp`: nobody else may read the folder, know its name before or have made it.
    let name = RandomState::new().hash_one(std::process::id());
    let folder = std::env::temp_dir().join(format!("betterletter-share-{name:016x}"));
    let mut own = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut own, 0o700);
    own.create(&folder)?;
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

#[cfg(all(test, unix))]
mod tests {
    #[test]
    fn what_is_handed_over_is_not_for_others_on_this_computer() {
        let (one, other) = (super::folder().unwrap(), super::folder().unwrap());
        assert_ne!(one, other);
        assert_eq!(std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(&one).unwrap().permissions()) & 0o777, 0o700);
        [one, other].iter().for_each(|folder| std::fs::remove_dir(folder).unwrap());
    }
}
