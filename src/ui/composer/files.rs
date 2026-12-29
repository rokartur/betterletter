//! What goes along with a message: files, whole messages, and pictures in the text.

use std::path::{Path, PathBuf};

use betterletter_core::engine::Engine;
use betterletter_core::{Attached, AttachmentId, Draft, Error, MessageId, compose, marks};
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use rust_i18n::t;

use super::cards::{self, is_of_card};
use super::{Coming, Composer, ComposerEvent, can_mark_up};
use crate::settings::Settings;
use crate::ui::icons::AppIcon;
use crate::ui::motion::{self, Reveal};
use crate::ui::{self, Variant};
use crate::{files, tr};

/// Most servers turn larger messages away.
const HEAVY: u64 = 25_000_000;

impl Coming {
    fn name(&self) -> &str {
        match self {
            Coming::File(file) => &file.name,
            Coming::Message(_, name) => name,
            Coming::Outside(_) | Coming::Marked(_) => "",
        }
    }
}

/// Whether a text shows the picture `cid`.
pub(super) fn is_in_text(text: &str, cid: &str) -> bool {
    marks::pictures(text).iter().any(|(_, picture)| picture.cid == cid)
}

/// The same for the HTML of a quoted message.
pub(super) fn is_in_quote(html: &str, cid: &str) -> bool {
    html.contains(&format!("cid:{cid}\""))
}

impl Composer {
    /// Takes over a file of the forwarded message, or a whole message, once it is here.
    pub(super) fn bring(&mut self, coming: Coming, cx: &mut Context<Composer>) {
        let engine = self.post.read(cx).engine.clone();
        let asked = match &coming {
            Coming::File(file) => {
                if let Some(path) = file.path.clone().filter(|path| path.exists()) {
                    return self.copy(vec![(path, None)], file.cid.clone(), cx);
                }
                engine.fetch_file(file.id)
            }
            Coming::Message(id, _) => engine.fetch_source(*id),
            Coming::Outside(paths) => return self.attach(paths, cx),
            Coming::Marked(marked) => return self.watch(marked.clone(), cx),
        };
        match asked {
            Ok(_) => self.coming.push(coming),
            Err(error) => cx.emit(ComposerEvent::Failed(error)),
        }
        cx.notify();
    }

    /// Sends whole messages along, each as a file named after its subject.
    pub fn enclose(&mut self, messages: Vec<MessageId>, cx: &mut Context<Composer>) {
        for id in messages {
            let subject = self.post.read(cx).engine.store().message(id).ok().flatten().map(|message| message.subject).unwrap_or_default();
            self.bring(Coming::Message(id, format!("{}.eml", ui::reader::file_name(&subject))), cx);
        }
        self.touch(cx);
    }

    pub(super) fn file_came(&mut self, id: AttachmentId, came: &Result<PathBuf, Error>, cx: &mut Context<Composer>) {
        self.came(|coming| matches!(coming, Coming::File(file) if file.id == id), came, cx);
    }

    pub(super) fn message_came(&mut self, id: MessageId, came: &Result<PathBuf, Error>, cx: &mut Context<Composer>) {
        self.came(|coming| matches!(coming, Coming::Message(own, _) if *own == id), came, cx);
    }

    fn came(&mut self, is: impl Fn(&Coming) -> bool, came: &Result<PathBuf, Error>, cx: &mut Context<Composer>) {
        let Some(at) = self.coming.iter().position(is) else { return };
        if matches!(came, Err(Error::Paused)) {
            // Its place is kept until there is a connection again.
            self.refused = true;
            return cx.notify();
        }
        let coming = self.coming.remove(at);
        match (came, coming) {
            (Ok(path), Coming::File(file)) => self.copy(vec![(path.clone(), None)], file.cid, cx),
            (Ok(path), Coming::Message(_, name)) => self.copy(vec![(path.clone(), Some(name))], None, cx),
            (_, Coming::Outside(_) | Coming::Marked(_)) => {}
            (Err(error), _) => cx.emit(ComposerEvent::Failed(error.clone())),
        }
        cx.notify();
    }

    /// Asks once more for what could not come while the user was offline.
    pub(super) fn ask_again(&mut self, cx: &mut Context<Composer>) {
        if self.refused && !self.post.read(cx).is_offline() {
            self.refused = false;
            std::mem::take(&mut self.coming).into_iter().for_each(|coming| self.bring(coming, cx));
        }
        cx.notify();
    }

