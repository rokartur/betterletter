//! Messages shown in their own design: which of them have a web view, how high it is, and what it asks of the reader.

use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use betterletter_core::MessageId;
use betterletter_core::page::Page;
use gpui_kit::base::{ElementExt as _, TextSelection};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::menu::ContextMenuExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::find::Spot;
use super::{COLUMN, Entry, Pieces, Reader, Text};
use crate::pictures::{self, Picture, Pictures};
use crate::settings::Settings;
use crate::ui;
use crate::ui::find::marker;
use crate::ui::page::{Fit, Looks, Said, View};

/// What someone wrote, or what they quoted under it.
type Part = (MessageId, bool);

/// More web views at once take more memory than they are worth; the messages past them are shown as text.
const MOST: usize = 12;
/// Those kept for the next conversation, so that it opens without waiting for new ones.
const SPARE: usize = 2;
/// A page wider than its room is made smaller to fit, down to this; one wider still scrolls sideways.
const SMALLEST: f32 = 0.5;
/// How high a page is taken to be until it says so.
const GUESS: Pixels = px(320.);

struct Sheet {
    id: u64,
    view: View,
    page: Arc<Page>,
    looks: Looks,
    /// In its own pixels; None until it is laid out.
    height: Option<f32>,
    /// The width it cannot do without, when it is more than it had.
    need: f32,
    /// When its height came: it is covered until then.
    came: Option<Instant>,
    /// Pictures it asked for that are still on their way.
    waits: Vec<(u64, SharedString)>,
    /// The words chosen in it.
    words: SharedString,
    bounds: Rc<Cell<Bounds<Pixels>>>,
    /// The words marked in it, the place at hand, and whether it was asked where that is.
    sought: SharedString,
    at: Option<usize>,
    asked: bool,
    _ears: Task<()>,
}

#[derive(Default)]
pub(super) struct Sheets {
    here: HashMap<Part, Sheet>,
    spare: Vec<Sheet>,
    /// How high pages were when they were last here, so that nothing jumps when they come back.
    heights: HashMap<Part, Pixels>,
    /// How often the process that draws a page went away with it.
    deaths: HashMap<Part, usize>,
    count: u64,
    /// There are no web views here.
    none: bool,
}

impl Sheets {
    /// Whether one is not laid out yet.
    pub fn are_coming(&self) -> bool {
        self.here.values().any(|sheet| sheet.height.is_none())
    }

    fn by_id(&mut self, id: u64) -> Option<(Part, &mut Sheet)> {
        self.here.iter_mut().find(|(_, sheet)| sheet.id == id).map(|(part, sheet)| (*part, sheet))
    }

    fn answer(&mut self, id: u64, number: u64, picture: Option<Vec<u8>>) {
        if let Some((_, sheet)) = self.by_id(id) {
            sheet.view.answer(number, picture);
        }
    }
}

impl Sheet {
    /// How large it is drawn.
    fn scale(&self, zoom: f32) -> f32 {
        let width = f32::from(self.bounds.get().size.width);
        if self.need > 0. && width > 0. { zoom * (width / self.need).clamp(SMALLEST, 1.) } else { zoom }
    }

    fn show(&mut self, page: Arc<Page>, looks: Looks, cx: &mut App) {
        self.view.show(&page, &looks, cx);
        (self.page, self.looks, self.need) = (page, looks, 0.);
        self.waits.clear();
        (self.words, self.sought, self.at) = (SharedString::default(), SharedString::default(), None);
    }
}

/// The page of a part of a message, if it has one.
fn page_of(entry: &Entry, quote: bool) -> Option<&Arc<Page>> {
    let Text::Here(shown) = &entry.text else { return None };
    if quote { shown.quote_page.as_ref() } else { shown.own_page.as_ref() }
}

