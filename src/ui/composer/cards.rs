//! Previews of the links in the text: what their pages say about themselves, as cards that go along under the links. A
//! page is asked only when the user wants that, for the one link or for all of them.

use std::io::Cursor;
use std::net::IpAddr;
use std::path::PathBuf;
use std::time::Duration;

use betterletter_core::engine::Engine;
use betterletter_core::{Attached, Card, CardPicture, Draft, Error, about, compose, http, marks};
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::component::skeleton::Skeleton;
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, StyledExt as _, h_flex, v_flex};
use gpui_kit::*;
use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::{DynamicImage, GenericImageView as _, ImageDecoder as _, ImageFormat, ImageReader, Limits, Rgb, RgbImage};

use super::Composer;
use crate::settings::{Previews, Settings};
use crate::ui::icons::AppIcon;
use crate::ui::motion::{self, Reveal};
use crate::ui::{self, CONTROL, TEXT, Variant};
use crate::{errors, files, tr};

/// How long the writing rests before the links in it are looked at, and how long when the last one may still go on.
const REST: Duration = Duration::from_millis(700);
const LONGER: Duration = Duration::from_millis(2500);
/// How long a page has for its picture, and how long it is told that it has nothing to show.
const PATIENCE: Duration = Duration::from_secs(10);
const TOLD: Duration = Duration::from_secs(5);
/// More of them than this come only one by one, when the user asks.
const MANY: usize = 3;
/// The longer side of a picture: twice as many pixels as the card is wide, for sharp screens.
const EDGE: u32 = 2 * compose::CARD;
/// A picture this small goes along as it came.
const LIGHT: usize = 150_000;
/// Two of them side by side in a pane of the usual width.
const CARD: Size<Pixels> = size(px(290.), px(58.));

/// What the composer knows of the links in the text.
#[derive(Default)]
pub(super) struct Links {
    /// All of them as the last change left them.
    here: Vec<String>,
    /// Those of the text it began with, whose pages nobody but the user asks.
    begun: Vec<String>,
    /// Those whose pages are being asked, and those that had nothing to show.
    asked: Vec<(String, Answer)>,
    /// The one whose preview is offered.
    offered: Option<String>,
    looking: Option<Task<()>>,
}

#[allow(dead_code, reason = "a task goes on for as long as it is held")]
enum Answer {
    Coming(Task<()>),
    /// Why there is none, for a moment.
    Nothing(SharedString, Task<()>),
}

impl Links {
    pub(super) fn of(text: &str) -> Links {
        let here = targets(text);
        Links { begun: here.clone(), here, ..Links::default() }
    }

    /// Whether a page is still being read.
    pub(super) fn is_busy(&self) -> bool {
        self.asked.iter().any(|(_, answer)| matches!(answer, Answer::Coming(_)))
    }
}

/// Whether a file is the picture of a card. Those of a quoted message have longer names.
pub(super) fn is_of_card(file: &Attached) -> bool {
    file.cid.as_ref().is_some_and(|cid| cid.starts_with("card-") && !cid.contains('@'))
}

/// Leaves out the cards whose links are gone, and with each its picture.
pub(super) fn settle(draft: &mut Draft) {
    let here = if draft.plain { Vec::new() } else { targets(&draft.text) };
    draft.cards.retain(|card| here.contains(&card.url));
    draft.bare.retain(|link| here.contains(link));
    let cards = std::mem::take(&mut draft.cards);
    draft.files.retain(|file| !is_of_card(file) || cards.iter().any(|card| card.picture.as_ref().is_some_and(|picture| file.cid.as_ref() == Some(&picture.cid))));
    draft.cards = cards;
}

fn targets(text: &str) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    for (_, link) in marks::links(text) {
        if !found.contains(&link) {
            found.push(link);
        }
    }
    found
}