    pub fn attach(&mut self, paths: &[PathBuf], cx: &mut Context<Composer>) {
        self.copy(paths.iter().map(|path| (path.clone(), None)).collect(), None, cx);
    }

    /// Copies files for the draft off the UI thread: they may be large, or on a slow disk.
    fn copy(&mut self, paths: Vec<(PathBuf, Option<String>)>, cid: Option<String>, cx: &mut Context<Composer>) {
        let engine = self.post.read(cx).engine.clone();
        self.copying += 1;
        let copied = cx.background_spawn(async move {
            let attach = |(path, name): &(PathBuf, Option<String>)| {
                let file = engine.attach(path)?;
                Ok::<_, Error>(match name {
                    Some(name) => Attached { mime: compose::mime_of(name).to_string(), name: name.clone(), ..file },
                    None => file,
                })
            };
            paths.iter().map(attach).collect::<Vec<_>>()
        });
        cx.spawn(async move |this, cx| {
            let copied = copied.await;
            let _ = this.update(cx, |this, cx| {
                this.copying -= 1;
                for file in copied {
                    match file {
                        Ok(file) => this.draft.files.push(Attached { cid: cid.clone(), ..file }),
                        Err(error) => cx.emit(ComposerEvent::Failed(error)),
                    }
                }
                this.touch(cx);
            });
        })
        .detach();
        cx.notify();
    }

    /// `inside` puts pictures into the text.
    pub(super) fn pick_files(&mut self, inside: bool, window: &mut Window, cx: &mut Context<Composer>) {
        if self.is_redirect() {
            return;
        }
        let prompt = if inside { tr!("command.picture") } else { tr!("command.attach") };
        let picked = files::pick(if inside { files::Wanted::Files } else { files::Wanted::All }, prompt, cx);
        cx.spawn_in(window, async move |this, cx| {
            let paths = picked.await;
            if !paths.is_empty() {
                let _ = this.update_in(cx, |this, window, cx| if inside { this.place_pictures(&paths, window, cx) } else { this.attach(&paths, cx) });
            }
        })
        .detach();
    }

    /// Puts pictures where the caret is; what is no picture goes along as a file.
    fn place_pictures(&mut self, paths: &[PathBuf], window: &mut Window, cx: &mut Context<Composer>) {
        let engine = self.post.read(cx).engine.clone();
        for path in paths {
            match engine.attach(path) {
                Ok(file) => self.place(file, window, cx),
                Err(error) => cx.emit(ComposerEvent::Failed(error)),
            }
        }
    }

    fn place(&mut self, mut file: Attached, window: &mut Window, cx: &mut Context<Composer>) {
        if file.mime.starts_with("image/") && !self.plain.get() {
            // Short, for it stands in the text; the message gives it a longer one.
            let taken: Vec<&str> = self.draft.files.iter().filter_map(|own| own.cid.as_deref()).collect();
            let cid = (1..).map(|number: usize| number.to_string()).find(|cid| !taken.contains(&cid.as_str())).unwrap_or_default();
            file.cid = Some(cid.clone());
            let name = file.name.clone();
            self.draft.files.push(file);
            // The field asks how large the picture is as soon as it stands in it.
            self.show_pictures(window, cx);
            self.text.update(cx, |text, cx| {
                text.insert_picture(&cid, &name, window, cx);
                text.focus(window, cx);
            });
            return self.touch(cx);
        }
        self.draft.files.push(file);
        self.touch(cx);
    }

    /// Turns a picture among the files into one in the text, or back.
    fn move_picture(&mut self, at: usize, window: &mut Window, cx: &mut Context<Composer>) {
        if at >= self.draft.files.len() {
            return;
        }
        let file = self.draft.files.remove(at);
        match file.cid.clone().filter(|cid| self.shows(cid, cx)) {
            None => self.place(file, window, cx),
            Some(cid) => {
                self.text.update(cx, |text, cx| text.drop_picture(&cid, window, cx));
                self.draft.files.insert(at, Attached { cid: None, ..file });
                self.touch(cx);
            }
        }
    }

