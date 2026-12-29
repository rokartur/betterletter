//! What the system hands the app to open: `mailto:` links, messages and mailboxes kept in files, and any other file
//! dropped on its icon, which goes along with a new message.

use std::path::PathBuf;

use betterletter_core::{Error, Place, mbox};
use gpui_kit::*;
use url::Url;

use crate::post::Post;
use crate::windows;

/// More windows than this at once are a slip of the hand: so many messages become a mailbox.
const WINDOWS: usize = 12;

/// Whether a word of the command line is something to open.
pub fn is_given(word: &str) -> bool {
    is_link(word) || file(word).is_some()
}

fn is_link(word: &str) -> bool {
    word.get(..7).is_some_and(|scheme| scheme.eq_ignore_ascii_case("mailto:"))
}

/// The file or folder a `file:` address or a path names, if there is one.
fn file(word: &str) -> Option<PathBuf> {
    let path = match Url::parse(word) {
        Ok(url) if url.scheme() == "file" => url.to_file_path().ok()?,
        _ => PathBuf::from(word),
    };
    path.exists().then_some(path)
}

/// The same word for a process in another folder; nothing when it is nothing to open.
#[cfg(target_os = "linux")]
pub fn anywhere(word: &str) -> Option<String> {
    if is_link(word) {
        return Some(word.to_string());
    }
    std::path::absolute(file(word)?).ok()?.into_os_string().into_string().ok()
}

/// Opens what came together: the files of one drop on the icon are for one message. Nothing at all is someone who started
/// the app again to see it.
pub fn open(given: Vec<String>, cx: &mut App) {
    if given.is_empty() {
        return windows::with_main(cx, |_, _, _| {});
    }
    let (mut messages, mut mailboxes, mut others) = (Vec::new(), Vec::new(), Vec::new());
    for word in given {
        if is_link(&word) {
            windows::with_main(cx, move |betterletter, window, cx| betterletter.open_link(&word, window, cx));
        } else if let Some(path) = file(&word) {
            let kind = if mbox::is_message(&path) {
                &mut messages
            } else if mbox::is_mailbox(&path) {
                &mut mailboxes
            } else {
                &mut others
            };
            kind.push(path);
        }
    }
    if messages.len() > WINDOWS {
        mailboxes.append(&mut messages);
    }
    if !messages.is_empty() {
        read(messages, cx);
    }
    if !mailboxes.is_empty() {
        windows::with_main(cx, move |betterletter, window, cx| betterletter.import_from(mailboxes, window, cx));
    }
    if !others.is_empty() {
        windows::with_main(cx, move |betterletter, window, cx| betterletter.send_files(others, window, cx));
    }
}

/// Shows each of these messages in a window of its own.
fn read(paths: Vec<PathBuf>, cx: &mut App) {
    let engine = Post::of(cx).read(cx).engine.clone();
    let opened = cx.background_spawn(async move {
        let open = |path: &PathBuf| {
            let id = engine.open_file(path)?;
            Ok::<_, Error>(engine.store().message(id)?.map(|message| (message.folder, id)))
        };
        paths.iter().map(open).collect::<Vec<_>>()
    });
    cx.spawn(async move |cx| {
        let opened = opened.await;
        cx.update(|cx| {
            // The mailbox they are in may be new.
            Post::of(cx).update(cx, |post, cx| post.reload(cx));
            for message in opened {
                match message {
                    Ok(Some((folder, id))) => windows::open_main(Place::Folder(folder), Some(-id), false, cx),
                    Ok(None) => {}
                    Err(error) => windows::with_main(cx, move |betterletter, window, cx| betterletter.fail(&error, window, cx)),
                }
            }
        });
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::{file, is_given, is_link};

    #[test]
    fn links_and_files_are_told_from_options() {
        let place = std::env::temp_dir().join(format!("betterletter-given-{}", std::process::id()));
        std::fs::create_dir_all(&place).unwrap();
        let path = place.join("Zażółć gęślą.eml");
        std::fs::write(&path, "x").unwrap();
        let address = url::Url::from_file_path(&path).unwrap().to_string();
        assert!(address.contains("%20"), "{address}");
        assert_eq!(file(&address), Some(path.clone()));
        assert_eq!(file(path.to_str().unwrap()), Some(path.clone()));
        assert!(is_link("MailTo:anna@example.org") && is_given("mailto:anna@example.org?subject=x"));
        for word in ["-psn_0_12345", "--help", "file:///nowhere/a.eml", "https://example.org", ""] {
            assert!(!is_given(word), "{word}");
        }
        std::fs::remove_dir_all(place).unwrap();
    }
}
