//! The files of a message: shown in place or as cards, opened, looked at, saved, copied, dragged out.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use betterletter_core::{AttachmentId, Error, File, MessageId};
use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::attachment::{Attachment, AttachmentActions, AttachmentContent, AttachmentDescription, AttachmentMedia, AttachmentStatus, AttachmentTitle};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::answers::Answer;
use super::{Entry, Reader, ReaderEvent};
use crate::ui::composer::can_mark_up;
use crate::ui::icons::AppIcon;
use crate::ui::picture::Picture;
use crate::ui::{self, Ghost, Submenu as _, Variant};
use crate::{downloads, files, share, tr};

/// Files up to this size are sent for when the pointer rests on them: a drag out of the window needs them here.
const READY: u64 = 25_000_000;

/// What a picture in a message may take of it.
const PICTURE: Size<Pixels> = size(px(420.), px(260.));

/// What to do with a file once it is on this computer.
#[derive(Clone)]
pub(super) enum Want {
    Open,
    OpenWith(PathBuf),
    Save(PathBuf),
    /// Into the downloads, from where it may be tidied away again.
    Download(PathBuf),
    Look,
    Copy,
    /// In the system's menu, which opens at this place.
    Share(Point<Pixels>),
    /// In an answer, and open in Preview to be drawn on.
    MarkUp,
}

/// A file dragged from its message to the composer, or out of the window.
pub struct DraggedFile {
    pub file: File,
}

impl Reader {
    pub(super) fn want(&mut self, file: &File, want: Want, window: &mut Window, cx: &mut Context<Reader>) {
        if let Some(path) = file.path.clone().filter(|path| path.exists()) {
            return self.do_wanted(&want, &path, file.message, window, cx);
        }
        self.wants.push((file.id, want));
        if let Err(error) = self.post.read(cx).engine.fetch_file(file.id) {
            self.wants.retain(|(id, _)| *id != file.id);
            cx.emit(ReaderEvent::Failed(error));
        }
        cx.notify();
    }

    fn do_wanted(&mut self, want: &Want, path: &Path, of: MessageId, window: &mut Window, cx: &mut Context<Reader>) {
        match want {
            Want::Open => files::open(path, cx),
            Want::OpenWith(app) => {
                if let Err(error) = files::open_with(path, app) {
                    cx.emit(ReaderEvent::Failed(error));
                }
            }
            Want::Look => files::look(path, window, cx),
            Want::Copy => files::copy(&[path.to_path_buf()], cx),
            Want::Share(at) => share::offer(path, *at, window),
            Want::MarkUp => self.mark_up(of, path, window, cx),
            Want::Save(to) | Want::Download(to) => match files::save(path, to) {
                Ok(()) => {
                    if matches!(want, Want::Download(_)) {
                        downloads::add(to, of, cx);
                    }
                    cx.emit(ReaderEvent::Saved(to.clone()));
                }
                Err(error) => cx.emit(ReaderEvent::Failed(error)),
            },
        }
    }

    pub(super) fn file_came(&mut self, id: AttachmentId, came: &Result<PathBuf, Error>, window: &mut Window, cx: &mut Context<Reader>) {
        let wants: Vec<Want> = self.wants.extract_if(.., |(file, _)| *file == id).map(|(_, want)| want).collect();
        let Some(file) = self.entries.iter_mut().flat_map(|entry| &mut entry.files).find(|file| file.id == id) else { return };
        match came {
            Ok(path) => {
                file.path = Some(path.clone());
                let (of, calendar) = (file.message, file.is_calendar());
                if calendar {
                    self.read(of, cx);
                }
                for want in wants {
                    self.do_wanted(&want, path, of, window, cx);
                }
            }
            Err(error) if !wants.is_empty() => cx.emit(ReaderEvent::Failed(error.clone())),
            Err(_) => {}
        }
        cx.notify();
    }

    /// Answers a message with one of its files in it, to be marked up. An answer that is open already gets the file.
    fn mark_up(&mut self, of: MessageId, path: &Path, window: &mut Window, cx: &mut Context<Reader>) {
        match self.composer() {
            Some(composer) => composer.update(cx, |composer, cx| composer.attach_marked(path, cx)),
            None => {
                self.to_mark = Some(path.to_path_buf());
                self.answer_to(of, Answer::Reply, window, cx);
            }
        }
    }

