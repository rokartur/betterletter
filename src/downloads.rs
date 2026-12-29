//! The files the user saved to the downloads folder without choosing a place. The settings may take those away again
//! that nobody changed: with their message, or when the app quits.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use betterletter_core::MessageId;
use gpui_kit::App;
use serde::{Deserialize, Serialize};

use crate::post::Post;
use crate::settings::{self, Settings, Tidy};

const FILE: &str = "downloads.json";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Download {
    path: PathBuf,
    message: MessageId,
    size: u64,
    /// When it was written; a later time means that someone changed it.
    changed: u64,
}

fn state(path: &Path) -> Option<(u64, u64)> {
    let details = std::fs::metadata(path).ok()?;
    let changed = details.modified().unwrap_or(SystemTime::now()).duration_since(UNIX_EPOCH).map_or(0, |since| since.as_millis() as u64);
    Some((details.len(), changed))
}

fn read(home: &Path) -> Vec<Download> {
    settings::read_json(&home.join(FILE))
        .unwrap_or_else(|error| {
            eprintln!("betterletter: {error}");
            None
        })
        .unwrap_or_default()
}

fn write(home: &Path, downloads: &[Download]) {
    if let Err(error) = settings::write_json(&home.join(FILE), &downloads) {
        eprintln!("betterletter: {error}");
    }
}

/// Notes a file that was just saved.
pub fn add(path: &Path, message: MessageId, cx: &App) {
    let home = Post::of(cx).read(cx).home.clone();
    let Some((size, changed)) = state(path) else { return };
    let mut downloads = read(&home);
    downloads.retain(|download| download.path != path);
    downloads.push(Download { path: path.to_path_buf(), message, size, changed });
    write(&home, &downloads);
}

/// Removes what nobody changed, of these messages or with None of all, and forgets what the user moved or changed.
fn tidy(home: &Path, of: Option<&[MessageId]>) {
    let downloads = read(home);
    if downloads.is_empty() {
        return;
    }
    let kept: Vec<Download> = downloads
        .into_iter()
        .filter(|download| match state(&download.path) {
            None => false,
            Some(now) if now != (download.size, download.changed) => false,
            Some(_) if of.is_none_or(|of| of.contains(&download.message)) => std::fs::remove_file(&download.path).is_err(),
            Some(_) => true,
        })
        .collect();
    write(home, &kept);
}

/// These messages were deleted.
pub fn deleted(messages: &[MessageId], cx: &App) {
    if cx.global::<Settings>().tidy == Tidy::WithMessage {
        tidy(&Post::of(cx).read(cx).home, Some(messages));
    }
}

pub fn quit(cx: &App) {
    if cx.global::<Settings>().tidy == Tidy::OnQuit {
        tidy(&Post::of(cx).read(cx).home, None);
    }
}

#[cfg(test)]
mod tests {
    use super::{Download, read, state, tidy, write};

    #[test]
    fn only_files_nobody_changed_go() {
        let home = std::env::temp_dir().join(format!("betterletter-downloads-{}", std::process::id()));
        std::fs::create_dir_all(&home).unwrap();
        let made = |name: &str, message| {
            let path = home.join(name);
            std::fs::write(&path, "x").unwrap();
            let (size, changed) = state(&path).unwrap();
            Download { path, message, size, changed }
        };
        let (one, two, three) = (made("one", 1), made("two", 2), made("three", 1));
        write(&home, &[one.clone(), two.clone(), three.clone()]);
        std::fs::write(&three.path, "longer").unwrap();
        tidy(&home, Some(&[1]));
        assert_eq!((one.path.exists(), two.path.exists(), three.path.exists()), (false, true, true));
        // The changed one is the user's own now.
        assert_eq!(read(&home), std::slice::from_ref(&two));
        tidy(&home, None);
        assert_eq!((two.path.exists(), three.path.exists(), read(&home).len()), (false, true, 0));
        std::fs::remove_dir_all(home).unwrap();
    }
}