impl Reader {
    /// Gives every open message with a design a web view, and takes those back that nothing needs. Before they are drawn.
    pub(super) fn place_sheets(&mut self, window: &mut Window, cx: &mut Context<Reader>) {
        if self.sheets.none {
            return;
        }
        let entries = || self.entries.iter().chain(self.gone.iter().map(|gone| &gone.entry));
        let has = |part: &Part| entries().any(|entry| entry.message.id == part.0 && page_of(entry, part.1).is_some());
        let left: Vec<Part> = self.sheets.here.keys().filter(|part| !has(part)).copied().collect();
        let shown = !self.is_hidden(cx) && !self.writing;
        let parts = |entry: &Entry| [(false, entry.open), (true, entry.open && entry.quoted)].into_iter().filter(|(_, open)| *open).map(|(quote, _)| quote).collect::<Vec<_>>();
        let mut wanted: Vec<(Part, Arc<Page>)> = Vec::new();
        for entry in self.entries.iter().filter(|_| shown) {
            for quote in parts(entry) {
                let part = (entry.message.id, quote);
                // A page that takes its process down twice is not given a third.
                let dead = self.sheets.deaths.get(&part).is_some_and(|deaths| *deaths > 1);
                wanted.extend(page_of(entry, quote).filter(|_| !dead).map(|page| (part, page.clone())));
            }
        }
        for part in left {
            self.put_away_sheet(part);
        }
        let looks = Looks { dark: cx.theme().is_dark(), card: cx.theme().background, marks: [marker(true, cx), marker(false, cx)] };
        for (part, page) in &wanted {
            if !self.sheets.here.contains_key(part) && !self.new_sheet(*part, &wanted, page, &looks, window, cx) {
                continue;
            }
            let sheet = self.sheets.here.get_mut(part).expect("just put there");
            // Read again, a message mostly has the same page.
            if !Arc::ptr_eq(&sheet.page, page) && sheet.page == *page {
                sheet.page = page.clone();
            }
            if !Arc::ptr_eq(&sheet.page, page) || sheet.looks != looks {
                sheet.show(page.clone(), looks.clone(), cx);
            }
        }
        let zoom = cx.global::<Settings>().zoom;
        let words = self.finder.read(cx).words(cx);
        for ((message, quote), sheet) in &mut self.sheets.here {
            let scale = sheet.scale(zoom);
            let wide = sheet.need * scale > f32::from(sheet.bounds.get().size.width) + 1.;
            sheet.view.set_zoom(scale, wide);
            let found = self.hits.in_part(*message, *quote);
            let sought = if found.is_some() { words.clone() } else { SharedString::default() };
            if sheet.sought != sought && sheet.height.is_some() {
                sheet.view.find(&sought);
                (sheet.sought, sheet.at) = (sought, None);
            }
            let at = found.flatten().filter(|_| sheet.height.is_some());
            if sheet.at != at {
                // Past the last place there is nothing to mark.
                sheet.view.mark(at.unwrap_or(usize::MAX >> 12));
                sheet.at = at;
            }
            let seeks = at.filter(|_| self.hits.seeks());
            if let Some(at) = seeks.filter(|_| !sheet.asked) {
                sheet.view.seek(at);
            }
            sheet.asked = seeks.is_some();
        }
        self.bring_pictures(cx);
    }