    /// Tells the field where the files of its pictures are.
    pub(super) fn show_pictures(&self, window: &mut Window, cx: &mut Context<Composer>) {
        let files: Vec<_> = self.draft.files.iter().filter(|file| !is_of_card(file)).filter_map(|file| Some((file.cid.clone()?, file.path.clone()))).collect();
        self.text.update(cx, |text, cx| text.set_pictures(files, window, cx));
    }

    fn picture_at(&self, cid: &str) -> Option<usize> {
        self.draft.files.iter().position(|file| file.cid.as_deref() == Some(cid))
    }

    pub(super) fn look_at_picture(&mut self, cid: &str, window: &mut Window, cx: &mut Context<Composer>) {
        if let Some(at) = self.picture_at(cid) {
            self.look_at(at, window, cx);
        }
    }

    pub(super) fn picture_menu(composer: &WeakEntity<Composer>, cid: &str, menu: PopupMenu, cx: &App) -> PopupMenu {
        let there = composer.upgrade().and_then(|this| {
            let this = this.read(cx);
            let at = this.picture_at(cid)?;
            Some((at, this.draft.files[at].clone()))
        });
        match there {
            Some((at, file)) => Composer::file_menu(menu, composer, at, &file, true),
            None => menu,
        }
    }

    /// Takes pictures and files from the clipboard; text goes into the field as usual.
    pub(super) fn paste(&mut self, window: &mut Window, cx: &mut Context<Composer>) -> bool {
        if self.is_redirect() || !self.text.read(cx).is_focused(window, cx) {
            return false;
        }
        let Some(item) = cx.read_from_clipboard() else { return false };
        let mut paths = Vec::new();
        let mut taken = false;
        for entry in item.entries() {
            match entry {
                ClipboardEntry::Image(image) => {
                    let name = format!("{}.{}", t!("compose.pasted_picture"), image.format.extension());
                    match self.post.read(cx).engine.attach_bytes(&name, &image.bytes) {
                        Ok(file) => self.place(file, window, cx),
                        Err(error) => cx.emit(ComposerEvent::Failed(error)),
                    }
                    taken = true;
                }
                ClipboardEntry::ExternalPaths(external) => paths.extend(external.paths().to_vec()),
                ClipboardEntry::String(_) => {}
            }
        }
        if !paths.is_empty() {
            self.attach(&paths, cx);
            taken = true;
        }
        taken
    }

    fn remove_file(&mut self, at: usize, window: &mut Window, cx: &mut Context<Composer>) {
        if at < self.draft.files.len() {
            let file = self.draft.files.remove(at);
            if let Some(cid) = &file.cid {
                self.text.update(cx, |text, cx| text.drop_picture(cid, window, cx));
            }
            self.touch(cx);
        }
    }

    /// Whether the picture `cid` stands in the text now.
    fn shows(&self, cid: &str, cx: &App) -> bool {
        !self.plain.get() && is_in_text(&self.text.read(cx).text(), cid)
    }

    /// The draft as it is kept and sent. While it is being written a picture keeps its id even when its mark is gone
    /// from the text, which may come back with the next paste.
    pub(super) fn settled(&self, leaves: bool, cx: &App) -> Draft {
        let mut draft = self.draft.clone();
        cards::settle(&mut draft);
        settle(&mut draft);
        self.settle_seals(&mut draft, leaves, cx);
        draft
    }

    // How large pictures leave.

    pub(super) fn has_pictures(&self) -> bool {
        self.draft.files.iter().any(shrinks)
    }

    /// Makes the pictures smaller before they leave, where that is wanted. True while it does.
    pub(super) fn shrink(&mut self, cx: &mut Context<Composer>) -> bool {
        let Some(edge) = cx.global::<Settings>().picture_size.edge().filter(|_| !self.shrunk && self.has_pictures()) else { return false };
        self.shrunk = true;
        self.copying += 1;
        let (engine, files) = (self.post.read(cx).engine.clone(), self.draft.files.clone());
        let made = cx.background_spawn(async move { files.into_iter().map(|file| if shrinks(&file) { smaller(&engine, &file, edge).unwrap_or(file) } else { file }).collect::<Vec<_>>() });
        cx.spawn(async move |this, cx| {
            let made = made.await;
            let _ = this.update(cx, |this, cx| {
                this.copying -= 1;
                this.draft.files = made;
                cx.notify();
            });
        })
        .detach();
        true
    }