    pub(super) fn save_as(&mut self, file: File, window: &mut Window, cx: &mut Context<Reader>) {
        let picked = files::pick_new(&file.name, cx);
        cx.spawn_in(window, async move |this, cx| {
            if let Some(path) = picked.await {
                let _ = this.update_in(cx, |this, window, cx| this.want(&file, Want::Save(path), window, cx));
            }
        })
        .detach();
    }

    /// Into the downloads, without a question.
    fn download(&mut self, file: &File, window: &mut Window, cx: &mut Context<Reader>) {
        let path = files::free_path(&files::downloads(cx), &file.name);
        self.want(file, Want::Download(path), window, cx);
    }

    fn listed(&self, of: MessageId) -> Vec<File> {
        self.entries.iter().find(|entry| entry.message.id == of).map(|entry| entry.files.iter().filter(|file| !file.inline).cloned().collect()).unwrap_or_default()
    }

    /// Saves the files of the message at hand.
    pub fn save_files(&mut self, window: &mut Window, cx: &mut Context<Reader>) {
        if let Some(id) = self.aim().map(|entry| entry.message.id) {
            self.save_all(id, window, cx);
        }
    }

    pub(super) fn save_all(&mut self, of: MessageId, window: &mut Window, cx: &mut Context<Reader>) {
        let listed = self.listed(of);
        match listed.as_slice() {
            [] => return,
            [one] => return self.save_as(one.clone(), window, cx),
            _ => {}
        }
        let picked = files::pick(files::Wanted::Folder, tr!("reader.save_here"), cx);
        cx.spawn_in(window, async move |this, cx| {
            let Some(folder) = picked.await.into_iter().next() else { return };
            let _ = this.update_in(cx, |this, window, cx| {
                let mut taken = HashSet::new();
                for file in listed {
                    // Two files of one name in a message must not end as one.
                    let mut path = files::free_path(&folder, &file.name);
                    while !taken.insert(path.clone()) {
                        path = path.with_file_name(format!("{}-{}", file.id, file.name));
                    }
                    this.want(&file, Want::Save(path), window, cx);
                }
            });
        })
        .detach();
    }

    /// Shows the first file of the message at hand without opening it.
    pub fn quick_look(&mut self, window: &mut Window, cx: &mut Context<Reader>) {
        let Some(file) = self.aim().and_then(|entry| self.listed(entry.message.id).into_iter().next()) else { return };
        self.want(&file, Want::Look, window, cx);
    }

    pub(super) fn toggle_icons(&mut self, of: MessageId, cx: &mut Context<Reader>) {
        if let Some(entry) = self.entry(of) {
            entry.icons = !entry.icons;
        }
        cx.notify();
    }

    /// Takes the files off the message at hand.
    pub fn remove_files(&mut self, window: &mut Window, cx: &mut Context<Reader>) {
        if let Some(id) = self.aim().filter(|entry| entry.files.iter().any(|file| !file.inline)).map(|entry| entry.message.id) {
            self.remove_files_of(id, window, cx);
        }
    }

    pub(super) fn remove_files_of(&mut self, id: MessageId, window: &mut Window, cx: &mut Context<Reader>) {
        let reader = cx.weak_entity();
        ui::ask(tr!("reader.remove_title"), tr!("reader.remove_description"), tr!("reader.remove"), true, window, cx, move |_, cx| {
            let _ = reader.update(cx, |reader, cx| {
                // The engine puts the name of the file in the note that stands in its place.
                if let Err(error) = reader.post.read(cx).engine.remove_files(id, &rust_i18n::t!("reader.removed_note", name = "{name}")) {
                    cx.emit(ReaderEvent::Failed(error));
                }
            });
        });
    }

