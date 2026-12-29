//! Pictures and PDFs marked up in Preview: the draft's copy opens there, and what the user keeps there comes back into
//! the draft.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use betterletter_core::Attached;
use gpui_kit::{AppContext as _, Context};

use super::{Coming, Composer, ComposerEvent};
use crate::files;

/// How often the files open in Preview are looked at.
const LOOK: Duration = Duration::from_secs(1);
const PREVIEW: &str = "/System/Applications/Preview.app";

/// When a file changed last, and its size.
type Stamp = (SystemTime, u64);

/// A file of the draft that is open in Preview.
#[derive(Clone, Debug, PartialEq)]
pub struct Marked {
    /// The copy Preview has.
    open: PathBuf,
    /// The one in the draft: another one after each change, for what is drawn of a file is kept by its path.
    own: PathBuf,
    seen: Option<Stamp>,
}

/// Whether Preview can draw and write on files of this kind, and keep them as they are otherwise.
pub fn can(mime: &str) -> bool {
    Path::new(PREVIEW).exists() && matches!(mime, "application/pdf" | "image/jpeg" | "image/png" | "image/heic" | "image/tiff")
}

fn stamp(path: &Path) -> Option<Stamp> {
    let about = std::fs::metadata(path).ok().filter(|about| about.len() > 0)?;
    Some((about.modified().ok()?, about.len()))
}

/// Those of `marked` that Preview wrote since they were looked at last, with when that was.
fn written(marked: Vec<Marked>) -> Vec<(PathBuf, Stamp)> {
    let new = |marked: Marked| {
        let now = stamp(&marked.open).filter(|now| Some(*now) != marked.seen)?;
        Some((marked.open, now))
    };
    marked.into_iter().filter_map(new).collect()
}

impl Composer {
    /// Puts a file into the draft and opens it in Preview.
    pub fn attach_marked(&mut self, path: &Path, cx: &mut Context<Composer>) {
        match self.post.read(cx).engine.attach(path) {
            Ok(file) => {
                self.draft.files.push(file);
                self.touch(cx);
                self.mark_up(self.draft.files.len() - 1, cx);
            }
            Err(error) => cx.emit(ComposerEvent::Failed(error)),
        }
    }

    pub(super) fn mark_up(&mut self, at: usize, cx: &mut Context<Composer>) {
        let Some(own) = self.draft.files.get(at).map(|file| file.path.clone()) else { return };
        let known = self.marked.iter().find(|marked| marked.own == own).map(|marked| marked.open.clone());
        let open = known.clone().unwrap_or_else(|| own.clone());
        if known.is_none() {
            self.watch(Marked { seen: stamp(&own), open: own.clone(), own }, cx);
        }
        if let Err(error) = files::open_with(&open, Path::new(PREVIEW)) {
            cx.emit(ComposerEvent::Failed(error));
        }
    }

    /// Goes on looking at a file that is open in Preview.
    pub(super) fn watch(&mut self, marked: Marked, cx: &mut Context<Composer>) {
        self.marked.push(marked);
        self.watching = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(LOOK).await;
                let Ok(marked) = this.update(cx, |this, _| {
                    // What was taken out of the draft is of no interest any more.
                    this.marked.retain(|marked| this.draft.files.iter().any(|file| file.path == marked.own));
                    this.marked.clone()
                }) else {
                    return;
                };
                if marked.is_empty() {
                    return;
                }
                let written = cx.background_spawn(async move { written(marked) }).await;
                if this.update(cx, |this, cx| written.into_iter().for_each(|(open, now)| this.take_marked(&open, now, cx))).is_err() {
                    return;
                }
            }
        });
    }

    fn take_marked(&mut self, open: &Path, now: Stamp, cx: &mut Context<Composer>) {
        let Some(marked) = self.marked.iter_mut().find(|marked| marked.open == open) else { return };
        marked.seen = Some(now);
        let Some(file) = self.draft.files.iter_mut().find(|file| file.path == marked.own) else { return };
        match self.post.read(cx).engine.attach(open) {
            Ok(new) => {
                marked.own = new.path.clone();
                *file = Attached { name: file.name.clone(), mime: file.mime.clone(), cid: file.cid.clone(), ..new };
                self.touch(cx);
            }
            Err(error) => cx.emit(ComposerEvent::Failed(error)),
        }
    }

    /// What another composer of the same draft has to know: what is still on its way into it, from a server or Preview.
    pub(super) fn hand_over(&mut self) -> Vec<Coming> {
        std::mem::take(&mut self.coming).into_iter().chain(std::mem::take(&mut self.marked).into_iter().map(Coming::Marked)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::{Marked, stamp, written};

    #[test]
    fn a_file_comes_back_once_for_each_time_it_was_written() {
        let path = std::env::temp_dir().join(format!("betterletter-markup-{}.png", std::process::id()));
        std::fs::write(&path, b"one").unwrap();
        let mut marked = Marked { open: path.clone(), own: path.clone(), seen: stamp(&path) };
        assert_eq!(written(vec![marked.clone()]), []);
        std::fs::write(&path, b"three").unwrap();
        let news = written(vec![marked.clone()]);
        assert_eq!(news.len(), 1);
        marked.seen = Some(news[0].1);
        assert_eq!(written(vec![marked.clone()]), []);
        // While it is being written there may be nothing in it, or no file at all.
        std::fs::write(&path, b"").unwrap();
        assert_eq!(written(vec![marked.clone()]), []);
        std::fs::remove_file(&path).unwrap();
        assert_eq!(written(vec![marked]), []);
    }
}
