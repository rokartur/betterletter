//! Which app opens the mail links of this computer: the default email app of the system.

use std::path::{Path, PathBuf};

use crate::files::Program;

/// The app that opens `mailto:` links, and all that could, by their names.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Mailers {
    pub chosen: Option<PathBuf>,
    pub all: Vec<Program>,
}

#[cfg(all(target_os = "macos", not(test)))]
pub fn known() -> Mailers {
    use objc2_app_kit::NSWorkspace;
    use objc2_foundation::{NSString, NSURL};
    let Some(link) = NSURL::URLWithString(&NSString::from_str("mailto:")) else { return Mailers::default() };
    let workspace = NSWorkspace::sharedWorkspace();
    let path = |url: &NSURL| url.path().map(|path| PathBuf::from(path.to_string()));
    let chosen = workspace.URLForApplicationToOpenURL(&link).and_then(|url| path(&url));
    let mut all: Vec<Program> = Vec::new();
    for url in workspace.URLsForApplicationsToOpenURL(&link) {
        let Some(program) = path(&url).map(|path| crate::files::program(&path)) else { continue };
        // Of several copies of one app only the chosen one counts, else the first the system names.
        match all.iter_mut().find(|own| own.name == program.name) {
            Some(own) if chosen.as_ref() == Some(&program.path) => *own = program,
            Some(_) => {}
            None => all.push(program),
        }
    }
    all.sort_by_key(|program| program.name.to_lowercase());
    Mailers { chosen, all }
}

#[cfg(all(target_os = "linux", not(test)))]
const LINKS: &str = "x-scheme-handler/mailto";

#[cfg(all(target_os = "linux", not(test)))]
pub fn known() -> Mailers {
    use crate::files::program;
    use gtk::gio::AppInfo;
    let chosen = AppInfo::default_for_type(LINKS, false).as_ref().and_then(program).map(|program| program.path);
    let mut all: Vec<Program> = AppInfo::all_for_type(LINKS).iter().filter_map(program).collect();
    all.sort_by_key(|program| program.name.to_lowercase());
    Mailers { chosen, all }
}

#[cfg(any(test, not(any(target_os = "macos", target_os = "linux"))))]
pub fn known() -> Mailers {
    Mailers::default()
}

/// Asks the system to open mail links with the app at `path`; macOS asks the user in turn. It tells `done` when that is over.
#[cfg(all(target_os = "macos", not(test)))]
pub fn choose(path: &Path, done: impl Fn() + 'static) {
    use objc2_app_kit::NSWorkspace;
    use objc2_foundation::{NSError, NSString, NSURL};
    let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
    let done = block2::RcBlock::new(move |_: *mut NSError| done());
    NSWorkspace::sharedWorkspace().setDefaultApplicationAtURL_toOpenURLsWithScheme_completionHandler(&url, &NSString::from_str("mailto"), Some(&done));
}

#[cfg(all(target_os = "linux", not(test)))]
pub fn choose(path: &Path, done: impl Fn() + 'static) {
    use gtk::gio::{DesktopAppInfo, prelude::*};
    let chosen = DesktopAppInfo::from_filename(path).map(|own| own.set_as_default_for_type(LINKS));
    if let Some(Err(error)) = chosen {
        eprintln!("betterletter: {error}");
    }
    done();
}

#[cfg(any(test, not(any(target_os = "macos", target_os = "linux"))))]
pub fn choose(_: &Path, _: impl Fn() + 'static) {}
