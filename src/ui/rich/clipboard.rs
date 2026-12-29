//! Copying words with their looks and pasting them again, also from and to other programs.

use betterletter_core::marks;
use gpui_kit::*;
use serde::{Deserialize, Serialize};

use super::Rich;

/// What a copied text carries along for the next letter it is put into.
#[derive(Serialize, Deserialize)]
struct Letter {
    marks: String,
}

impl Rich {
    /// False when nothing is chosen: the field then lets the window copy what is chosen elsewhere.
    pub(super) fn copy(&mut self, cx: &mut Context<Rich>) -> bool {
        let range = self.selected(cx);
        if range.is_empty() {
            return false;
        }
        if self.is_plain() {
            cx.write_to_clipboard(ClipboardItem::new_string(self.raw()[range].to_string()));
            return true;
        }
        let piece = {
            let read = &self.sheet.borrow().read;
            let (from, to) = read.span(&range);
            read.piece(from, to).write()
        };
        cx.write_to_clipboard(ClipboardItem::new_string_with_json_metadata(marks::copied(&piece), Letter { marks: piece.clone() }));
        #[cfg(all(target_os = "macos", not(feature = "driver"), not(test)))]
        system::add_html(&marks::rich(&piece));
        true
    }

    pub(super) fn cut(&mut self, window: &mut Window, cx: &mut Context<Rich>) -> bool {
        let copied = self.copy(cx);
        if copied {
            self.insert("", window, cx);
        }
        copied
    }

    pub(super) fn paste(&mut self, window: &mut Window, cx: &mut Context<Rich>) -> bool {
        if let Some(piece) = self.copied(cx) {
            self.insert(&piece, window, cx);
        }
        true
    }

    /// Pastes the words alone, which then look like those around them.
    pub(super) fn paste_bare(&mut self, window: &mut Window, cx: &mut Context<Rich>) {
        if let Some(words) = words(cx) {
            self.insert(&words, window, cx);
        }
    }

    /// Pastes as a quotation, on lines of its own.
    pub fn paste_quoted(&mut self, window: &mut Window, cx: &mut Context<Rich>) {
        let Some(piece) = self.copied(cx).filter(|piece| !marks::strip(piece).trim().is_empty()) else { return };
        let begun = self.sheet.borrow().read.place(self.selected(cx).start).word > 0;
        let quoted = if self.is_plain() {
            piece.trim_end().lines().map(|line| if line.starts_with('>') { format!(">{line}") } else { format!("> {line}").trim_end().to_string() }).collect::<Vec<_>>().join("\n")
        } else {
            marks::quoted(piece.trim_end_matches('\n'))
        };
        self.insert(&format!("{}{quoted}\n", if begun { "\n" } else { "" }), window, cx);
        self.focus(window, cx);
    }

    /// What the clipboard has for this text, with looks when both know any.
    fn copied(&self, cx: &App) -> Option<String> {
        if self.is_plain() {
            return words(cx);
        }
        let item = cx.read_from_clipboard()?;
        let own = item.metadata().and_then(|said| serde_json::from_str::<Letter>(said).ok()).map(|letter| letter.marks);
        #[cfg(all(target_os = "macos", not(feature = "driver"), not(test)))]
        let own = own.or_else(|| system::html().map(|html| marks::from_html(&html)));
        let Some(piece) = own.filter(|piece| !piece.is_empty()) else { return words(cx) };
        // A picture of another draft is not among the files of this one.
        let strange: Vec<_> = {
            let sheet = self.sheet.borrow();
            marks::pictures(&piece).into_iter().filter(|(_, picture)| !sheet.pictures.contains_key(&picture.cid)).map(|(place, _)| (place, String::new())).collect()
        };
        Some(if strange.is_empty() { piece } else { marks::replace(&piece, strange) })
    }
}

fn words(cx: &App) -> Option<String> {
    let text = cx.read_from_clipboard()?.text()?;
    Some(marks::strip(&text).replace("\r\n", "\n").replace('\r', "\n").replace(marks::OBJECT, ""))
}

#[cfg(all(target_os = "macos", not(feature = "driver"), not(test)))]
mod system {
    use std::io::Write as _;
    use std::process::{Command, Stdio};

    use objc2_app_kit::{NSPasteboard, NSPasteboardTypeHTML, NSPasteboardTypeRTF};
    use objc2_foundation::NSString;

    /// Longer than this, a text from another program is pasted without its looks: reading them would hold up the keys.
    const MOST: usize = 2_000_000;

    /// Adds the looks to what was just copied, for programs that read them as HTML.
    pub fn add_html(html: &str) {
        // SAFETY: a name the framework has for as long as the app runs.
        NSPasteboard::generalPasteboard().setString_forType(&NSString::from_str(html), unsafe { NSPasteboardTypeHTML });
    }

    /// What another program copied, with its looks. Some only know RTF, which the system's own converter reads.
    pub fn html() -> Option<String> {
        let board = NSPasteboard::generalPasteboard();
        // SAFETY: as above.
        let (html, rtf) = unsafe { (NSPasteboardTypeHTML, NSPasteboardTypeRTF) };
        if let Some(html) = board.stringForType(html) {
            return Some(html.to_string()).filter(|html| html.len() <= MOST);
        }
        let rtf = board.dataForType(rtf)?.to_vec();
        if rtf.len() > MOST {
            return None;
        }
        let mut converter =
            Command::new("/usr/bin/textutil").args(["-stdin", "-format", "rtf", "-convert", "html", "-stdout"]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
        let mut input = converter.stdin.take()?;
        // It may answer before it has read all, and would wait for that to be taken.
        let writes = std::thread::spawn(move || drop(input.write_all(&rtf)));
        let made = converter.wait_with_output().ok()?;
        let _ = writes.join();
        made.status.success().then(|| String::from_utf8_lossy(&made.stdout).into_owned())
    }
}
