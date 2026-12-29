//! Updates: the newest GitHub release's `BetterLetter.zip`, put in place of the running app only when its signature is the
//! Developer ID of team N529W98U62 and its version is newer. The signature is the trust: a forged release can only point at
//! an app that `codesign` refuses.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use betterletter_core::{Error, Reason, Said, http};
use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{ActiveTheme as _, WindowExt as _};
use gpui_kit::*;
use rust_i18n::t;
use serde_json::Value;

use crate::errors::in_short;
use crate::post::Post;
use crate::settings::Settings;
use crate::{tr, ui, windows};

const LATEST: &str = "https://api.github.com/repos/rokartur/betterletter/releases/latest";
const DOWNLOADS: &str = "https://github.com/rokartur/betterletter/releases/download/";
/// A Developer ID Application certificate issued to team N529W98U62; an ad hoc or another team's signature fails it.
const REQUIREMENT: &str = "anchor apple generic and identifier \"com.rokartur.BetterLetter\" and certificate 1[field.1.2.840.113635.100.6.2.6] exists and certificate leaf[field.1.2.840.113635.100.6.1.13] exists and certificate leaf[subject.OU] = \"N529W98U62\"";
pub const CURRENT: &str = env!("CARGO_PKG_VERSION");
const ASSET: &str = "BetterLetter.zip";
const APP: &str = "BetterLetter.app";
/// Beside the app, so that the swap is a rename on one volume.
const STAGE: &str = ".BetterLetter-update";
const DAY: Duration = Duration::from_secs(24 * 60 * 60);

#[derive(Clone, Debug)]
struct Release {
    version: String,
    zip: String,
    notes: String,
}

/// A downloaded release that waits for a restart.
#[derive(Clone)]
pub struct Ready {
    pub version: SharedString,
    pub notes: SharedString,
    pub staged: PathBuf,
}

pub struct Updates {
    pub ready: Option<Ready>,
    busy: bool,
    _daily: Task<()>,
}

struct Handle(Entity<Updates>);

impl Global for Handle {}

impl Updates {
    /// Looks for a release now and every day the app stays open, for as long as the user lets it.
    pub fn install(cx: &mut App) {
        let updates = cx.new(|cx| Updates {
            ready: None,
            busy: false,
            _daily: cx.spawn(async move |this: WeakEntity<Updates>, cx| {
                loop {
                    let looked = this.update(cx, |this: &mut Updates, cx| {
                        if cx.global::<Settings>().updates && !Post::of(cx).read(cx).is_offline() {
                            this.look(false, cx);
                        }
                    });
                    if looked.is_err() {
                        return;
                    }
                    cx.background_executor().timer(DAY).await;
                }
            }),
        });
        cx.set_global(Handle(updates));
    }

    pub fn of(cx: &App) -> Entity<Updates> {
        cx.global::<Handle>().0.clone()
    }