    fn file_menu(menu: PopupMenu, reader: &WeakEntity<Reader>, file: &File, window: &mut Window, cx: &mut Context<PopupMenu>) -> PopupMenu {
        let item = |label: SharedString, icon: Icon, run: fn(&mut Reader, &File, &mut Window, &mut Context<Reader>)| {
            let (reader, file) = (reader.clone(), file.clone());
            PopupMenuItem::new(label).icon(ui::in_menu(icon)).on_click(move |_, window, cx| {
                let _ = reader.update(cx, |reader, cx| run(reader, &file, window, cx));
            })
        };
        let programs = files::programs_for(&file.name);
        let mut menu = menu.min_w(px(220.)).item(item(tr!("file.open"), IconName::ExternalLink.into(), |reader, file, window, cx| reader.want(file, Want::Open, window, cx)));
        if !programs.is_empty() {
            let (reader, file) = (reader.clone(), file.clone());
            menu = menu.inner(AppIcon::LayoutGrid, tr!("file.open_with"), window, cx, move |mut menu, _, _| {
                for program in &programs {
                    let (reader, file, path) = (reader.clone(), file.clone(), program.path.clone());
                    let (name, icon) = (program.name.clone(), files::program_icon(&program.path));
                    let line = PopupMenuItem::element(move |_, _| h_flex().gap_1p5().children(icon.clone().map(|icon| img(icon).size_4().flex_none())).child(name.clone()));
                    menu = menu.item(line.accessibility_label(program.name.clone()).on_click(move |_, window, cx| {
                        let _ = reader.update(cx, |reader, cx| reader.want(&file, Want::OpenWith(path.clone()), window, cx));
                    }));
                }
                menu
            });
        }
        if window.can_preview_files() {
            menu = menu.item(item(tr!("file.look"), IconName::Eye.into(), |reader, file, window, cx| reader.want(file, Want::Look, window, cx)));
        }
        if can_mark_up(&file.mime) {
            menu = menu.item(item(tr!("file.mark_up_reply"), AppIcon::PenTool.into(), |reader, file, window, cx| reader.want(file, Want::MarkUp, window, cx)));
        }
        menu.separator()
            .item(item(tr!("file.save"), AppIcon::Download.into(), |reader, file, window, cx| reader.download(file, window, cx)))
            .item(item(tr!("file.save_as"), AppIcon::FileDown.into(), |reader, file, window, cx| reader.save_as(file.clone(), window, cx)))
            .item(item(tr!("menu.copy"), IconName::Copy.into(), |reader, file, window, cx| reader.want(file, Want::Copy, window, cx)))
            .when(share::HERE, |menu| menu.item(item(tr!("file.share"), AppIcon::Share.into(), |reader, file, window, cx| reader.want(file, Want::Share(window.mouse_position()), window, cx))))
    }

    pub(super) fn render_files(&self, entry: &Entry, _: &jiff::ZonedDateTime, cx: &mut Context<Reader>) -> Option<impl IntoElement + use<>> {
        // The event stands over the text.
        let listed: Vec<&File> = entry.files.iter().filter(|file| !file.inline && !(entry.invitation.is_some() && file.is_calendar())).collect();
        if listed.is_empty() {
            return None;
        }
        let theme = cx.theme().clone();
        let of = entry.message.id;
        let total: u64 = listed.iter().map(|file| file.size).sum();
        let heading = h_flex()
            .gap_2()
            .text_xs()
            .text_color(theme.muted_foreground)
            .child(Icon::new(AppIcon::Paperclip).size_3p5())
            .child(div().flex_1().child(if listed.len() == 1 {
                tr!("reader.file_one", size = files::size_text(total))
            } else {
                tr!("reader.files", count = listed.len(), size = files::size_text(total))
            }))
            .when(listed.len() > 1, |this| {
                this.child(Button::new(("save-all", of as u64)).xsmall().ghost().label(tr!("reader.save_all")).on_click(cx.listener(move |this, _, window, cx| this.save_all(of, window, cx))))
            });
        // Pictures are there to be seen; the rest are cards.
        let picture = |file: &&File| !entry.icons && file.mime.starts_with("image/") && file.path.as_ref().is_some_and(|path| path.exists());
        let (pictures, cards): (Vec<&File>, Vec<&File>) = listed.into_iter().partition(picture);
        let pictures: Vec<AnyElement> = pictures.into_iter().map(|file| self.render_picture(file, cx)).collect();
        let cards: Vec<AnyElement> = cards.into_iter().map(|file| self.render_card(file, cx)).collect();
        Some(
            v_flex()
                .mx_4()
                .mb_4()
                .pt_3()
                .gap_2()
                .border_t_1()
                .border_color(theme.border)
                .child(heading)
                .when(!pictures.is_empty(), |this| this.child(h_flex().flex_wrap().items_start().gap_2().children(pictures)))
                .when(!cards.is_empty(), |this| this.child(h_flex().flex_wrap().gap_2().children(cards))),
        )
    }