    pub(super) fn render_files(&self, window: &mut Window, cx: &mut Context<Composer>) -> Option<Reveal> {
        let nothing = self.draft.files.iter().all(is_of_card) && self.coming.is_empty() && self.copying == 0;
        let files = (!nothing).then(|| self.render_chips(window, cx));
        motion::at_times("files-fold", files, window, cx)
    }

    fn file_menu(mut menu: PopupMenu, composer: &WeakEntity<Composer>, at: usize, file: &Attached, inside: bool) -> PopupMenu {
        let item = |label: SharedString, icon: Icon, run: fn(&mut Composer, usize, &mut Window, &mut Context<Composer>)| {
            let composer = composer.clone();
            PopupMenuItem::new(label).icon(ui::in_menu(icon)).on_click(move |_, window, cx| drop(composer.update(cx, |composer, cx| run(composer, at, window, cx))))
        };
        menu = menu
            .min_w(px(200.))
            .item(item(tr!("file.open"), IconName::ExternalLink.into(), |composer, at, _, cx| composer.draft.files.get(at).into_iter().for_each(|file| files::open(&file.path, cx))));
        if cfg!(target_os = "macos") {
            menu = menu.item(item(tr!("file.look"), IconName::Eye.into(), Composer::look_at));
        }
        if can_mark_up(&file.mime) {
            menu = menu.item(item(tr!("file.mark_up"), AppIcon::PenTool.into(), |composer, at, _, cx| composer.mark_up(at, cx)));
        }
        if file.mime.starts_with("image/") {
            menu = menu.item(item(if inside { tr!("compose.as_file") } else { tr!("compose.into_text") }, AppIcon::Image.into(), Composer::move_picture));
        }
        menu.separator().item(item(tr!("compose.take_out"), IconName::Close.into(), Composer::remove_file))
    }

    fn look_at(&mut self, at: usize, window: &mut Window, cx: &mut Context<Composer>) {
        let Some(file) = self.draft.files.get(at) else { return };
        files::look(&file.path, window, cx);
    }

