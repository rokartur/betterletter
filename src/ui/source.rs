//! A message as it came, in a window of its own.

use std::path::{Path, PathBuf};

use gpui_kit::component::input::EditorState;
use gpui_kit::component::{ActiveTheme as _, IconName, StyledExt as _, TitleBar, h_flex, v_flex};
use gpui_kit::*;

use crate::errors::explain;
use crate::ui::icons::AppIcon;
use crate::ui::{self, BAR, TEXT, Variant};
use crate::{files, keys, tr, windows};

/// Files inside a message make its source long, and nobody reads that part of it.
const SHOWN: usize = 400_000;

struct Source {
    text: Entity<EditorState>,
    path: PathBuf,
    title: SharedString,
    /// Only the start is shown.
    cut: bool,
    failure: Option<SharedString>,
}

pub fn open(path: &Path, subject: String, cx: &mut App) {
    let path = path.to_path_buf();
    let read = std::fs::read(&path);
    let title: SharedString = if subject.is_empty() { tr!("list.no_subject") } else { subject.into() };
    windows::open(title.clone(), size(px(820.), px(680.)), cx, move |window, cx| {
        let (text, failure) = match read {
            Ok(bytes) => (String::from_utf8_lossy(&bytes[..bytes.len().min(SHOWN)]).into_owned(), None),
            Err(error) => (String::new(), Some(format!("{}: {error}", path.display()).into())),
        };
        let cut = std::fs::metadata(&path).is_ok_and(|file| file.len() as usize > SHOWN);
        let text = cx.new(|cx| EditorState::new(window, cx).line_number(false).folding(false).soft_wrap(true).default_value(text));
        text.update(cx, |text, cx| text.focus(window, cx));
        cx.new(|_| Source { text, path, title, cut, failure })
    });
}

impl Source {
    fn save(&mut self, window: &mut Window, cx: &mut Context<Source>) {
        let picked = files::pick_new(&format!("{}.eml", ui::reader::file_name(&self.title)), cx);
        cx.spawn_in(window, async move |this, cx| {
            let Some(to) = picked.await else { return };
            let _ = this.update(cx, |this, cx| {
                this.failure = files::save(&this.path, &to).err().map(|error| explain(&error).into());
                cx.notify();
            });
        })
        .detach();
    }

    fn copy(&self, cx: &mut Context<Source>) {
        if let Ok(bytes) = std::fs::read(&self.path) {
            cx.write_to_clipboard(ClipboardItem::new_string(String::from_utf8_lossy(&bytes).into_owned()));
        }
    }
}

impl Render for Source {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Source>) -> impl IntoElement {
        let copy = ui::icon_button("copy-source", Variant::Ghost, IconName::Copy, tr!("source.copy")).on_click(cx.listener(|this, _, _, cx| this.copy(cx)));
        let save = ui::icon_button("save-source", Variant::Ghost, IconName::Plus, tr!("file.save_as")).icon(AppIcon::Download).on_click(cx.listener(|this, _, window, cx| this.save(window, cx)));
        let theme = cx.theme();
        let note = self.failure.clone().or_else(|| self.cut.then(|| tr!("source.cut")));
        v_flex()
            .size_full()
            .bg(theme.background)
            .on_action(|_: &keys::CloseWindow, window, _| window.remove_window())
            .child(
                TitleBar::new()
                    .h(BAR)
                    .pr(ui::bar_end(cx))
                    .border_0()
                    .bg(theme.background)
                    .child(h_flex().flex_1().min_w_0().gap_0p5().child(div().flex_1().min_w_0().truncate().text_size(TEXT).font_semibold().child(self.title.clone())).child(copy).child(save)),
            )
            .children(note.map(|note| div().px_4().pb_2().text_xs().text_color(theme.muted_foreground).child(note)))
            .child(div().flex_1().min_h_0().px_2().child(ui::editor(&self.text).look(|text| text.readonly(true).aria_label(tr!("command.source"))).h_full().text_size(px(12.))))
    }
}