    /// Puts a web view in this place; false when there is none to be had.
    fn new_sheet(&mut self, part: Part, wanted: &[(Part, Arc<Page>)], page: &Arc<Page>, looks: &Looks, window: &mut Window, cx: &mut Context<Reader>) -> bool {
        if self.sheets.here.len() >= MOST {
            // One in a message that is folded away can do without.
            let Some(idle) = self.sheets.here.keys().find(|part| !wanted.iter().any(|(own, _)| own == *part)).copied() else { return false };
            self.put_away_sheet(idle);
        }
        if let Some(mut sheet) = self.sheets.spare.pop() {
            sheet.show(page.clone(), looks.clone(), cx);
            self.sheets.here.insert(part, sheet);
            return true;
        }
        let width = self.room.min(COLUMN) - px(34.);
        let Some((view, ears)) = View::new(width, window, cx) else {
            self.sheets.none = true;
            return false;
        };
        self.sheets.count += 1;
        let id = self.sheets.count;
        let hears = cx.spawn_in(window, async move |this, cx| {
            while let Ok(said) = ears.recv().await {
                if this.update_in(cx, |this, window, cx| this.hear_sheet(id, said, window, cx)).is_err() {
                    return;
                }
            }
            // There is nobody to draw it.
            let _ = this.update_in(cx, |this, window, cx| this.hear_sheet(id, Said::Died, window, cx));
        });
        let mut sheet = Sheet {
            id,
            view,
            page: page.clone(),
            looks: looks.clone(),
            height: None,
            need: 0.,
            came: None,
            waits: Vec::new(),
            words: SharedString::default(),
            bounds: Rc::default(),
            sought: SharedString::default(),
            at: None,
            asked: false,
            _ears: hears,
        };
        sheet.show(page.clone(), looks.clone(), cx);
        self.sheets.here.insert(part, sheet);
        true
    }

    fn put_away_sheet(&mut self, part: Part) {
        let Some(mut sheet) = self.sheets.here.remove(&part) else { return };
        if self.sheets.spare.len() >= SPARE {
            return;
        }
        (sheet.height, sheet.came, sheet.words) = (None, None, SharedString::default());
        sheet.waits.clear();
        self.sheets.spare.push(sheet);
    }

    fn hear_sheet(&mut self, id: u64, said: Said, window: &mut Window, cx: &mut Context<Reader>) {
        if matches!(said, Said::Died) {
            self.sheets.spare.retain(|sheet| sheet.id != id);
        }
        let Some((part, sheet)) = self.sheets.by_id(id) else { return };
        let number = sheet.view.number();
        match said {
            Said::Size { load, height, need } if load == number => {
                sheet.height = Some(height);
                if need > 0. {
                    sheet.need = need;
                }
                sheet.came.get_or_insert_with(|| cx.background_executor().now());
                let tall = px(height * sheet.scale(cx.global::<Settings>().zoom));
                self.sheets.heights.insert(part, tall);
            }
            Said::Link { load, address } if load == number => self.over = address,
            Said::Words { load, words } if load == number => {
                sheet.words = words;
                if sheet.words.is_empty() {
                    return;
                }
                // Words are chosen in one place at a time.
                TextSelection::clear(window, cx);
                for sheet in self.sheets.here.values_mut().filter(|sheet| sheet.id != id && !sheet.words.is_empty()) {
                    sheet.words = SharedString::default();
                    sheet.view.unselect();
                }
                return;
            }
            Said::Found { load, bottom } if load == number => {
                let bottom = sheet.bounds.get().top() + px(bottom * sheet.scale(cx.global::<Settings>().zoom));
                self.bring(bottom, cx);
            }
            Said::Wants(picture, address) => {
                sheet.waits.push((picture, address.into()));
                self.bring_pictures(cx);
                return;
            }
            Said::Scrolled(by) => {
                let to = (self.scroll.offset().y + by.y).clamp(-self.scroll.max_offset().y, px(0.));
                (self.hold, self.glide) = (None, None);
                self.scroll.set_offset(point(self.scroll.offset().x, to));
            }
            Said::Clicked(address) => return self.follow(&address, window, cx),
            Said::Died => {
                *self.sheets.deaths.entry(part).or_default() += 1;
                self.sheets.here.remove(&part);
            }
            #[cfg(target_os = "linux")]
            Said::Drawn => {}
            // News of the page that was here before.
            _ => return,
        }
        cx.notify();
    }