    /// A file that goes along: its name and size, a menu, and a button that takes it out. A click looks at it.
    fn render_file(&self, at: usize, file: &Attached, cx: &mut Context<Composer>) -> impl IntoElement + use<> {
        let inside = file.cid.as_ref().is_some_and(|cid| self.shows(cid, cx));
        let menu = {
            let (composer, file) = (cx.weak_entity(), file.clone());
            move |menu: PopupMenu| Composer::file_menu(menu, &composer, at, &file, inside)
        };
        let more = menu.clone();
        ui::chip(file, cx)
            .id(("attached", at))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, window, cx| this.look_at(at, window, cx)))
            .child(div().flex_none().text_color(cx.theme().muted_foreground).child(if inside { t!("compose.in_text").to_string() } else { files::size_text(file.size) }))
            // The buttons keep their presses: the chip under them would show the file too.
            .child(
                h_flex()
                    .flex_none()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        ui::icon_button(("file-menu", at), Variant::Ghost, IconName::Ellipsis, tr!("file.menu", name = file.name))
                            .size(px(22.))
                            .rounded_full()
                            .dropdown_menu(move |menu, _, _| more(menu)),
                    )
                    .child(
                        ui::icon_button(("remove-file", at), Variant::Ghost, IconName::Close, tr!("compose.remove", name = file.name))
                            .size(px(22.))
                            .rounded_full()
                            .on_click(cx.listener(move |this, _, window, cx| this.remove_file(at, window, cx))),
                    ),
            )
            .context_menu(move |own, _, _| menu(own))
    }

    fn render_chips(&self, window: &mut Window, cx: &mut Context<Composer>) -> impl IntoElement + use<> {
        #[derive(Clone)]
        enum Chip {
            File(usize, Attached),
            /// Something on its way, by its name, and where it stands among what can be left out.
            Waiting(String, Option<usize>),
        }
        let quote = self.draft.quote.as_ref().map(|quote| quote.html.as_str()).unwrap_or_default();
        // The pictures of a quoted text and of the previews are not the user's to move.
        let own = self.draft.files.iter().enumerate().filter(|(_, file)| !is_of_card(file) && file.cid.as_ref().is_none_or(|cid| !is_in_quote(quote, cid)));
        let own = own.map(|(at, file)| (SharedString::from(file.path.display().to_string()).into(), Chip::File(at, file.clone())));
        let coming = self.coming.iter().enumerate().filter(|(_, coming)| !matches!(coming, Coming::File(file) if file.cid.is_some()));
        let coming = coming.map(|(at, coming)| (("coming", at).into(), Chip::Waiting(coming.name().to_string(), Some(at))));
        let copying = (self.copying > 0).then(|| ("copying".into(), Chip::Waiting(t!("compose.copying").to_string(), None)));
        let offline = self.post.read(cx).is_offline();
        let chips: Vec<(ElementId, Chip)> = own.chain(coming).chain(copying).collect();
        let chips = motion::kept("chips", chips, window, cx).into_iter().map(|chip| {
            let look = match &chip.thing {
                Chip::File(at, file) => self.render_file(*at, file, cx).into_any_element(),
                Chip::Waiting(name, at) => {
                    let sign = if offline && at.is_some() { Icon::new(AppIcon::WifiOff).size_3p5().into_any_element() } else { Spinner::new().xsmall().into_any_element() };
                    let look = ui::pill(sign, name.clone(), cx).text_color(cx.theme().muted_foreground);
                    match *at {
                        Some(at) => {
                            let drop = cx.listener(move |this, _, _, cx| {
                                // It may have come while its line was still folding away.
                                if at < this.coming.len() {
                                    this.coming.remove(at);
                                    this.touch(cx);
                                }
                            });
                            let look = look.id(("coming", at)).when(offline, |this| this.tooltip(|window, cx| Tooltip::new(tr!("compose.file_offline")).build(window, cx)));
                            look.child(ui::icon_button(("drop-coming", at), Variant::Ghost, IconName::Close, tr!("compose.remove", name = name)).size(px(22.)).rounded_full().on_click(drop))
                                .into_any_element()
                        }
                        None => look.pr_3().into_any_element(),
                    }
                }
            };
            // The room between them is theirs, so that it opens and closes with them.
            chip.show(Axis::Horizontal, div().pr_1p5().pb_1p5().child(look))
        });
        let chips: Vec<Reveal> = chips.collect();
        let total: u64 = self.draft.files.iter().map(|file| file.size).sum();
        let heavy = (total > HEAVY).then(|| {
            h_flex().pb_1p5().gap_1p5().text_xs().text_color(cx.theme().warning).child(Icon::new(IconName::TriangleAlert).size_3p5()).child(tr!("compose.heavy", size = files::size_text(total)))
        });
        h_flex().id("files").flex_none().max_h(px(124.)).overflow_y_scroll().flex_wrap().pl(px(14.)).pr_2().pb_0p5().children(chips).children(motion::at_times("heavy-fold", heavy, window, cx))
    }
}

/// A picture whose mark the user took out of the text goes along as a file. What the quote shows stays in it, and a
/// message without any looks leaves it out.
fn settle(draft: &mut Draft) {
    let quote = draft.quote.as_ref().map(|quote| quote.html.as_str()).unwrap_or_default();
    let (plain, text) = (draft.plain, draft.text.as_str());
    draft.files.retain_mut(|file| {
        let Some(cid) = file.cid.clone().filter(|_| !is_of_card(file)) else { return true };
        let (typed, quoted) = (is_in_text(text, &cid), is_in_quote(quote, &cid));
        if plain || !typed && !quoted {
            file.cid = None;
        }
        !(plain && quoted && !typed)
    });
}

/// Whether a file is a photo that may leave smaller. A small one, a drawing or a moving picture stays as it is.
fn shrinks(file: &Attached) -> bool {
    matches!(file.mime.as_str(), "image/jpeg" | "image/png" | "image/heic" | "image/tiff" | "image/webp") && file.size > 60_000 && !is_of_card(file)
}

/// The picture no longer than `edge` on its longer side. None when it is that small already.
fn smaller(engine: &Engine, file: &Attached, edge: u32) -> Option<Attached> {
    let folder = std::env::temp_dir().join(format!("betterletter-{}-{:x}", std::process::id(), file.size));
    std::fs::create_dir_all(&folder).ok()?;
    let to = folder.join(&file.name);
    let made = shrink(&file.path, &to, edge).then(|| engine.attach(&to).ok()).flatten();
    let _ = std::fs::remove_dir_all(&folder);
    made.filter(|made| made.size < file.size).map(|made| Attached { cid: file.cid.clone(), name: file.name.clone(), mime: file.mime.clone(), ..made })
}

