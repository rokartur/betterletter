//! Updates: the newest GitHub release's `BetterLetter.zip`, put in place of the running app only when its signature is the
//! Developer ID of team N529W98U62 and its version is newer. The signature is the trust: a forged release can only point at
//! an app that `codesign` refuses.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use betterletter_core::http;
use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::text::TextView;
use gpui_kit::component::{ActiveTheme as _, WindowExt as _, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use jiff::Timestamp;
use rust_i18n::t;
use semver::Version;
use serde_json::Value;

use crate::errors::in_short;
use crate::post::Post;
use crate::settings::Settings;
use crate::{dates, files, tr, ui, windows};

const RELEASES: &str = "https://api.github.com/repos/rokartur/betterletter/releases?per_page=30";
const DOWNLOADS: &str = "https://github.com/rokartur/betterletter/releases/download/";
const PAGES: &str = "https://github.com/rokartur/betterletter/releases/tag/v";
/// A Developer ID Application certificate issued to team N529W98U62; an ad hoc or another team's signature fails it.
const REQUIREMENT: &str = "anchor apple generic and identifier \"com.rokartur.BetterLetter\" and certificate 1[field.1.2.840.113635.100.6.2.6] exists and certificate leaf[field.1.2.840.113635.100.6.1.13] exists and certificate leaf[subject.OU] = \"N529W98U62\"";
pub const CURRENT: &str = env!("CARGO_PKG_VERSION");
const ASSET: &str = "BetterLetter.zip";
const APP: &str = "BetterLetter.app";
/// Beside the app, so that the swap is a rename on one volume.
const STAGE: &str = ".BetterLetter-update";
const HOUR: Duration = Duration::from_secs(60 * 60);
const DAY: u64 = 24 * 60 * 60;

#[derive(Clone, Debug)]
pub struct Release {
    pub version: Version,
    pub zip: String,
    /// In Markdown.
    pub notes: String,
}

pub enum Stage {
    Nothing,
    Loading {
        version: Version,
        /// How much of it is here, up to 1.
        share: f32,
    },
    /// Downloaded and checked: a restart brings it, or the end of the app.
    Ready {
        release: Release,
        staged: PathBuf,
    },
    /// On its way to the place of this app, so nobody may touch the folder it waits in.
    Installing,
    /// This app cannot be replaced where it is, so the user has to download the release.
    ByHand(Release),
}

enum Trouble {
    /// May be gone in an hour: no network, no room on the disk.
    Passing(String),
    /// The release itself is no good for this app or this computer.
    Refused(String),
}

impl Trouble {
    fn said(self) -> String {
        match self {
            Trouble::Passing(said) | Trouble::Refused(said) => said,
        }
    }
}

pub struct Updates {
    pub stage: Stage,
    /// Looks for a release, or downloads one.
    pub busy: bool,
    /// The user asked for it from the menu, and waits to be told what comes of it.
    pub asked: bool,
    /// When it last got an answer, in seconds.
    checked: Option<i64>,
    trouble: Option<String>,
    _hourly: Task<()>,
}

struct Handle(Entity<Updates>);

impl Global for Handle {}

impl Updates {
    /// Looks for a release now and every day the app stays open, for as long as the user lets it.
    pub fn install(cx: &mut App) {
        let updates = cx.new(|cx| Updates {
            stage: Stage::Nothing,
            busy: false,
            asked: false,
            checked: None,
            trouble: None,
            _hourly: cx.spawn(async move |this: WeakEntity<Updates>, cx| {
                // A download the end of the app cut short.
                if let Some(app) = bundle() {
                    cx.background_spawn(async move { std::fs::remove_dir_all(app.with_file_name(STAGE)) }).await.ok();
                }
                // Not once a day: a timer stands still while the computer sleeps, and a day without network would be lost.
                while this.update(cx, |this, cx| this.look_if_due(cx)).is_ok() {
                    cx.background_executor().timer(HOUR).await;
                }
            }),
        });
        cx.set_global(Handle(updates));
    }

    pub fn of(cx: &App) -> Entity<Updates> {
        cx.global::<Handle>().0.clone()
    }

    fn look_if_due(&mut self, cx: &mut Context<Updates>) {
        let due = self.checked.is_none_or(|at| Timestamp::now().as_second().abs_diff(at) >= DAY);
        if due && cx.global::<Settings>().updates && !Post::of(cx).read(cx).is_offline() {
            self.look(false, cx);
        }
    }

    /// Looks for a release and downloads it. When the user `asked`, a toast or the dialog says what came of it.
    pub fn look(&mut self, asked: bool, cx: &mut Context<Updates>) {
        let Some(app) = bundle() else {
            if asked {
                say(Notification::info(tr!("update.not_here")), cx);
            }
            return;
        };
        if asked && self.release().is_some() {
            return show_in_main(cx);
        }
        self.asked |= asked;
        cx.notify();
        if self.busy {
            return;
        }
        self.busy = true;
        self.trouble = None;
        let betas = cx.global::<Settings>().betas;
        let than = self.release().map_or_else(current, |release| release.version.clone());
        cx.spawn(async move |this, cx| {
            let fetched = fetch(&this, app, betas, than, cx).await;
            let _ = this.update(cx, |this, cx| this.looked(fetched, cx));
        })
        .detach();
    }

    fn looked(&mut self, fetched: Result<(), Trouble>, cx: &mut Context<Updates>) {
        self.busy = false;
        if matches!(self.stage, Stage::Loading { .. }) {
            self.stage = Stage::Nothing;
        }
        if !matches!(fetched, Err(Trouble::Passing(_))) {
            self.checked = Some(Timestamp::now().as_second());
        }
        self.trouble = fetched.err().map(Trouble::said);
        if let Some(said) = &self.trouble {
            eprintln!("betterletter: update: {said}");
        }
        if std::mem::take(&mut self.asked) {
            match &self.trouble {
                Some(said) => say(Notification::error(tr!("update.failed", said = said)), cx),
                None if self.release().is_some() => show_in_main(cx),
                None => say(Notification::success(tr!("update.newest", version = CURRENT)), cx),
            }
        }
        cx.notify();
    }

    fn set_stage(&mut self, stage: Stage, cx: &mut Context<Updates>) {
        self.stage = stage;
        cx.notify();
    }

    /// The newer version there is, once something can be done about it.
    pub fn release(&self) -> Option<&Release> {
        match &self.stage {
            Stage::Ready { release, .. } | Stage::ByHand(release) => Some(release),
            Stage::Nothing | Stage::Loading { .. } | Stage::Installing => None,
        }
    }

    /// The first line of what there is to say about `release`.
    pub fn title(&self) -> Option<SharedString> {
        let version = &self.release()?.version;
        Some(if matches!(self.stage, Stage::ByHand(_)) { tr!("update.out", version = version) } else { tr!("update.title", version = version) })
    }

    /// How things stand, for the settings.
    pub fn status(&self) -> SharedString {
        if bundle().is_none() && self.release().is_none() {
            return if cfg!(target_os = "macos") { tr!("update.not_here") } else { tr!("update.elsewhere") };
        }
        if let Some(title) = self.title() {
            return title;
        }
        match (&self.stage, &self.trouble, self.checked) {
            (Stage::Loading { version, share }, ..) => tr!("update.loading_share", version = version, share = (share * 100.) as u32),
            _ if self.busy => tr!("update.looking"),
            (_, Some(said), _) => tr!("update.failed", said = said),
            (.., Some(at)) => tr!("update.checked", when = dates::long(at, &dates::now())),
            _ => tr!("update.not_checked"),
        }
    }

    /// Whether looking for a release makes sense now.
    pub fn can_look(&self) -> bool {
        !self.busy && bundle().is_some()
    }

    /// Puts the downloaded app in place of this one and starts it.
    fn restart(&mut self, cx: &mut Context<Updates>) {
        let Some(app) = bundle() else { return };
        let Stage::Ready { release, staged } = &self.stage else { return };
        let (release, staged) = (release.clone(), staged.clone());
        self.set_stage(Stage::Installing, cx);
        let install = cx.background_spawn(async move { install(&staged, &app, &current(), REQUIREMENT) });
        cx.spawn(async move |this, cx| {
            let Err(trouble) = install.await else { return cx.update(|cx| cx.restart()) };
            let _ = this.update(cx, |this, cx| {
                let refused = matches!(trouble, Trouble::Refused(_));
                this.set_stage(if refused { Stage::Nothing } else { Stage::ByHand(release) }, cx);
                say(Notification::error(tr!("update.failed", said = trouble.said())), cx);
            });
        })
        .detach();
    }
}

/// Finds a release newer than `than` and gets it ready beside `app`.
async fn fetch(this: &WeakEntity<Updates>, app: PathBuf, betas: bool, than: Version, cx: &mut AsyncApp) -> Result<(), Trouble> {
    let answer = cx.background_spawn(async { http::get(RELEASES) }).await.map_err(|error| Trouble::Passing(in_short(&error)))?;
    let releases: Value = serde_json::from_str(&answer).map_err(|error| Trouble::Passing(error.to_string()))?;
    let Some(release) = newest(&releases, betas, &than) else { return Ok(()) };
    let version = release.version.clone();
    let free = this.update(cx, |this, cx| {
        let free = !matches!(this.stage, Stage::Installing);
        if free {
            this.set_stage(Stage::Loading { version, share: 0. }, cx);
        }
        free
    });
    if !free.unwrap_or_default() {
        return Ok(());
    }
    let folder = app.with_file_name(STAGE);
    let _ = std::fs::remove_dir_all(&folder);
    // Fails on a disk image, where the system runs a download nobody moved from, and in a folder of somebody else.
    if std::fs::create_dir(&folder).is_err() {
        let _ = this.update(cx, |this, cx| this.set_stage(Stage::ByHand(release), cx));
        return Ok(());
    }
    let staged = load(this, &release, &folder, cx).await;
    if staged.is_err() {
        let _ = std::fs::remove_dir_all(&folder);
    }
    let staged = staged?;
    let _ = this.update(cx, |this, cx| this.set_stage(Stage::Ready { release, staged }, cx));
    Ok(())
}

async fn load(this: &WeakEntity<Updates>, release: &Release, folder: &Path, cx: &mut AsyncApp) -> Result<PathBuf, Trouble> {
    let zip = folder.join(ASSET);
    let (sender, shares) = async_channel::unbounded();
    let load = cx.background_spawn({
        let (from, zip) = (release.zip.clone(), zip.clone());
        async move {
            let mut last = 0;
            http::file(&from, &zip, |done, total| {
                let percent = done * 100 / total.max(1);
                if percent > last {
                    last = percent;
                    let _ = sender.try_send(percent as f32 / 100.);
                }
            })
        }
    });
    while let Ok(share) = shares.recv().await {
        let _ = this.update(cx, |this, cx| this.set_stage(Stage::Loading { version: release.version.clone(), share }, cx));
    }
    load.await.map_err(|error| Trouble::Passing(in_short(&error)))?;
    let folder = folder.to_path_buf();
    cx.background_spawn(async move {
        unpack(&zip, &folder)?;
        let staged = folder.join(APP);
        check(&staged, &current(), REQUIREMENT)?;
        Ok(staged)
    })
    .await
    .map_err(Trouble::Refused)
}

/// Puts what was downloaded in place as the app ends, for those who did not restart for it.
pub fn finish(staged: &Path) {
    let Some(app) = bundle() else { return };
    if let Err(trouble) = install(staged, &app, &current(), REQUIREMENT) {
        eprintln!("betterletter: update: {}", trouble.said());
    }
}

/// What the end of the app has to put in place.
pub fn waiting(cx: &App) -> Option<PathBuf> {
    match &Updates::of(cx).read(cx).stage {
        Stage::Ready { staged, .. } if cx.global::<Settings>().updates => Some(staged.clone()),
        _ => None,
    }
}

/// What is new, with the restart that brings it, or the page to download it from.
pub fn show(window: &mut Window, cx: &mut App) {
    let updates = Updates::of(cx).read(cx);
    let (Some(title), Some(release)) = (updates.title(), updates.release().cloned()) else { return };
    let by_hand = matches!(updates.stage, Stage::ByHand(_));
    let on_quit = !by_hand && cx.global::<Settings>().updates;
    let notes = if release.notes.is_empty() { tr!("update.no_notes") } else { release.notes.into() };
    let page: SharedString = format!("{PAGES}{}", release.version).into();
    window.open_alert_dialog(cx, move |alert, _, cx| {
        let color = cx.theme().secondary_foreground;
        let notes = div().id("release-notes").test_support().max_h(px(320.)).overflow_y_scroll().text_color(color).child(TextView::markdown("release-notes-text", notes.clone()).selectable(true));
        let text = v_flex().gap_3().when(by_hand, |this| this.child(div().id("by-hand").test_support().child(tr!("update.by_hand")))).child(notes);
        let page = page.clone();
        ui::alert(alert, &title, cx)
            .description(text)
            .confirm()
            .ok_text(if by_hand { tr!("update.download") } else { tr!("update.restart") })
            .cancel_text(if on_quit { tr!("update.on_quit") } else { tr!("update.later") })
            .on_ok(move |_, _, cx| {
                if by_hand {
                    files::browse(&page, cx);
                } else {
                    Updates::of(cx).update(cx, |updates, cx| updates.restart(cx));
                }
                true
            })
    });
}

pub fn show_in_main(cx: &mut App) {
    // The command may come from the window that shows it, which is in use until the command is done with.
    cx.defer(|cx| windows::with_main(cx, |_, window, cx| show(window, cx)));
}

fn say(note: Notification, cx: &mut App) {
    // As in `show_in_main`.
    cx.defer(move |cx| windows::with_main(cx, |_, window, cx| window.push_notification(note, cx)));
}

/// The `.app` the running program sits in. A build made for trying things has none that may be replaced.
fn bundle() -> Option<PathBuf> {
    if cfg!(any(test, feature = "driver", not(target_os = "macos"))) {
        return None;
    }
    let program = std::env::current_exe().ok()?;
    let app = program.parent()?.parent()?.parent()?;
    (app.extension()? == "app").then(|| app.to_path_buf())
}

fn current() -> Version {
    Version::parse(CURRENT).expect("Cargo takes no other version")
}

/// The highest release above `than` that has the app; one meant for trying counts only with `betas`.
fn newest(releases: &Value, betas: bool, than: &Version) -> Option<Release> {
    let releases = releases.as_array()?.iter().filter(|release| betas || release["prerelease"] == false).filter_map(read);
    releases.filter(|release| release.version > *than && (betas || release.version.pre.is_empty())).max_by(|one, other| one.version.cmp(&other.version))
}

fn read(release: &Value) -> Option<Release> {
    let version = Version::parse(release["tag_name"].as_str()?.strip_prefix('v')?).ok()?;
    let asset = release["assets"].as_array()?.iter().find(|asset| asset["name"] == ASSET)?;
    let zip = asset["browser_download_url"].as_str().filter(|url| url.starts_with(DOWNLOADS))?;
    let notes = release["body"].as_str().unwrap_or_default().trim();
    Some(Release { version, zip: zip.into(), notes: notes.into() })
}

/// `ditto` writes an entry named `../` outside the folder, and a file through a link, before any signature is checked; an
/// archive with either is refused unopened. BetterLetter.app holds no link.
fn unpack(zip: &Path, folder: &Path) -> Result<(), String> {
    let zip = zip.to_string_lossy();
    let names = run("/usr/bin/zipinfo", &["-1", &zip])?;
    let listing = run("/usr/bin/zipinfo", &[&zip])?;
    if names.lines().any(|name| name.starts_with('/') || name.split('/').any(|part| part == "..")) || listing.lines().any(|line| line.starts_with('l')) {
        return Err(t!("update.outside").into_owned());
    }
    run("/usr/bin/ditto", &["-x", "-k", &zip, &folder.to_string_lossy()]).map(drop)
}

/// Whether `staged` is a BetterLetter newer than `current` that runs on this system.
fn check(staged: &Path, current: &Version, requirement: &str) -> Result<(), String> {
    run("/usr/bin/codesign", &["--verify", "--deep", "--strict", &format!("-R={requirement}"), &staged.to_string_lossy()]).map_err(|_| t!("update.unsigned").into_owned())?;
    // The signature seals Info.plist, so what is read after the check is what was signed.
    let version = plist(staged, "CFBundleShortVersionString")?;
    if Version::parse(&version).ok().is_none_or(|version| version <= *current) {
        return Err(t!("update.older", version = version).into_owned());
    }
    let needs = plist(staged, "LSMinimumSystemVersion")?;
    let system = run("/usr/bin/sw_vers", &["-productVersion"])?;
    if numbers(&needs) > numbers(system.trim()) {
        return Err(t!("update.system", needs = needs).into_owned());
    }
    Ok(())
}

fn plist(app: &Path, key: &str) -> Result<String, String> {
    run("/usr/bin/plutil", &["-extract", key, "raw", "-o", "-", &app.join("Contents/Info.plist").to_string_lossy()]).map(|value| value.trim().into())
}

/// `12.0.1` as numbers; what is none counts as 0.
fn numbers(version: &str) -> Vec<u64> {
    version.split('.').map(|part| part.parse().unwrap_or_default()).collect()
}

/// Any trouble leaves `app` as it was.
fn install(staged: &Path, app: &Path, current: &Version, requirement: &str) -> Result<(), Trouble> {
    // Again: it may have waited here for days.
    check(staged, current, requirement).map_err(Trouble::Refused)?;
    swap(staged, app).map_err(|error| Trouble::Passing(format!("{}: {error}", app.display())))?;
    if let Some(stage) = staged.parent() {
        let _ = std::fs::remove_dir_all(stage);
    }
    Ok(())
}

/// Exchanges the two in one step: whatever happens meanwhile, a power cut too, there is an app where there was one.
#[cfg(target_os = "macos")]
fn swap(one: &Path, other: &Path) -> std::io::Result<()> {
    use std::os::unix::ffi::OsStrExt as _;
    let path = |path: &Path| std::ffi::CString::new(path.as_os_str().as_bytes());
    let (one, other) = (path(one)?, path(other)?);
    // SAFETY: both are strings that end with a zero and live until the call is over.
    if unsafe { libc::renamex_np(one.as_ptr(), other.as_ptr(), libc::RENAME_SWAP) } == 0 { Ok(()) } else { Err(std::io::Error::last_os_error()) }
}

#[cfg(not(target_os = "macos"))]
fn swap(_: &Path, _: &Path) -> std::io::Result<()> {
    Err(std::io::ErrorKind::Unsupported.into())
}

fn run(program: &str, arguments: &[&str]) -> Result<String, String> {
    let output = Command::new(program).args(arguments).output().map_err(|error| format!("{program}: {error}"))?;
    if !output.status.success() {
        return Err(format!("{program}: {}", String::from_utf8_lossy(&output.stderr).trim()));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use std::path::{Path, PathBuf};

    use semver::Version;
    use serde_json::json;

    use super::{APP, ASSET, DOWNLOADS, REQUIREMENT, Trouble, install, newest, plist, run, unpack};
    use crate::tests::language;

    /// An ad hoc signature carries the identifier, so this lets a build of a test through where `REQUIREMENT` does not.
    const ANY: &str = "identifier \"com.rokartur.BetterLetter\"";

    fn folder(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("betterletter-update-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        folder
    }

    fn v(version: &str) -> Version {
        Version::parse(version).unwrap()
    }

    fn signed(folder: &Path, version: &str) -> PathBuf {
        signed_for(folder, version, "12.0")
    }

    fn signed_for(folder: &Path, version: &str, system: &str) -> PathBuf {
        let app = folder.join(APP);
        std::fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
        std::fs::copy("/usr/bin/true", app.join("Contents/MacOS/BetterLetter")).unwrap();
        let plist = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?><plist version="1.0"><dict><key>CFBundleExecutable</key><string>BetterLetter</string><key>CFBundleIdentifier</key><string>com.rokartur.BetterLetter</string><key>CFBundleShortVersionString</key><string>{version}</string><key>LSMinimumSystemVersion</key><string>{system}</string></dict></plist>"#
        );
        std::fs::write(app.join("Contents/Info.plist"), plist).unwrap();
        run("/usr/bin/codesign", &["--force", "--sign", "-", &app.to_string_lossy()]).unwrap();
        app
    }

    fn version(app: &Path) -> String {
        plist(app, "CFBundleShortVersionString").unwrap()
    }

    fn refused(staged: &Path, app: &Path, current: &str, requirement: &str) -> String {
        match install(staged, app, &v(current), requirement) {
            Err(Trouble::Refused(said)) => said,
            Err(Trouble::Passing(said)) => panic!("passing: {said}"),
            Ok(()) => panic!("installed"),
        }
    }

    #[test]
    fn only_a_newer_app_with_the_right_signature_takes_the_place_of_this_one() {
        let _turn = language("en");
        let here = folder("here");
        let (stage, app) = (here.join("stage"), signed(&here, "1.0.0"));
        let staged = signed(&stage, "2.0.0-beta.2");
        assert!(refused(&staged, &app, "1.0.0", REQUIREMENT).contains("signature"));
        assert!(refused(&staged, &app, "2.0.0-beta.2", ANY).contains("2.0.0-beta.2"));
        assert!(refused(&staged, &app, "2.0.0", ANY).contains("not newer"));
        assert_eq!(version(&app), "1.0.0");

        assert!(install(&staged, &app, &v("2.0.0-beta.1"), ANY).is_ok());
        assert_eq!(version(&app), "2.0.0-beta.2");
        assert!(!stage.exists());

        let changed = signed(&stage, "3.0.0");
        std::fs::write(changed.join("Contents/MacOS/BetterLetter"), "#!/bin/sh\necho swapped\n").unwrap();
        assert!(refused(&changed, &app, "2.0.0", ANY).contains("signature"));
        assert!(refused(&signed_for(&stage, "3.0.0", "99.1"), &app, "2.0.0", ANY).contains("macOS 99.1"));
        assert_eq!(version(&app), "2.0.0-beta.2");
        std::fs::remove_dir_all(here).unwrap();
    }

    #[test]
    fn an_app_that_cannot_be_replaced_stays_and_so_does_the_new_one() {
        let _turn = language("en");
        let here = folder("gone");
        let staged = signed(&here.join("stage"), "2.0.0");
        assert!(matches!(install(&staged, &here.join("nowhere.app"), &v("1.0.0"), ANY), Err(Trouble::Passing(_))));
        assert_eq!(version(&staged), "2.0.0");
        std::fs::remove_dir_all(here).unwrap();
    }

    #[test]
    fn an_archive_that_reaches_out_of_its_folder_is_refused_unopened() {
        let _turn = language("en");
        let place = folder("zip");
        std::fs::create_dir_all(place.join("build/in")).unwrap();
        std::fs::write(place.join("build/escaped.txt"), "x").unwrap();
        std::os::unix::fs::symlink("/tmp", place.join("build/in/link")).unwrap();
        for (name, what) in [("dots.zip", "../escaped.txt"), ("link.zip", "link")] {
            let made = std::process::Command::new("/usr/bin/zip").args(["-q", "-y"]).arg(place.join(name)).arg(what).current_dir(place.join("build/in")).status().unwrap();
            assert!(made.success());
            let out = place.join("out");
            std::fs::create_dir_all(&out).unwrap();
            assert!(unpack(&place.join(name), &out).unwrap_err().contains("outside"));
            assert_eq!(std::fs::read_dir(&out).unwrap().count(), 0);
        }
        let app = signed(&place, "2.0.0");
        run("/usr/bin/ditto", &["-c", "-k", "--keepParent", &app.to_string_lossy(), &place.join(ASSET).to_string_lossy()]).unwrap();
        unpack(&place.join(ASSET), &place.join("out")).unwrap();
        assert_eq!(version(&place.join("out").join(APP)), "2.0.0");
        std::fs::remove_dir_all(place).unwrap();
    }

    #[test]
    fn the_highest_release_with_the_app_from_its_own_place_counts() {
        let release = |tag: &str, name: &str, from: &str| {
            let url = format!("{from}{tag}/{name}");
            json!({"tag_name": tag, "prerelease": tag.contains('-'), "body": "- faster\n", "assets": [{"name": name, "browser_download_url": url}]})
        };
        let own = |tag: &str| release(tag, ASSET, DOWNLOADS);
        let found = |releases: serde_json::Value, betas: bool, than: &str| newest(&releases, betas, &v(than)).map(|release| release.version.to_string());
        let all = json!([own("v0.1.9"), own("v0.3.0-beta.2"), own("v0.3.0-beta.10"), own("v0.2.0"), own("nightly")]);

        assert_eq!(found(all.clone(), false, "0.1.9").as_deref(), Some("0.2.0"));
        assert_eq!(found(all.clone(), true, "0.1.9").as_deref(), Some("0.3.0-beta.10"));
        assert_eq!(found(all.clone(), false, "0.2.0"), None);
        assert_eq!(found(all, true, "0.3.0-beta.10"), None);
        assert_eq!(found(json!([own("v0.3.0")]), true, "0.3.0-beta.10").as_deref(), Some("0.3.0"));
        assert_eq!(newest(&json!([own("v0.2.0")]), false, &v("0.1.9")).unwrap().notes, "- faster");

        let mut trial = own("v0.2.0");
        trial["prerelease"] = json!(true);
        assert_eq!(found(json!([trial]), false, "0.1.9"), None);
        assert_eq!(found(json!([release("v0.2.0", ASSET, "https://example.com/")]), true, "0.1.9"), None);
        assert_eq!(found(json!([release("v0.2.0", "Source.zip", DOWNLOADS)]), true, "0.1.9"), None);
        assert_eq!(found(json!([]), true, "0.1.9"), None);
        assert_eq!(found(json!({"message": "Not Found"}), true, "0.1.9"), None);
    }
}
