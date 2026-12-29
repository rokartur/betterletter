//! Which app opens the mail links of this computer: what macOS calls the default email app.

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

#[cfg(not(all(target_os = "macos", not(test))))]
pub fn known() -> Mailers {
    Mailers::default()
}

/// Asks the system to open mail links with the app at `path`; it asks the user in turn and tells `done` when that is over.
#[cfg(all(target_os = "macos", not(test)))]
pub fn choose(path: &Path, done: impl Fn() + 'static) {
    use objc2_app_kit::NSWorkspace;
    use objc2_foundation::{NSError, NSString, NSURL};
    let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
    let done = block2::RcBlock::new(move |_: *mut NSError| done());
    NSWorkspace::sharedWorkspace().setDefaultApplicationAtURL_toOpenURLsWithScheme_completionHandler(&url, &NSString::from_str("mailto"), Some(&done));
}

#[cfg(not(all(target_os = "macos", not(test))))]
pub fn choose(_: &Path, _: impl Fn() + 'static) {}