/// By the converter macOS has.
#[cfg(target_os = "macos")]
fn shrink(from: &Path, to: &Path, edge: u32) -> bool {
    std::process::Command::new("/usr/bin/sips").arg("-Z").arg(edge.to_string()).arg(from).arg("--out").arg(to).output().is_ok_and(|done| done.status.success())
}

/// Other kinds than these three stay as large as they are.
#[cfg(not(target_os = "macos"))]
fn shrink(from: &Path, to: &Path, edge: u32) -> bool {
    use image::codecs::{jpeg::JpegEncoder, png::PngEncoder, webp::WebPEncoder};
    use image::{DynamicImage, ImageDecoder as _, ImageEncoder, ImageFormat, ImageReader, imageops::FilterType};
    fn write(picture: &DynamicImage, mut encoder: impl ImageEncoder, colors: Option<Vec<u8>>) -> image::ImageResult<()> {
        if let Some(colors) = colors {
            // Where they cannot be kept the picture is no worse off than most.
            let _ = encoder.set_icc_profile(colors);
        }
        picture.write_with_encoder(encoder)
    }
    let shrink = || -> image::ImageResult<bool> {
        let reader = ImageReader::open(from)?.with_guessed_format()?;
        let format = reader.format();
        let mut decoder = reader.into_decoder()?;
        let (width, height) = decoder.dimensions();
        if width.max(height) <= edge {
            return Ok(false);
        }
        let (colors, turned) = (decoder.icc_profile()?, decoder.orientation()?);
        let mut picture = DynamicImage::from_decoder(decoder)?.resize(edge, edge, FilterType::Lanczos3);
        picture.apply_orientation(turned);
        let file = std::io::BufWriter::new(std::fs::File::create(to)?);
        match format {
            Some(ImageFormat::Jpeg) => write(&picture, JpegEncoder::new_with_quality(file, 85), colors)?,
            Some(ImageFormat::Png) => write(&picture, PngEncoder::new(file), colors)?,
            Some(ImageFormat::WebP) => write(&picture, WebPEncoder::new_lossless(file), colors)?,
            _ => return Ok(false),
        }
        Ok(true)
    };
    shrink().unwrap_or_else(|error| {
        eprintln!("betterletter: {}: {error}", from.display());
        false
    })
}

#[cfg(test)]
mod tests {
    use betterletter_core::{Attached, Draft, Quote};

    use super::settle;

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn a_large_picture_shrinks_and_a_small_one_stays() {
        let folder = std::env::temp_dir().join(format!("betterletter-shrink-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        for name in ["a.jpg", "a.png", "a.webp"] {
            let (from, to) = (folder.join(name), folder.join(format!("small-{name}")));
            image::RgbImage::from_fn(400, 200, |x, y| image::Rgb([x as u8, y as u8, 9])).save(&from).unwrap();
            assert!(!super::shrink(&from, &to, 400), "{name}");
            assert!(super::shrink(&from, &to, 100), "{name}");
            assert_eq!(image::image_dimensions(&to).unwrap(), (100, 50), "{name}");
        }
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_picture_belongs_to_the_text_only_while_it_stands_there() {
        let file = |cid: &str| Attached { cid: Some(cid.into()), name: format!("{cid}.png"), ..Attached::default() };
        let quote = Quote { html: "<img src=\"cid:q\">".into(), ..Quote::default() };
        let draft = Draft { text: format!("See {}", betterletter_core::marks::picture("1", "1.png")), quote: Some(quote), files: vec![file("1"), file("2"), file("q")], ..Draft::default() };
        let ids = |plain: bool| {
            let mut draft = Draft { plain, ..draft.clone() };
            settle(&mut draft);
            draft.files.into_iter().map(|file| (file.name, file.cid)).collect::<Vec<_>>()
        };
        assert_eq!(ids(false), [("1.png".into(), Some("1".into())), ("2.png".into(), None), ("q.png".into(), Some("q".into()))]);
        // Without looks the pictures are files, and those of the quote stay behind.
        assert_eq!(ids(true), [("1.png".to_string(), None), ("2.png".to_string(), None)]);
    }
}