/// Whether a link leads to where everyone can go. What stands in the user's own network is nobody else's to see, and
/// asking it may do something there.
fn is_public(link: &str) -> bool {
    let host = about::host(link);
    let name = host.split(':').next().unwrap_or_default();
    match name.parse::<IpAddr>() {
        Ok(IpAddr::V4(address)) => !(address.is_private() || address.is_loopback() || address.is_link_local() || address.is_unspecified()) || cfg!(feature = "demo") && address.is_loopback(),
        Ok(IpAddr::V6(_)) => false,
        Err(_) => name.contains('.') && !name.ends_with('.') && ![".local", ".lan", ".internal", ".home.arpa", ".localhost"].iter().any(|end| name.ends_with(end)),
    }
}

impl Composer {
    /// Looks at the links in the text once the writing rests.
    pub(super) fn follow_links(&mut self, cx: &mut Context<Composer>) {
        let text = self.text.read(cx);
        let raw = text.raw();
        let (caret, links) = (text.selected(cx).end, marks::links(&raw));
        // A link typed letter by letter is whole when something comes after it. One that was pasted is that at once.
        let grew = |link: &str| self.links.here.iter().any(|last| last != link && (link.starts_with(last.as_str()) || last.starts_with(link)));
        let rest = if links.iter().any(|(place, link)| place.end == caret && grew(link)) { LONGER } else { REST };
        self.links.here = targets(&raw);
        self.links.offered.take_if(|link| !self.links.here.contains(link));
        self.links.looking = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(rest).await;
            let _ = this.update(cx, |this, cx| this.offer_previews(cx));
        }));
    }

    /// Offers a preview of the first link that has none, or makes them right away, as the user wants it.
    pub(super) fn offer_previews(&mut self, cx: &mut Context<Composer>) {
        let wanted = cx.global::<Settings>().link_previews;
        self.links.offered = None;
        cx.notify();
        if wanted == Previews::Never || self.plain.get() || self.is_redirect() || self.post.read(cx).is_offline() {
            return;
        }
        let signature = targets(&self.signature);
        let is_new = |link: &&String| {
            let known = self.draft.bare.contains(link) || self.draft.cards.iter().any(|card| card.url == **link) || self.links.asked.iter().any(|(asked, _)| asked == *link);
            !known && !signature.contains(link) && is_public(link)
        };
        let mut new: Vec<String> = self.links.here.iter().filter(is_new).cloned().collect();
        if wanted == Previews::Always {
            let room = MANY.saturating_sub(self.draft.cards.len() + self.links.asked.len());
            let own: Vec<String> = new.iter().filter(|link| !self.links.begun.contains(link)).take(room).cloned().collect();
            new.retain(|link| !own.contains(link));
            own.into_iter().for_each(|link| self.ask_page(link, false, cx));
        }
        self.links.offered = new.into_iter().next();
    }

    /// Reads the page behind `link`. `told` when the user waits for it, and wants to know when it has nothing to show.
    fn ask_page(&mut self, link: String, told: bool, cx: &mut Context<Composer>) {
        self.draft.bare.retain(|bare| *bare != link);
        self.links.asked.retain(|(asked, _)| *asked != link);
        let engine = self.post.read(cx).engine.clone();
        let made = cx.background_spawn({
            let link = link.clone();
            async move { read(&engine, &link) }
        });
        let answer = Answer::Coming(cx.spawn({
            let link = link.clone();
            async move |this, cx| {
                let made = made.await;
                let _ = this.update(cx, |this, cx| this.page_answered(link, made, told, cx));
            }
        }));
        self.links.asked.push((link, answer));
        cx.notify();
    }

    fn page_answered(&mut self, link: String, made: Result<Option<(Card, Option<Attached>)>, Error>, told: bool, cx: &mut Context<Composer>) {
        self.links.asked.retain(|(asked, _)| *asked != link);
        let why = match made {
            Ok(Some((mut card, picture))) => {
                if let Some((file, own)) = picture.zip(card.picture.as_mut()) {
                    let taken = |cid: &str| self.draft.files.iter().any(|file| file.cid.as_deref() == Some(cid));
                    own.cid = (1..).map(|number: usize| format!("card-{number}")).find(|cid| !taken(cid)).unwrap_or_default();
                    self.draft.files.push(Attached { cid: Some(own.cid.clone()), ..file });
                }
                self.draft.cards.push(card);
                self.touch(cx);
                return self.offer_previews(cx);
            }
            Ok(None) => tr!("compose.no_preview"),
            Err(error) => errors::in_short(&error).into(),
        };
        // It is not asked again by itself.
        self.draft.bare.push(link.clone());
        if told {
            let forget = cx.spawn({
                let link = link.clone();
                async move |this, cx| {
                    cx.background_executor().timer(TOLD).await;
                    let _ = this.update(cx, |this, cx| {
                        this.links.asked.retain(|(asked, _)| *asked != link);
                        this.offer_previews(cx);
                    });
                }
            });
            self.links.asked.push((link, Answer::Nothing(why, forget)));
        }
        self.offer_previews(cx);
    }

    /// The user wants no preview of this link.
    fn leave_bare(&mut self, link: &str, cx: &mut Context<Composer>) {
        self.links.asked.retain(|(asked, _)| asked != link);
        for card in self.draft.cards.extract_if(.., |card| card.url == link) {
            if let Some(picture) = card.picture {
                self.draft.files.retain(|file| file.cid.as_ref() != Some(&picture.cid));
            }
        }
        if !self.draft.bare.iter().any(|bare| bare == link) {
            self.draft.bare.push(link.to_string());
        }
        self.touch(cx);
        self.offer_previews(cx);
    }

    /// What the menu of the text has for the link it was called up on.
    pub(super) fn link_menu(composer: &WeakEntity<Composer>, menu: PopupMenu, cx: &App) -> PopupMenu {
        let Some(this) = composer.upgrade().filter(|this| !this.read(cx).plain.get()) else { return menu };
        let this = this.read(cx);
        let text = this.text.read(cx);
        let at = text.menu_place(cx);
        let Some((_, link)) = marks::links(&text.raw()).into_iter().find(|(place, _)| (place.start..=place.end).contains(&at)) else { return menu };
        let open = link.clone();
        let menu = menu.item(PopupMenuItem::new(tr!("reader.open_link")).icon(ui::in_menu(IconName::ExternalLink)).on_click(move |_, _, cx| files::browse(&open, cx)));
        if this.links.asked.iter().any(|(asked, answer)| *asked == link && matches!(answer, Answer::Coming(_))) {
            return menu;
        }
        let has = this.draft.cards.iter().any(|card| card.url == link);
        let composer = composer.clone();
        let item = if has {
            PopupMenuItem::new(tr!("compose.drop_preview")).icon(ui::in_menu(AppIcon::Newspaper))
        } else {
            PopupMenuItem::new(tr!("compose.make_preview")).icon(ui::in_menu(AppIcon::Newspaper)).disabled(this.post.read(cx).is_offline())
        };
        menu.item(item.on_click(move |_, _, cx| {
            let _ = composer.update(cx, |this, cx| if has { this.leave_bare(&link, cx) } else { this.ask_page(link.clone(), true, cx) });
        }))
    }

    pub(super) fn render_cards(&self, window: &mut Window, cx: &mut Context<Composer>) -> Option<Reveal> {
        let here = |link: &String| self.links.here.contains(link);
        let is_there = !self.plain.get()
            && !self.is_redirect()
            && !self.preview
            && (self.links.offered.is_some() || self.links.asked.iter().any(|(link, _)| here(link)) || self.draft.cards.iter().any(|card| here(&card.url)));
        let cards = is_there.then(|| self.render_row(window, cx));
        motion::at_times("cards-fold", cards, window, cx)
    }

    fn render_row(&self, window: &mut Window, cx: &mut Context<Composer>) -> Stateful<Div> {
        #[derive(Clone)]
        enum Shown {
            Card(Card, Option<PathBuf>),
            Coming(String),
            Nothing(String, SharedString),
            Offer(String),
        }
        let here = |link: &String| self.links.here.contains(link);
        let key = |kind: &str, link: &str| ElementId::from(SharedString::from(format!("{kind}-{link}")));
        let file = |picture: &CardPicture| self.draft.files.iter().find(|file| file.cid.as_ref() == Some(&picture.cid)).map(|file| file.path.clone());
        let cards = self.draft.cards.iter().filter(|card| here(&card.url)).map(|card| (key("card", &card.url), Shown::Card(card.clone(), card.picture.as_ref().and_then(file))));
        let asked = self.links.asked.iter().filter(|(link, _)| here(link)).map(|(link, answer)| {
            let shown = match answer {
                Answer::Coming(_) => Shown::Coming(link.clone()),
                Answer::Nothing(why, _) => Shown::Nothing(link.clone(), why.clone()),
            };
            (key("card", link), shown)
        });
        let offered = self.links.offered.iter().map(|link| (key("offer", link), Shown::Offer(link.clone())));
        let shown: Vec<_> = cards.chain(asked).chain(offered).collect();
        let shown: Vec<Reveal> = motion::kept("cards", shown, window, cx)
            .into_iter()
            .map(|kept| {
                let look = match &kept.thing {
                    Shown::Card(card, picture) => self.render_card(card, picture.clone(), cx),
                    Shown::Coming(link) => self
                        .render_box(link, Skeleton::new().size_full().into_any_element(), Skeleton::new().h(px(10.)).w(px(150.)).my(px(4.)).into_any_element(), about::host(link).into(), cx)
                        .into_any_element(),
                    Shown::Nothing(link, why) => {
                        let host = div().truncate().child(about::host(link)).into_any_element();
                        self.render_box(link, sign(IconName::Globe.into(), cx), host, why.clone(), cx).into_any_element()
                    }
                    Shown::Offer(link) => self.render_offer(link, cx),
                };
                kept.show(Axis::Horizontal, div().pr_1p5().pb_1p5().child(look))
            })
            .collect();
        h_flex().id("cards").w_full().flex_none().max_h(px(136.)).overflow_y_scroll().flex_wrap().pl(px(14.)).pr_2().children(shown)
    }

    /// A card as it stands in the composer: small, whatever it will be in the message. A click opens the page.
    fn render_card(&self, card: &Card, picture: Option<PathBuf>, cx: &mut Context<Composer>) -> AnyElement {
        let theme = cx.theme();
        let media = match picture {
            // Its corners are those of the card, inside the border.
            Some(path) => img(path).size_full().object_fit(ObjectFit::Cover).rounded_l(theme.radius_lg - px(1.)).into_any_element(),
            None => sign(IconName::Globe.into(), cx),
        };
        let title = div().truncate().font_medium().child(card.title.clone());
        let url = card.url.clone();
        let own = self.render_box(&card.url, media, title.into_any_element(), card.site.clone().into(), cx);
        ui::appear(
            SharedString::from(format!("card-here-{url}")),
            div().child(
                own.cursor_pointer().hover(|this| this.border_color(cx.theme().input)).aria_label(tr!("compose.preview_of", title = card.title)).on_click(move |_, _, cx| files::browse(&url, cx)),
            ),
            cx,
        )
    }

    fn render_box(&self, link: &str, media: AnyElement, title: AnyElement, note: SharedString, cx: &mut Context<Composer>) -> Stateful<Div> {
        let theme = cx.theme();
        let drop = {
            let link = link.to_string();
            cx.listener(move |this, _, _, cx| this.leave_bare(&link, cx))
        };
        let name = about::host(link);
        h_flex()
            .id(SharedString::from(format!("card-box-{link}")))
            .w(CARD.width)
            .max_w_full()
            .h(CARD.height)
            .rounded(theme.radius_lg)
            .border_1()
            .border_color(theme.border)
            .bg(theme.background)
            .child(div().flex_none().size(CARD.height - px(2.)).child(media))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .px_2p5()
                    .text_size(TEXT)
                    .child(title)
                    .child(div().line_clamp(2).text_ellipsis().text_xs().line_height(px(15.)).text_color(theme.muted_foreground).child(note)),
            )
            .child(
                div()
                    .flex_none()
                    .self_start()
                    .pt_1()
                    .pr_1()
                    // The card under the button would open its page too.
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        ui::icon_button(SharedString::from(format!("card-drop-{link}")), Variant::Ghost, IconName::Close, tr!("compose.remove", name = name))
                            .size(px(22.))
                            .rounded_full()
                            .on_click(drop),
                    ),
            )
    }

    fn render_offer(&self, link: &str, cx: &mut Context<Composer>) -> AnyElement {
        let (yes, no) = (link.to_string(), link.to_string());
        let theme = cx.theme();
        let offer = ui::button("offer-preview", Variant::Ghost, tr!("compose.offer_preview", name = about::host(link)))
            .icon(Icon::new(AppIcon::Newspaper).text_color(theme.muted_foreground))
            .h(CONTROL - px(2.))
            .px(px(10.))
            .rounded_full()
            .text_xs()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.links.offered = None;
                this.ask_page(yes.clone(), true, cx);
            }));
        let drop =
            ui::icon_button("no-preview", Variant::Ghost, IconName::Close, tr!("compose.no_offer")).size(px(22.)).rounded_full().on_click(cx.listener(move |this, _, _, cx| this.leave_bare(&no, cx)));
        h_flex().h(CONTROL).max_w(px(340.)).pr_1().rounded(CONTROL / 2.).border_1().border_color(theme.border).bg(theme.background).child(offer).child(drop).into_any_element()
    }
}