    /// Looks for a release and downloads it. When the user `asked`, a toast says what came of it.
    pub fn look(&mut self, asked: bool, cx: &mut Context<Updates>) {
        let Some(app) = bundle() else {
            if asked {
                say(Notification::info(tr!("update.not_here")), cx);
            }
            return;
        };
        if self.busy || self.ready.is_some() {
            return;
        }
        self.busy = true;
        let fetch = cx.background_spawn(async move {
            let Some(release) = check()? else { return Ok(None) };
            download(&release, &app).map(|staged| Some(Ready { version: release.version.into(), notes: release.notes.into(), staged }))
        });
        cx.spawn(async move |this, cx| {
            let fetched: Result<_, String> = fetch.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match fetched {
                    Ok(Some(ready)) => this.ready = Some(ready),
                    Ok(None) if asked => say(Notification::success(tr!("update.newest", version = CURRENT)), cx),
                    Err(error) if asked => say(Notification::error(tr!("update.failed", said = error)), cx),
                    Err(error) => eprintln!("betterletter: update: {error}"),
                    Ok(None) => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Puts the downloaded app in place of this one and starts it.
    pub fn restart(&mut self, cx: &mut Context<Updates>) {
        let (Some(ready), Some(app)) = (self.ready.take(), bundle()) else { return };
        cx.notify();
        let install = cx.background_spawn(async move {
            let installed = install(&ready.staged, &app, CURRENT, REQUIREMENT);
            let _ = std::fs::remove_dir_all(app.with_file_name(STAGE));
            installed
        });
        cx.spawn(async move |_, cx| {
            let installed = install.await;
            cx.update(|cx| match installed {
                Ok(()) => cx.restart(),
                Err(error) => say(Notification::error(tr!("update.failed", said = error)), cx),
            });
        })
        .detach();
    }
}

/// What is new, with the restart that brings it.
pub fn show(window: &mut Window, cx: &mut App) {
    let Some(ready) = Updates::of(cx).read(cx).ready.clone() else { return };
    let notes = if ready.notes.is_empty() { tr!("update.no_notes") } else { ready.notes };
    window.open_alert_dialog(cx, move |alert, _, cx| {
        let notes = div().id("release-notes").test_support().max_h(px(320.)).overflow_y_scroll().text_color(cx.theme().secondary_foreground).child(notes.clone());
        ui::alert(alert, &tr!("update.title", version = ready.version), cx).description(notes).confirm().ok_text(tr!("update.restart")).cancel_text(tr!("update.later")).on_ok(|_, _, cx| {
            Updates::of(cx).update(cx, |updates, cx| updates.restart(cx));
            true
        })
    });
}

fn say(note: Notification, cx: &mut App) {
    // The menu command may come from the window that shows it, which is in use until the command is done with.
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

fn check() -> Result<Option<Release>, String> {
    let json = match http::get(LATEST) {
        // Nothing was released yet.
        Err(Error::Refused(Said::Own(Reason::Status(404)))) => return Ok(None),
        answer => answer.map_err(|error| in_short(&error))?,
    };
    let release: Value = serde_json::from_str(&json).map_err(|error| error.to_string())?;
    Ok(newer(&release, CURRENT))
}

fn newer(release: &Value, current: &str) -> Option<Release> {
    let version = release["tag_name"].as_str()?.strip_prefix('v')?;
    let asset = release["assets"].as_array()?.iter().find(|asset| asset["name"] == ASSET)?;
    let zip = asset["browser_download_url"].as_str().filter(|url| url.starts_with(DOWNLOADS))?;
    let notes = release["body"].as_str().unwrap_or_default().trim();
    is_newer(version, current).then(|| Release { version: version.into(), zip: zip.into(), notes: notes.into() })
}

/// `latest` above `current`, comparing numbers between dots; what is no such version is not newer.
fn is_newer(latest: &str, current: &str) -> bool {
    let parts = |version: &str| version.split('.').map(str::parse::<u64>).collect::<Result<Vec<_>, _>>();
    matches!((parts(latest), parts(current)), (Ok(latest), Ok(current)) if latest > current)
}

fn download(release: &Release, app: &Path) -> Result<PathBuf, String> {
    let folder = app.with_file_name(STAGE);
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).map_err(|error| format!("{}: {error}", folder.display()))?;
    let zip = folder.join(ASSET);
    http::file(&release.zip, &zip).map_err(|error| in_short(&error))?;
    unpack(&zip, &folder)?;
    Ok(folder.join(APP))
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

/// Any refusal leaves `app` as it was.
fn install(staged: &Path, app: &Path, current: &str, requirement: &str) -> Result<(), String> {
    run("/usr/bin/codesign", &["--verify", "--deep", "--strict", &format!("-R={requirement}"), &staged.to_string_lossy()]).map_err(|_| t!("update.unsigned").into_owned())?;
    // The signature seals Info.plist, so the version read after the check is the signed one.
    let version = run("/usr/bin/plutil", &["-extract", "CFBundleShortVersionString", "raw", "-o", "-", &staged.join("Contents/Info.plist").to_string_lossy()])?;
    if !is_newer(version.trim(), current) {
        return Err(t!("update.older", version = version.trim()).into_owned());
    }
    // In the stage, which goes as a whole when all is done.
    let old = staged.with_file_name("old.app");
    std::fs::rename(app, &old).map_err(|error| format!("{}: {error}", app.display()))?;
    std::fs::rename(staged, app).map_err(|error| {
        let _ = std::fs::rename(&old, app);
        format!("{}: {error}", app.display())
    })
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

    use serde_json::json;

    use super::{APP, ASSET, DOWNLOADS, REQUIREMENT, install, is_newer, newer, run, unpack};
    use crate::tests::language;

    /// An ad hoc signature carries the identifier, so this lets a build of a test through where `REQUIREMENT` does not.
    const ANY: &str = "identifier \"com.rokartur.BetterLetter\"";

    fn folder(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("betterletter-update-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        folder
    }

    fn signed(folder: &Path, version: &str) -> PathBuf {
        let app = folder.join(APP);
        std::fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
        std::fs::copy("/usr/bin/true", app.join("Contents/MacOS/BetterLetter")).unwrap();
        let plist = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?><plist version="1.0"><dict><key>CFBundleExecutable</key><string>BetterLetter</string><key>CFBundleIdentifier</key><string>com.rokartur.BetterLetter</string><key>CFBundleShortVersionString</key><string>{version}</string></dict></plist>"#
        );
        std::fs::write(app.join("Contents/Info.plist"), plist).unwrap();
        run("/usr/bin/codesign", &["--force", "--sign", "-", &app.to_string_lossy()]).unwrap();
        app
    }

    fn version(app: &Path) -> String {
        let plist = app.join("Contents/Info.plist");
        run("/usr/bin/plutil", &["-extract", "CFBundleShortVersionString", "raw", "-o", "-", &plist.to_string_lossy()]).unwrap().trim().into()
    }

    #[test]
    fn only_a_newer_app_with_the_right_signature_takes_the_place_of_this_one() {
        let _turn = language("en");
        let (here, stage) = (folder("here"), folder("stage"));
        let (app, staged) = (signed(&here, "1.0.0"), signed(&stage, "2.0.0"));
        assert!(install(&staged, &app, "1.0.0", REQUIREMENT).unwrap_err().contains("signature"));
        assert!(install(&staged, &app, "2.0.0", ANY).unwrap_err().contains("2.0.0"));
        assert_eq!(version(&app), "1.0.0");

        install(&staged, &app, "1.0.0", ANY).unwrap();
        assert_eq!(version(&app), "2.0.0");

        let changed = signed(&stage, "3.0.0");
        std::fs::write(changed.join("Contents/MacOS/BetterLetter"), "#!/bin/sh\necho swapped\n").unwrap();
        assert!(install(&changed, &app, "2.0.0", ANY).unwrap_err().contains("signature"));
        assert_eq!(version(&app), "2.0.0");
        [here, stage].iter().for_each(|folder| std::fs::remove_dir_all(folder).unwrap());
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
    fn only_a_higher_release_with_the_app_from_its_own_place_counts() {
        let release = |tag: &str, name: &str, from: &str| json!({"tag_name": tag, "body": "- faster\n", "assets": [{"name": name, "browser_download_url": format!("{from}{tag}/{name}")}]});
        let found = newer(&release("v0.2.0", ASSET, DOWNLOADS), "0.1.9").unwrap();
        assert_eq!((found.version.as_str(), found.notes.as_str()), ("0.2.0", "- faster"));
        assert!(newer(&release("v0.2.0", ASSET, "https://example.com/"), "0.1.9").is_none());
        assert!(newer(&release("v0.2.0", "Source.zip", DOWNLOADS), "0.1.9").is_none());
        assert!(newer(&release("v0.1.9", ASSET, DOWNLOADS), "0.1.9").is_none());
        assert!(is_newer("0.1.10", "0.1.9") && !is_newer("0.1.9", "0.1.10") && !is_newer("garbage", "0.1.0"));
    }
}
