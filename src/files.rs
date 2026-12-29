//! The files of messages as the views show them: how large, which icon, and opening and saving them.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use betterletter_core::Error;
use gpui_kit::component::{Icon, IconName};
use gpui_kit::{App, Image, PathPromptOptions, SharedString, Task, Window};

use crate::keys;
use crate::settings::Settings;
use crate::ui::icons::AppIcon;

/// `840 B`, `12 KB`, `3,4 MB`, with the comma or point of the app's language.
pub fn size_text(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    if bytes < 1000 {
        return format!("{bytes} B");
    }
    let (mut size, mut unit) = (bytes as f64 / 1000., 0);
    while size >= 999.5 && unit + 1 < UNITS.len() {
        size /= 1000.;
        unit += 1;
    }
    let text = if size < 9.95 && unit > 0 { format!("{size:.1}") } else { format!("{size:.0}") };
    let text = if &*rust_i18n::locale() == "pl" { text.replace('.', ",") } else { text };
    format!("{text} {}", UNITS[unit])
}

/// `PDF · 2,4 MB`.
pub fn details(name: &str, bytes: u64) -> SharedString {
    let kind = Path::new(name).extension().map(|kind| kind.to_string_lossy().to_uppercase()).filter(|kind| kind.len() <= 5);
    match kind {
        Some(kind) => format!("{kind} · {}", size_text(bytes)).into(),
        None => size_text(bytes).into(),
    }
}

pub fn icon(mime: &str) -> Icon {
    match mime.split('/').next().unwrap_or_default() {
        "image" => AppIcon::Image.into(),
        "message" => AppIcon::Mail.into(),
        "text" => IconName::FileText.into(),
        _ => IconName::File.into(),
    }
}

/// Where files are saved unless the user picks another folder: the one of the settings, else the system's downloads.
pub fn downloads(cx: &App) -> PathBuf {
    if let Some(own) = cx.global::<Settings>().downloads.clone().filter(|own| own.is_dir()) {
        return own;
    }
    #[cfg(target_os = "linux")]
    if let Some(downloads) = gtk::glib::user_special_dir(gtk::glib::UserDirectory::Downloads).filter(|downloads| downloads.is_dir()) {
        return downloads;
    }
    let home = std::env::home_dir().unwrap_or_default();
    let downloads = home.join("Downloads");
    if downloads.is_dir() { downloads } else { home }
}

/// What the system's panel lets the user pick.
#[derive(Clone, Copy, PartialEq)]
pub enum Wanted {
    File,
    Files,
    Folder,
    /// Files and folders, as many as the user likes.
    All,
}

/// Lets the user pick files or folders; nothing when they give up. `prompt` is what the button says.
pub fn pick(what: Wanted, prompt: SharedString, cx: &mut App) -> Task<Vec<PathBuf>> {
    #[cfg(feature = "driver")]
    if let Some(paths) = scripted() {
        return Task::ready(paths);
    }
    let picked = cx.prompt_for_paths(PathPromptOptions {
        files: what != Wanted::Folder,
        directories: matches!(what, Wanted::Folder | Wanted::All),
        multiple: matches!(what, Wanted::Files | Wanted::All),
        prompt: Some(prompt),
    });
    cx.spawn(async move |_| picked.await.ok().and_then(Result::ok).flatten().unwrap_or_default())
}

/// Asks where a new file goes, and offers `name` in the downloads.
pub fn pick_new(name: &str, cx: &mut App) -> Task<Option<PathBuf>> {
    #[cfg(feature = "driver")]
    if let Some(paths) = scripted() {
        return Task::ready(paths.first().map(|folder| free_path(folder, name)));
    }
    let picked = cx.prompt_for_new_path(&downloads(cx), Some(name));
    cx.spawn(async move |_| picked.await.ok().and_then(Result::ok).flatten())
}

/// The driver cannot reach into the system's panels: the file `BETTERLETTER_PICK` names says line by line what they give.
#[cfg(feature = "driver")]
fn scripted() -> Option<Vec<PathBuf>> {
    let picks = std::fs::read_to_string(std::env::var_os("BETTERLETTER_PICK")?).ok()?;
    Some(picks.lines().map(PathBuf::from).collect())
}

/// A path in `folder` that is still free: `plan.pdf`, then `plan 2.pdf`.
pub fn free_path(folder: &Path, name: &str) -> PathBuf {
    let first = folder.join(name);
    if !first.exists() {
        return first;
    }
    let (stem, extension) = match name.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() => (stem, format!(".{extension}")),
        _ => (name, String::new()),
    };
    (2..).map(|number| folder.join(format!("{stem} {number}{extension}"))).find(|path| !path.exists()).expect("a free name")
}

/// Copies a file of a message to where the user wants it.
pub fn save(from: &Path, to: &Path) -> Result<(), Error> {
    std::fs::copy(from, to).map(|_| ()).map_err(|error| Error::file(to, error))
}

pub fn open(path: &Path, cx: &App) {
    // The driver works behind the user's back and must not open programs in front of them.
    if cfg!(feature = "driver") { eprintln!("would open {}", path.display()) } else { cx.open_with_system(path) }
}