    /// What every shape of a file can do: a menu, a drag, and being here before either.
    fn handled(&self, id: ElementId, file: &File, element: AnyElement, cx: &mut Context<Reader>) -> AnyElement {
        let (reader, menu_of, dragged, hovered) = (cx.weak_entity(), file.clone(), file.clone(), file.clone());
        div()
            .id(id)
            .child(element)
            .on_hover(cx.listener(move |this, over: &bool, _, cx| {
                if *over && hovered.path.is_none() && hovered.size <= READY {
                    // The answer is not asked for: a drag that starts too early only finds nothing to carry.
                    let _ = this.post.read(cx).engine.fetch_file(hovered.id);
                }
            }))
            .on_drag(DraggedFile { file: dragged }, |dragged, grip, _, cx| Ghost::new(Some(files::icon(&dragged.file.mime)), dragged.file.name.clone(), grip, cx))
            .external_drag_payload(|dragged: &DraggedFile, _, _| {
                let path = dragged.file.path.clone().filter(|path| path.exists())?;
                Some(ExternalDragPayload::Files(FileDragPaths::new([(path, false)])))
            })
            .context_menu(move |menu, window, cx| Reader::file_menu(menu, &reader, &menu_of, window, cx))
            .into_any_element()
    }

    fn render_picture(&self, file: &File, cx: &mut Context<Reader>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let open = file.clone();
        let element = v_flex()
            .id(("picture", file.id as u64))
            .test_support()
            .role(gpui_kit::Role::Button)
            .aria_label(tr!("reader.look_at", name = file.name))
            .gap_1()
            .cursor_pointer()
            .child(Picture::new(file.path.clone().unwrap_or_default(), PICTURE))
            .child(div().max_w(PICTURE.width).truncate().text_xs().text_color(muted).child(format!("{} · {}", file.name, files::size_text(file.size))))
            .on_click(cx.listener(move |this, _, window, cx| this.want(&open, Want::Look, window, cx)))
            .into_any_element();
        self.handled(("picture-box", file.id as u64).into(), file, element, cx)
    }

    fn render_card(&self, file: &File, cx: &mut Context<Reader>) -> AnyElement {
        let media = match &file.path {
            Some(path) if file.mime.starts_with("image/") => AttachmentMedia::new().src(path.clone()),
            _ => AttachmentMedia::new().child(files::icon(&file.mime)),
        };
        let (open, reader, menu_of) = (file.clone(), cx.weak_entity(), file.clone());
        let more = ui::icon_button(("file-menu", file.id as u64), Variant::Ghost, IconName::Ellipsis, tr!("file.menu", name = file.name))
            .dropdown_menu(move |menu, window, cx| Reader::file_menu(menu, &reader, &menu_of, window, cx));
        let element = Attachment::new()
            .id(("file", file.id as u64))
            .small()
            .w(px(264.))
            .status(if self.wants.iter().any(|(id, _)| *id == file.id) { AttachmentStatus::Processing } else { AttachmentStatus::Complete })
            .tooltip(file.name.clone())
            .media(media)
            .content(AttachmentContent::new().title(AttachmentTitle::new(file.name.clone())).description(AttachmentDescription::new(files::details(&file.name, file.size))))
            .actions(AttachmentActions::new().child(more))
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                // A click looks, a double click opens, as in the Finder.
                let want = if event.click_count() > 1 || !window.can_preview_files() { Want::Open } else { Want::Look };
                this.want(&open, want, window, cx);
            }))
            .into_any_element();
        self.handled(("file-box", file.id as u64).into(), file, element, cx)
    }
}