    /// Hands the pages those of their pictures that are here by now.
    fn bring_pictures(&mut self, cx: &mut Context<Reader>) {
        let mut ready = Vec::new();
        for ((message, _), sheet) in self.sheets.here.iter_mut().filter(|(_, sheet)| !sheet.waits.is_empty()) {
            let Some(entry) = self.entries.iter().find(|entry| entry.message.id == *message) else { continue };
            let allowed = matches!(&entry.text, Text::Here(shown) if shown.pictures);
            sheet.waits.retain(|(number, address)| {
                let path = if let Some(cid) = address.strip_prefix("cid:") {
                    match entry.files.iter().find(|file| file.cid.as_deref() == Some(cid)) {
                        Some(file) if file.path.is_none() => return true,
                        file => file.and_then(|file| file.path.clone()),
                    }
                } else if allowed && pictures::is_from_network(address) {
                    match Pictures::of(cx).update(cx, |known, cx| known.want(address, cx)) {
                        Picture::Here(path) => Some(path),
                        Picture::Failed => None,
                        Picture::Coming => return true,
                    }
                } else {
                    None
                };
                ready.push((sheet.id, *number, path));
                false
            });
        }
        for (id, number, path) in ready {
            let Some(path) = path else {
                self.sheets.answer(id, number, None);
                continue;
            };
            let read = cx.background_spawn(async move { std::fs::read(path).ok() });
            cx.spawn(async move |this, cx| {
                let bytes = read.await;
                let _ = this.update(cx, |this, _| this.sheets.answer(id, number, bytes));
            })
            .detach();
        }
    }

    /// The words the user chose, in the app's own text or in a page.
    pub(super) fn selected(&self, window: &mut Window, cx: &mut App) -> String {
        let own = TextSelection::selected_text(window, cx);
        if !own.is_empty() {
            return own;
        }
        self.sheets.here.values().map(|sheet| &sheet.words).find(|words| !words.is_empty()).map(|words| words.to_string()).unwrap_or_default()
    }

    /// A part of a message in its own design; None when it is to be drawn as text.
    pub(super) fn render_sheet(&self, entry: &Entry, quote: bool, pieces: &Pieces, window: &mut Window, cx: &mut Context<Reader>) -> Option<AnyElement> {
        let id = entry.message.id;
        let sheet = self.sheets.here.get(&(id, quote))?;
        let zoom = cx.global::<Settings>().zoom;
        let height = match sheet.height {
            Some(height) => px((height * sheet.scale(zoom)).ceil()),
            None => self.sheets.heights.get(&(id, quote)).copied().unwrap_or(GUESS),
        };
        let apart = sheet.looks.fit(&sheet.page) == Fit::Sheet;
        let seen = sheet.came.map_or(0., |came| ui::motion::come(came, cx.theme().motion_tokens().duration_fast, window, cx));
        let cover = (seen < 1.).then(|| div().absolute().inset_0().bg(cx.theme().background.opacity(1. - seen)));
        let (menu, reader) = (self.message_menu(entry, cx), cx.weak_entity());
        // The web view takes the whole mouse but for a press that something over it keeps.
        let pressed = div().id(SharedString::from(format!("sheet-{id}-{quote}"))).absolute().inset_0().context_menu(move |own, window, cx| Reader::pointed_menu(own, id, &menu, &reader, window, cx));
        let (bounds, drawn, count) = (sheet.bounds.clone(), self.hits.drawn(), pieces.len());
        let page = div()
            .relative()
            .w_full()
            .h(height)
            .when(apart, |this| this.rounded(cx.theme().radius).overflow_hidden())
            .on_prepaint(move |place, window, _| {
                drawn.borrow_mut().extend((0..count).map(|piece| (Spot { message: id, quote, piece }, place)));
                // How large it is drawn follows from its width.
                if bounds.replace(place).size.width != place.size.width {
                    window.request_animation_frame();
                }
            })
            .child(sheet.view.element())
            .child(pressed)
            .children(cover);
        Some(div().w_full().when(apart, |this| this.px_4().pb_4()).child(page).into_any_element())
    }
}