/// What stands in the place of a picture there is none of.
fn sign(icon: Icon, cx: &App) -> AnyElement {
    let theme = cx.theme();
    h_flex().size_full().justify_center().rounded_l(theme.radius_lg - px(1.)).bg(theme.muted).child(icon.size_5().text_color(theme.muted_foreground)).into_any_element()
}

/// The card of a page, and its picture as a file of the draft.
fn read(engine: &Engine, link: &str) -> Result<Option<(Card, Option<Attached>)>, Error> {
    let Some(about) = about::read(link)? else { return Ok(None) };
    // Without its picture a card still says what the page is.
    let bytes = about.picture.and_then(|address| http::picture(&address, PATIENCE).ok());
    let picture = bytes.and_then(|bytes| small(&bytes, EDGE)).and_then(|small| Some((small.width, small.height, engine.attach_bytes(small.name, &small.bytes).ok()?)));
    let card = Card {
        url: link.to_string(),
        title: about.title,
        text: about.text,
        site: about.site,
        picture: picture.as_ref().map(|(width, height, _)| CardPicture { cid: String::new(), width: *width, height: *height }),
    };
    Ok(Some((card, picture.map(|(.., file)| file))))
}

struct Small {
    name: &'static str,
    bytes: Vec<u8>,
    width: u32,
    height: u32,
}