/// Quick Look, where the system has it; elsewhere the file is opened.
pub fn look(path: &Path, window: &mut Window, cx: &App) {
    if cfg!(feature = "driver") {
        eprintln!("would look at {}", path.display());
    } else if window.can_preview_files() {
        window.preview_file(path, &keys::QuickLook);
    } else {
        open(path, cx);
    }
}

/// Shows an address of the network in the user's browser.
pub fn browse(address: &str, cx: &App) {
    if cfg!(feature = "driver") { eprintln!("would browse {address}") } else { cx.open_url(address) }
}

/// A program that opens files of some kind.
#[derive(Clone, Debug, PartialEq)]
pub struct Program {
    pub name: SharedString,
    pub path: PathBuf,
}

pub fn open_with(path: &Path, program: &Path) -> Result<(), Error> {
    if cfg!(feature = "driver") {
        eprintln!("would open {} with {}", path.display(), program.display());
        return Ok(());
    }
    #[cfg(target_os = "linux")]
    let opened = {
        use gtk::gio::prelude::*;
        use gtk::gio::{AppLaunchContext, DesktopAppInfo, File};
        let gone = || std::io::Error::from(std::io::ErrorKind::NotFound);
        DesktopAppInfo::from_filename(program).ok_or_else(gone).and_then(|own| own.launch(&[File::for_path(path)], AppLaunchContext::NONE).map_err(std::io::Error::other))
    };
    #[cfg(not(target_os = "linux"))]
    let opened = std::process::Command::new("/usr/bin/open").arg("-a").arg(program).arg(path).spawn().map(|_| ());
    opened.map_err(|error| Error::file(program, error))
}

/// The program a desktop entry describes, if it has a file.
#[cfg(target_os = "linux")]
pub fn program(entry: &gtk::gio::AppInfo) -> Option<Program> {
    use gtk::gio::prelude::*;
    Some(Program { name: entry.display_name().to_string().into(), path: entry.downcast_ref::<gtk::gio::DesktopAppInfo>()?.filename()? })
}

/// The program at `path`, by the name the Finder shows.
#[cfg(target_os = "macos")]
pub fn program(path: &Path) -> Program {
    use objc2_foundation::{NSFileManager, NSString};
    let shown = NSFileManager::defaultManager().displayNameAtPath(&NSString::from_str(&path.to_string_lossy())).to_string();
    Program { name: shown.strip_suffix(".app").unwrap_or(&shown).to_string().into(), path: path.to_path_buf() }
}

/// The program's own icon, as the system shows it.
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub fn program_icon(program: &Path) -> Option<Arc<Image>> {
    use std::cell::RefCell;
    use std::collections::HashMap;
    thread_local! {
        // Drawing one takes the system a few milliseconds, and a menu shows a dozen.
        static DRAWN: RefCell<HashMap<PathBuf, Option<Arc<Image>>>> = RefCell::default();
    }
    if let Some(known) = DRAWN.with_borrow(|drawn| drawn.get(program).cloned()) {
        return known;
    }
    let icon = draw_icon(program);
    DRAWN.with_borrow_mut(|drawn| drawn.insert(program.to_path_buf(), icon.clone()));
    icon
}

#[cfg(target_os = "macos")]
fn draw_icon(program: &Path) -> Option<Arc<Image>> {
    use objc2::AnyThread as _;
    use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep, NSWorkspace};
    use objc2_foundation::{NSDictionary, NSPoint, NSRect, NSSize, NSString};
    let icon = NSWorkspace::sharedWorkspace().iconForFile(&NSString::from_str(&program.to_string_lossy()));
    // Twice as large as it is shown, for screens with two dots in the place of one.
    let mut size = NSRect::new(NSPoint::new(0., 0.), NSSize::new(32., 32.));
    let drawn = unsafe { icon.CGImageForProposedRect_context_hints(&mut size, None, None) }?;
    let picture = NSBitmapImageRep::initWithCGImage(NSBitmapImageRep::alloc(), &drawn);
    let bytes = unsafe { picture.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new()) }?;
    Some(Arc::new(Image::from_bytes(gpui_kit::ImageFormat::Png, bytes.to_vec())))
}

// ponytail: only what programs install for every icon theme; a theme's own drawings would take GTK's lookup.
#[cfg(target_os = "linux")]
fn draw_icon(program: &Path) -> Option<Arc<Image>> {
    use gpui_kit::ImageFormat;
    use gtk::gio::prelude::*;
    use gtk::{gio, glib};
    const PLACES: [(&str, &str); 8] = [
        ("icons/hicolor/scalable/apps", "svg"),
        ("icons/hicolor/64x64/apps", "png"),
        ("icons/hicolor/48x48/apps", "png"),
        ("icons/hicolor/128x128/apps", "png"),
        ("icons/hicolor/256x256/apps", "png"),
        ("icons/hicolor/32x32/apps", "png"),
        ("pixmaps", "svg"),
        ("pixmaps", "png"),
    ];
    let icon = gio::DesktopAppInfo::from_filename(program)?.icon()?;
    let file = match icon.downcast_ref::<gio::FileIcon>() {
        Some(icon) => icon.file().path()?,
        None => {
            let names = icon.downcast_ref::<gio::ThemedIcon>()?.names();
            let folders: Vec<PathBuf> = std::iter::once(glib::user_data_dir()).chain(glib::system_data_dirs()).collect();
            let places = PLACES.iter().flat_map(|(place, extension)| folders.iter().map(move |folder| (folder.join(place), extension)));
            places.flat_map(|(place, extension)| names.iter().map(move |name| place.join(format!("{name}.{extension}"))).collect::<Vec<_>>()).find(|path| path.is_file())?
        }
    };
    let format = match file.extension()?.to_str()? {
        "svg" => ImageFormat::Svg,
        "png" => ImageFormat::Png,
        _ => return None,
    };
    Some(Arc::new(Image::from_bytes(format, std::fs::read(file).ok()?)))
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub fn program_icon(_: &Path) -> Option<Arc<Image>> {
    None
}

/// More programs than this make no menu.
#[cfg(any(target_os = "macos", target_os = "linux"))]
const MOST: usize = 12;

/// The programs that open files named like this one, the usual one first.
#[cfg(target_os = "macos")]
pub fn programs_for(name: &str) -> Vec<Program> {
    use objc2_app_kit::NSWorkspace;
    use objc2_foundation::NSString;
    use objc2_uniform_type_identifiers::UTType;
    let Some(extension) = Path::new(name).extension() else { return Vec::new() };
    let Some(kind) = UTType::typeWithFilenameExtension(&NSString::from_str(&extension.to_string_lossy())) else { return Vec::new() };
    let mut programs: Vec<Program> = Vec::new();
    for url in NSWorkspace::sharedWorkspace().URLsForApplicationsToOpenContentType(&kind) {
        let Some(path) = url.path() else { continue };
        let program = program(Path::new(&path.to_string()));
        // Copies of one program in several places are one choice.
        if programs.iter().all(|own| own.name != program.name) {
            programs.push(program);
        }
        if programs.len() == MOST {
            break;
        }
    }
    programs
}

#[cfg(target_os = "linux")]
pub fn programs_for(name: &str) -> Vec<Program> {
    use gtk::gio;
    let (kind, _) = gio::content_type_guess(Some(name), &[]);
    let mut programs: Vec<Program> = Vec::new();
    for program in gio::AppInfo::all_for_type(&kind).iter().filter_map(program) {
        if programs.iter().all(|own| own.name != program.name) {
            programs.push(program);
        }
        if programs.len() == MOST {
            break;
        }
    }
    programs
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub fn programs_for(_: &str) -> Vec<Program> {
    Vec::new()
}

/// Puts files on the clipboard, to be pasted in the Finder or in another message.
#[cfg(target_os = "macos")]
pub fn copy(paths: &[PathBuf], _: &mut App) {
    use objc2::runtime::ProtocolObject;
    use objc2_app_kit::{NSPasteboard, NSPasteboardWriting};
    use objc2_foundation::{NSArray, NSString, NSURL};
    let urls: Vec<_> = paths.iter().map(|path| ProtocolObject::<dyn NSPasteboardWriting>::from_retained(NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy())))).collect();
    let board = NSPasteboard::generalPasteboard();
    board.clearContents();
    board.writeObjects(&NSArray::from_retained_slice(&urls));
}

#[cfg(not(target_os = "macos"))]
pub fn copy(paths: &[PathBuf], cx: &mut App) {
    cx.write_to_clipboard(gpui_kit::ClipboardItem { entries: vec![gpui_kit::ClipboardEntry::ExternalPaths(gpui_kit::ExternalPaths(paths.iter().cloned().collect()))] });
}

#[cfg(test)]
mod tests {
    use super::{details, free_path, size_text};

    #[test]
    fn sizes_read_as_people_write_them() {
        let _turn = crate::tests::language("en");
        assert_eq!([0, 999, 1000, 12_345, 999_600, 3_440_000, 52_000_000].map(size_text), ["0 B", "999 B", "1 KB", "12 KB", "1.0 MB", "3.4 MB", "52 MB"]);
        assert_eq!(details("plan.final.pdf", 2_400_000), "PDF · 2.4 MB");
        assert_eq!(details("README", 10), "10 B");
        rust_i18n::set_locale("pl");
        assert_eq!(size_text(3_440_000), "3,4 MB");
    }

    #[test]
    fn a_name_in_use_gets_a_number() {
        let folder = std::env::temp_dir().join(format!("betterletter-files-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        assert_eq!(free_path(&folder, "a.txt"), folder.join("a.txt"));
        std::fs::write(folder.join("a.txt"), "1").unwrap();
        std::fs::write(folder.join("a 2.txt"), "1").unwrap();
        assert_eq!(free_path(&folder, "a.txt"), folder.join("a 3.txt"));
        std::fs::remove_dir_all(folder).unwrap();
    }
}