/// A picture that every mail program draws, no longer than `edge` on its longer side.
fn small(bytes: &[u8], edge: u32) -> Option<Small> {
    let mut reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format().ok()?;
    let format = reader.format()?;
    let mut limits = Limits::default();
    (limits.max_image_width, limits.max_image_height, limits.max_alloc) = (Some(12_000), Some(12_000), Some(256 << 20));
    reader.limits(limits);
    let mut decoder = reader.into_decoder().ok()?;
    let turned = decoder.orientation().ok();
    let (width, height) = decoder.dimensions();
    if width.max(height) <= edge && bytes.len() <= LIGHT && turned.is_none_or(|turned| turned == image::metadata::Orientation::NoTransforms) {
        let name = match format {
            ImageFormat::Jpeg => Some("card.jpg"),
            ImageFormat::Png => Some("card.png"),
            ImageFormat::Gif => Some("card.gif"),
            _ => None,
        };
        if let Some(name) = name {
            return Some(Small { name, bytes: bytes.to_vec(), width, height });
        }
    }
    let mut picture = DynamicImage::from_decoder(decoder).ok()?;
    if let Some(turned) = turned {
        picture.apply_orientation(turned);
    }
    if width.max(height) > edge {
        picture = picture.resize(edge, edge, FilterType::CatmullRom);
    }
    let (width, height) = picture.dimensions();
    let mut made = Vec::new();
    // A JPEG shows nothing through: what does gets the white of paper behind it.
    let paper = |letter: u8, seen: u8| ((u32::from(letter) * u32::from(seen) + 255 * (255 - u32::from(seen)) + 127) / 255) as u8;
    let flat = RgbImage::from_fn(width, height, |x, y| {
        let [red, green, blue, seen] = picture.get_pixel(x, y).0;
        Rgb([paper(red, seen), paper(green, seen), paper(blue, seen)])
    });
    JpegEncoder::new_with_quality(&mut made, 82).encode_image(&flat).ok()?;
    Some(Small { name: "card.jpg", bytes: made, width, height })
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use betterletter_core::{Attached, Card, CardPicture, Draft};
    use image::{ImageFormat, Rgba, RgbaImage};

    use super::{is_public, settle, small};

    #[test]
    fn a_card_goes_with_its_link() {
        let card = |url: &str, cid: &str| Card { url: url.into(), title: url.into(), picture: Some(CardPicture { cid: cid.into(), width: 1, height: 1 }), ..Card::default() };
        let file = |cid: &str| Attached { cid: Some(cid.into()), ..Attached::default() };
        let draft = Draft {
            text: betterletter_core::marks::typed("Zobacz https://a.pl i [to](https://b.pl)"),
            cards: vec![card("https://a.pl", "card-1"), card("https://c.pl", "card-2")],
            bare: vec!["https://b.pl".into(), "https://d.pl".into()],
            files: vec![file("card-1"), file("card-2"), file("card-1.x@y"), file("1")],
            ..Draft::default()
        };
        let left = |plain: bool| {
            let mut draft = Draft { plain, ..draft.clone() };
            settle(&mut draft);
            (draft.cards.len(), draft.bare, draft.files.into_iter().filter_map(|file| file.cid).collect::<Vec<_>>())
        };
        assert_eq!(left(false), (1, vec!["https://b.pl".to_string()], vec!["card-1".to_string(), "card-1.x@y".to_string(), "1".to_string()]));
        assert_eq!(left(true), (0, Vec::new(), vec!["card-1.x@y".to_string(), "1".to_string()]));
    }

    #[test]
    fn only_what_everyone_can_reach_is_asked() {
        assert!(is_public("https://www.example.org/a") && is_public("http://1.1.1.1") && is_public("https://example.org:8443/x"));
        for own in ["http://192.168.1.1/reboot", "http://localhost:3000", "https://nas.local", "https://intranet", "http://[::1]/", "http://10.0.0.7", "https://example."] {
            assert!(!is_public(own), "{own}");
        }
    }

    #[test]
    fn a_picture_leaves_small_and_in_a_form_everyone_knows() {
        let png = |width: u32, height: u32, color: [u8; 4]| {
            let mut bytes = Vec::new();
            RgbaImage::from_pixel(width, height, Rgba(color)).write_to(&mut Cursor::new(&mut bytes), ImageFormat::Png).unwrap();
            bytes
        };
        let kept = small(&png(60, 40, [1, 2, 3, 255]), 100).unwrap();
        assert_eq!((kept.name, kept.width, kept.height, kept.bytes), ("card.png", 60, 40, png(60, 40, [1, 2, 3, 255])));
        // What can be seen through stands on white.
        let made = small(&png(400, 200, [255, 0, 0, 0]), 100).unwrap();
        assert_eq!((made.name, made.width, made.height), ("card.jpg", 100, 50));
        let read = image::load_from_memory(&made.bytes).unwrap().to_rgb8();
        assert!(read.pixels().all(|pixel| pixel.0.iter().all(|part| *part > 250)));
        assert!(small(b"<html>", 100).is_none());
    }
}
