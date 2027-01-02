//! No window of Wayland takes a web view of another toolkit in, so WebKitGTK draws the page where nobody sees it, on the
//! thread of GTK, and the app paints what came out. The pointer goes the other way.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use async_channel::{Receiver, Sender};
use betterletter_core::page::{PICTURE, Page, picture_address};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::{
    App, Bounds, ContentMask, Corners, CursorStyle, DispatchPhase, Hitbox, HitboxBehavior, Hsla, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, RenderImage, Rgba,
    ScrollEvent, Styled as _, Window, canvas, fill, point, px, size,
};
use gtk::prelude::*;
use gtk::{cairo, gdk, gio, glib};
use serde::Deserialize;
use webkit2gtk::{HardwareAccelerationPolicy, URISchemeRequest, UserContentInjectedFrames, UserContentManager, UserScript, UserScriptInjectionTime, WebContext, WebView};
use webkit2gtk::{SettingsExt as _, URISchemeRequestExt as _, UserContentManagerExt as _, WebContextExt as _, WebViewExt as _};

use super::{Fit, Looks, Said, document, heard};
use crate::webkit::{PATIENCE, keep_on_page, on_gtk, wear};

/// The scripts of the app run in here, where the page cannot reach them.
const WORLD: &str = "betterletter";
/// The page is painted in strips this high, so that a change costs only the strip it is in.
const STRIP: i32 = 1024;
/// A page of more pixels is shown as text: at four bytes each, several copies of it are around.
const LARGEST: f32 = 24e6;
/// Cairo draws nothing higher.
const HIGHEST: f32 = 32_000.;
/// How soon a page that changes is painted again.
const SOON: Duration = Duration::from_millis(8);
/// A step of a mouse wheel, in pixels, as GPUI has it for the rest of the window.
const LINE: Pixels = px(20.);

/// The room of a page and how large it draws, in pixels of the screen.
#[derive(Clone, Copy, PartialEq)]
struct Place {
    width: f32,
    height: f32,
    zoom: f32,
}

/// What the pointer did, in pixels of the page.
#[derive(Clone, Copy)]
enum Touch {
    Move(f32, f32, bool),
    Press(f32, f32, usize),
    Lift(f32, f32),
    Leave,
    Slide(f32),
}

#[derive(Clone, Copy, Default, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Over {
    #[default]
    None,
    Text,
    Link,
}

#[derive(Deserialize)]
struct Answer {
    cursor: Over,
    follow: Option<String>,
}

/// What the two threads leave for each other. Neither holds it for longer than it takes to look.
#[derive(Default)]
struct Shared {
    strips: Vec<Arc<RenderImage>>,
    /// Strips that were painted and are no more.
    old: Vec<Arc<RenderImage>>,
    /// The strips were not painted yet; no others are made until then.
    fresh: bool,
    /// Room that GTK does not know of yet.
    place: Option<Place>,
    /// What the page has yet to hear of the pointer, and whether it is asked already.
    touches: VecDeque<Touch>,
    asked: bool,
    over: Over,
}

type Both = Arc<Mutex<Shared>>;

fn look(shared: &Both) -> MutexGuard<'_, Shared> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Where the pointer is for a page: whether it is over it, and whether it was pressed there.
#[derive(Default)]
struct Hand {
    over: Cell<bool>,
    held: Cell<bool>,
}

/// A web view that shows one page after another.
pub struct View {
    id: u64,
    load: u32,
    zoom: f32,
    wide: bool,
    ground: Hsla,
    apart: bool,
    shared: Both,
    placed: Rc<Cell<Option<Place>>>,
    hand: Rc<Hand>,
}

impl View {
    /// None where there are no web views, as in tests.
    pub fn new(width: Pixels, window: &mut Window, cx: &mut App) -> Option<(View, Receiver<Said>)> {
        if cfg!(any(test, feature = "driver")) {
            return None;
        }
        static COUNT: AtomicU64 = AtomicU64::new(0);
        let id = COUNT.fetch_add(1, Relaxed);
        // Its end closes when there is no GTK to hold the other.
        let (tell, told) = async_channel::unbounded();
        let shared = Both::default();
        let scale = window.scale_factor();
        let place = Place { width: f32::from(width) * scale, height: 100., zoom: scale };
        wear(cx);
        let both = shared.clone();
        on_gtk(move || Sheet::open(id, place, both, tell));
        Some((View { id, load: 0, zoom: 1., wide: false, ground: gpui_kit::white(), apart: false, shared, placed: Rc::default(), hand: Rc::default() }, told))
    }

    /// The view as an element that fills its place.
    pub fn element(&self) -> impl IntoElement + use<> {
        let (id, zoom, wide, ground, apart) = (self.id, self.zoom, self.wide, self.ground, self.apart);
        let (shared, placed, hand) = (self.shared.clone(), self.placed.clone(), self.hand.clone());
        canvas(
            |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |bounds, hitbox, window, cx| {
                let scale = window.scale_factor();
                let place = Place {
                    width: (f32::from(bounds.size.width) * scale).round().max(1.),
                    height: (f32::from(bounds.size.height) * scale).ceil().clamp(1., HIGHEST),
                    zoom: zoom * scale,
                };
                if placed.replace(Some(place)) != Some(place) && look(&shared).place.replace(place).is_none() {
                    on_gtk(move || fit(id));
                }
                let corners = if apart { Corners::all(cx.theme().radius) } else { Corners::default() };
                paint(id, &shared, bounds, corners, ground, window);
                let cursor = match look(&shared).over {
                    Over::None => CursorStyle::Arrow,
                    Over::Text => CursorStyle::IBeam,
                    Over::Link => CursorStyle::PointingHand,
                };
                window.set_cursor_style(cursor, &hitbox);
                listen(id, shared, hand, bounds, hitbox, zoom, wide, window);
            },
        )
        .size_full()
    }

    /// The number of the page it shows, to tell its news from those of the one before.
    pub fn number(&self) -> u32 {
        self.load
    }

    pub fn show(&mut self, page: &Page, looks: &Looks, cx: &mut App) {
        self.load += 1;
        let fit = looks.fit(page);
        self.apart = fit == Fit::Sheet;
        self.ground = if self.apart { gpui_kit::white() } else { looks.card };
        {
            let mut shared = look(&self.shared);
            let strips = std::mem::take(&mut shared.strips);
            shared.old.extend(strips);
            shared.touches.clear();
            (shared.fresh, shared.over) = (false, Over::None);
        }
        let html = document(&dressed(page, looks.dark && fit == Fit::AsItIs, cx.theme().selection), looks, self.load);
        let (id, load, Rgba { r, g, b, .. }) = (self.id, self.load, self.ground.into());
        on_gtk(move || {
            let Some((view, tasks)) = with(id, |sheet| {
                (sheet.load, sheet.sized) = (load, false);
                (sheet.view.clone(), std::mem::take(&mut sheet.tasks))
            }) else {
                return;
            };
            for (_, task) in tasks {
                refuse(&task);
            }
            // Pixels one can see through would let the page before it shine through.
            view.set_background_color(&gdk::RGBA::new(r.into(), g.into(), b.into(), 1.));
            view.load_html(&html, None);
            glib::timeout_add_local_once(PATIENCE, move || {
                if with(id, |sheet| sheet.load == load && !sheet.sized) == Some(true) {
                    die(id);
                }
            });
        });
    }

    /// How large it draws, and whether it is still wider than its room then.
    pub fn set_zoom(&mut self, zoom: f32, wide: bool) {
        (self.zoom, self.wide) = (zoom, wide);
    }

    /// Marks these words wherever they stand.
    pub fn find(&self, words: &str) {
        self.run(format!("find({})", serde_json::Value::from(words)));
    }

    /// Marks one of the places as the one at hand.
    pub fn mark(&self, number: usize) {
        self.run(format!("at({number})"));
    }

    /// Asks where one of the places is.
    pub fn seek(&self, number: usize) {
        self.run(format!("seek({number})"));
    }

    pub fn unselect(&self) {
        self.run("unselect()".into());
    }

    fn run(&self, call: String) {
        let id = self.id;
        on_gtk(move || {
            if let Some(view) = with(id, |sheet| sheet.view.clone()) {
                view.run_javascript_in_world(&format!("globalThis.betterletter?.{call}; null"), WORLD, gio::Cancellable::NONE, |_| {});
            }
        });
    }

    /// Gives the page a picture it asked for, or says that there is none.
    pub fn answer(&self, number: u64, picture: Option<Vec<u8>>) {
        let id = self.id;
        on_gtk(move || {
            let task = with(id, |sheet| sheet.tasks.iter().position(|(own, _)| *own == number).map(|at| sheet.tasks.remove(at).1)).flatten();
            let Some(task) = task else { return };
            let Some(bytes) = picture else { return refuse(&task) };
            // WebKit tells the kinds of pictures apart by itself, but for the one that is text.
            let kind = if bytes.trim_ascii_start().starts_with(b"<") { "image/svg+xml" } else { "image/png" };
            let length = bytes.len() as i64;
            task.finish(&gio::MemoryInputStream::from_bytes(&glib::Bytes::from_owned(bytes)), length, Some(kind));
        });
    }
}

impl Drop for View {
    fn drop(&mut self) {
        let id = self.id;
        on_gtk(move || {
            let Some(sheet) = SHEETS.with_borrow_mut(|sheets| sheets.remove(&id)) else { return };
            for (_, task) in &sheet.tasks {
                refuse(task);
            }
            // SAFETY: GTK keeps every window until this; nothing else here holds on to this one.
            unsafe { sheet.window.destroy() };
        });
    }
}

fn paint(id: u64, shared: &Both, bounds: Bounds<Pixels>, corners: Corners<Pixels>, ground: Hsla, window: &mut Window) {
    window.paint_quad(fill(bounds, ground).corner_radii(corners));
    let seen = window.content_mask().bounds.intersect(&bounds);
    let mut shared = look(shared);
    for old in std::mem::take(&mut shared.old) {
        let _ = window.drop_image(old);
    }
    if seen.size.width <= px(0.) || seen.size.height <= px(0.) {
        return;
    }
    let (scale, last) = (window.scale_factor(), shared.strips.len().saturating_sub(1));
    let mut top = bounds.top();
    // What GTK drew for another room is cut off, not squeezed into this one.
    window.with_content_mask(Some(ContentMask { bounds }), |window| {
        for (at, strip) in shared.strips.iter().enumerate() {
            let whole = strip.size(0);
            let place = Bounds::new(point(bounds.left(), top), size(px(whole.width.0 as f32 / scale), px(whole.height.0 as f32 / scale)));
            top = place.bottom();
            if place.intersects(&seen) {
                let (none, all) = (px(0.), corners);
                let corners = Corners {
                    top_left: if at == 0 { all.top_left } else { none },
                    top_right: if at == 0 { all.top_right } else { none },
                    bottom_left: if at == last { all.bottom_left } else { none },
                    bottom_right: if at == last { all.bottom_right } else { none },
                };
                let _ = window.paint_image(place, place, corners, strip.clone(), 0, false);
            }
        }
    });
    if std::mem::take(&mut shared.fresh) {
        on_gtk(move || draw_soon(id));
    }
}

#[expect(clippy::too_many_arguments, reason = "all of it goes into the listeners")]
fn listen(id: u64, shared: Both, hand: Rc<Hand>, bounds: Bounds<Pixels>, hitbox: Hitbox, zoom: f32, wide: bool, window: &mut Window) {
    let on_page = move |at: Point<Pixels>| (f32::from(at.x - bounds.left()) / zoom, f32::from(at.y - bounds.top()) / zoom);
    window.on_mouse_event({
        let (shared, hand, hitbox) = (shared.clone(), hand.clone(), hitbox.clone());
        move |event: &MouseMoveEvent, phase, window, _| {
            if phase != DispatchPhase::Bubble {
                return;
            }
            // A button let go outside the window is not heard of.
            let held = hand.held.get() && event.dragging();
            hand.held.set(held);
            let over = hitbox.is_hovered(window);
            let was = hand.over.replace(over);
            let (x, y) = on_page(event.position);
            if held || over {
                touch(id, &shared, Touch::Move(x, y, held));
            } else if was {
                touch(id, &shared, Touch::Leave);
            }
        }
    });
    window.on_mouse_event({
        let (shared, hand, hitbox) = (shared.clone(), hand.clone(), hitbox.clone());
        move |event: &MouseDownEvent, phase, window, _| {
            if phase == DispatchPhase::Bubble && event.button == MouseButton::Left && hitbox.is_hovered(window) {
                hand.held.set(true);
                let (x, y) = on_page(event.position);
                touch(id, &shared, Touch::Press(x, y, event.click_count));
            }
        }
    });
    window.on_mouse_event({
        let shared = shared.clone();
        move |event: &MouseUpEvent, phase, _, _| {
            if phase == DispatchPhase::Bubble && event.button == MouseButton::Left && hand.held.replace(false) {
                let (x, y) = on_page(event.position);
                touch(id, &shared, Touch::Lift(x, y));
            }
        }
    });
    if wide {
        window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
            let by = event.delta.pixel_delta(LINE);
            if phase == DispatchPhase::Bubble && by.x.abs() > by.y.abs() && hitbox.should_handle_scroll(window) {
                touch(id, &shared, Touch::Slide(f32::from(by.x) / zoom));
                cx.stop_propagation();
            }
        });
    }
}

/// Tells the page what the pointer did, one thing after the other. A pointer on its way has only the place it is at now.
fn touch(id: u64, shared: &Both, touch: Touch) {
    let mut shared = look(shared);
    match (shared.touches.back_mut(), touch) {
        (Some(last @ Touch::Move(..)), Touch::Move(..)) => *last = touch,
        (Some(Touch::Slide(all)), Touch::Slide(by)) => *all += by,
        _ => shared.touches.push_back(touch),
    }
    if !std::mem::replace(&mut shared.asked, true) {
        on_gtk(move || ask(id));
    }
}

/// The page with the color of chosen words, and with its looks for the dark where it stands in the dark.
fn dressed(page: &Page, night: bool, selection: Hsla) -> Page {
    let Rgba { r, g, b, a } = selection.into();
    let css = if night { by_night(&page.css) } else { page.css.clone() };
    Page { css: format!("::selection{{background-color:rgba({:.0},{:.0},{:.0},{a})}}{css}", r * 255., g * 255., b * 255.), ..page.clone() }
}

/// CSS for a page that stands in the dark. GTK has one answer for all pages, and that is for those on white paper.
fn by_night(css: &str) -> String {
    let mut parts = css.split("prefers-color-scheme");
    let mut all = parts.next().unwrap_or_default().to_string();
    for part in parts {
        let value = part.trim_start().strip_prefix(':').map(str::trim_start);
        match value.and_then(|value| value.strip_prefix("dark").map(|rest| ("min-width:0px", rest)).or_else(|| value.strip_prefix("light").map(|rest| ("max-width:0px", rest)))) {
            Some((known, rest)) => all += &format!("{known}{rest}"),
            None => all += &format!("prefers-color-scheme{part}"),
        }
    }
    all
}

/// A page on the thread of GTK.
struct Sheet {
    window: gtk::OffscreenWindow,
    view: WebView,
    load: u32,
    /// It said how high it is, so what it draws is worth painting.
    sized: bool,
    dead: bool,
    place: Place,
    /// Pictures it still waits for.
    tasks: Vec<(u64, URISchemeRequest)>,
    count: u64,
    /// It changed since it was painted; whether it is about to be painted again, and how long to wait before that.
    changed: bool,
    drawing: bool,
    pause: Duration,
    shared: Both,
    tell: Sender<Said>,
}

thread_local! {
    static SHEETS: RefCell<HashMap<u64, Sheet>> = RefCell::default();
}

/// What `look` does may not call GTK, which could come back here for the same sheets.
fn with<T>(id: u64, look: impl FnOnce(&mut Sheet) -> T) -> Option<T> {
    SHEETS.with_borrow_mut(|sheets| sheets.get_mut(&id).map(look))
}

impl Sheet {
    fn open(id: u64, place: Place, shared: Both, tell: Sender<Said>) {
        thread_local!(static CONTEXT: WebContext = {
            let context = WebContext::new_ephemeral();
            context.set_sandbox_enabled(true);
            context.register_uri_scheme(PICTURE, wanted);
            context
        });
        let ears = UserContentManager::new();
        for script in [include_str!("../page.js"), include_str!("linux.js")] {
            ears.add_script(&UserScript::for_world(script, UserContentInjectedFrames::TopFrame, UserScriptInjectionTime::End, WORLD, &[], &[]));
        }
        ears.connect_script_message_received(Some("page"), move |_, said| {
            if let Some(said) = said.js_value().and_then(|said| heard(&said.to_string())) {
                hear(id, said);
            }
        });
        ears.register_script_message_handler_in_world("page", WORLD);
        // Pages share a process, which costs less memory, and the next one is there at once.
        let last = SHEETS.with_borrow(|sheets| sheets.values().find(|sheet| !sheet.dead).map(|sheet| sheet.view.clone()));
        let builder = WebView::builder().user_content_manager(&ears);
        let view = match last {
            Some(last) => builder.related_view(&last).build(),
            None => CONTEXT.with(|context| builder.web_context(context).build()),
        };
        if let Some(settings) = webkit2gtk::WebViewExt::settings(&view) {
            // The page's own scripts stay off; the app's still run.
            settings.set_enable_javascript_markup(false);
            // What the graphics card draws cannot be read back from here.
            settings.set_hardware_acceleration_policy(HardwareAccelerationPolicy::Never);
        }
        keep_on_page(&view, None);
        view.connect_web_process_terminated(move |_, _| die(id));
        let window = gtk::OffscreenWindow::new();
        window.add(&view);
        resize(&view, place);
        window.connect_damage_event(move |_, _| {
            draw_soon_if_changed(id);
            false
        });
        let sheet = Sheet {
            window: window.clone(),
            view,
            load: 0,
            sized: false,
            dead: false,
            place,
            tasks: Vec::new(),
            count: 0,
            changed: false,
            drawing: false,
            pause: SOON,
            shared,
            tell,
        };
        SHEETS.with_borrow_mut(|sheets| sheets.insert(id, sheet));
        window.show_all();
    }
}

fn resize(view: &WebView, place: Place) {
    // GTK counts in its own pixels where the screen has a scale it knows of.
    let own = view.scale_factor().max(1) as f32;
    view.set_zoom_level(f64::from(place.zoom / own));
    view.set_size_request((place.width / own).ceil() as i32, (place.height / own).ceil() as i32);
}

fn fit(id: u64) {
    let found = with(id, |sheet| {
        let place = look(&sheet.shared).place.take()?;
        sheet.place = place;
        Some((sheet.view.clone(), place))
    });
    if let Some((view, place)) = found.flatten() {
        resize(&view, place);
    }
}

fn die(id: u64) {
    with(id, |sheet| {
        sheet.dead = true;
        let _ = sheet.tell.try_send(Said::Died);
    });
}

fn hear(id: u64, said: Said) {
    let mut large = false;
    with(id, |sheet| {
        if let Said::Size { load, height, .. } = said
            && load == sheet.load
        {
            let height = height * sheet.place.zoom;
            large = height > HIGHEST || height * sheet.place.width > LARGEST;
            (sheet.sized, sheet.changed) = (true, true);
        }
        if !large {
            let _ = sheet.tell.try_send(said);
        }
    });
    if large { die(id) } else { draw_soon(id) }
}

/// A picture WebKit asks for.
fn wanted(task: &URISchemeRequest) {
    let address = task.uri().and_then(|address| picture_address(&address)).unwrap_or_default();
    let view = task.web_view();
    let known = SHEETS.with_borrow_mut(|sheets| {
        let sheet = sheets.values_mut().find(|sheet| Some(&sheet.view) == view.as_ref())?;
        sheet.count += 1;
        sheet.tasks.push((sheet.count, task.clone()));
        let _ = sheet.tell.try_send(Said::Wants(sheet.count, address));
        Some(())
    });
    if known.is_none() {
        refuse(task);
    }
}

fn refuse(task: &URISchemeRequest) {
    task.finish_error(&mut glib::Error::new(gio::IOErrorEnum::NotFound, "betterletter"));
}

/// Lets the page hear the next thing the pointer did, until there is none.
fn ask(id: u64) {
    let next = with(id, |sheet| {
        let mut shared = look(&sheet.shared);
        let next = shared.touches.pop_front();
        shared.asked = next.is_some();
        next.map(|touch| (sheet.view.clone(), sheet.load, touch))
    });
    let Some((view, load, touch)) = next.flatten() else { return };
    let call = match touch {
        Touch::Move(x, y, held) => format!("move({x},{y},{held})"),
        Touch::Press(x, y, count) => format!("press({x},{y},{count})"),
        Touch::Lift(x, y) => format!("lift({x},{y})"),
        Touch::Leave => "leave()".into(),
        Touch::Slide(by) => format!("slide({by})"),
    };
    view.run_javascript_in_world(&format!("globalThis.betterletter?.{call}"), WORLD, gio::Cancellable::NONE, move |answer| {
        let answer = answer.ok().and_then(|answer| answer.js_value()).and_then(|answer| serde_json::from_str::<Answer>(&answer.to_string()).ok());
        with(id, |sheet| {
            let Some(Answer { cursor, follow }) = answer.filter(|_| sheet.load == load) else { return };
            if std::mem::replace(&mut look(&sheet.shared).over, cursor) != cursor {
                let _ = sheet.tell.try_send(Said::Drawn);
            }
            if let Some(address) = follow {
                let _ = sheet.tell.try_send(Said::Clicked(address));
            }
        });
        ask(id);
    });
}

fn draw_soon_if_changed(id: u64) {
    with(id, |sheet| sheet.changed = true);
    draw_soon(id);
}

fn draw_soon(id: u64) {
    let pause = with(id, |sheet| {
        let waits = !sheet.changed || !sheet.sized || sheet.drawing || look(&sheet.shared).fresh;
        sheet.drawing |= !waits;
        (!waits).then_some(sheet.pause)
    });
    if let Some(pause) = pause.flatten() {
        glib::timeout_add_local_once(pause, move || draw(id));
    }
}

/// Copies what WebKit drew into strips for the app. Those that look as before stay.
fn draw(id: u64) {
    let found = with(id, |sheet| {
        (sheet.drawing, sheet.changed) = (false, false);
        (sheet.window.clone(), sheet.load, look(&sheet.shared).strips.clone())
    });
    let Some((window, load, before)) = found else { return };
    let start = Instant::now();
    let Some(strips) = window.surface().and_then(|surface| strips(&window, &surface, &before).ok()) else { return };
    with(id, |sheet| {
        // A moving picture on a high page takes a quarter of this thread at most.
        sheet.pause = (start.elapsed() * 3).max(SOON);
        let mut shared = look(&sheet.shared);
        let same = strips.len() == before.len() && strips.iter().zip(&before).all(|(new, old)| Arc::ptr_eq(new, old));
        if same || sheet.load != load || !sheet.sized {
            return;
        }
        let gone = before.into_iter().filter(|old| !strips.iter().any(|new| Arc::ptr_eq(new, old)));
        shared.old.extend(gone);
        (shared.strips, shared.fresh) = (strips, true);
        let _ = sheet.tell.try_send(Said::Drawn);
    });
}

fn strips(window: &gtk::OffscreenWindow, surface: &cairo::Surface, before: &[Arc<RenderImage>]) -> Result<Vec<Arc<RenderImage>>, cairo::Error> {
    let own = window.scale_factor().max(1);
    let (width, height) = (window.allocated_width() * own, window.allocated_height() * own);
    let mut strips = Vec::new();
    for top in (0..height).step_by(STRIP as usize) {
        let mut strip = cairo::ImageSurface::create(cairo::Format::ARgb32, width, STRIP.min(height - top))?;
        strip.set_device_scale(own.into(), own.into());
        let pen = cairo::Context::new(&strip)?;
        pen.set_source_surface(surface, 0., -f64::from(top) / f64::from(own))?;
        pen.paint()?;
        drop(pen);
        let (width, height) = (strip.width() as u32, strip.height() as u32);
        let Ok(bytes) = strip.data() else { continue };
        // Rows of four bytes a pixel have no gaps between them, and theirs is the order GPUI wants.
        match before.get(strips.len()).filter(|old| old.size(0).width.0 as u32 == width && old.as_bytes(0) == Some(&*bytes)) {
            Some(old) => strips.push(old.clone()),
            None => strips.extend(image::RgbaImage::from_raw(width, height, bytes.to_vec()).map(|picture| Arc::new(RenderImage::new(vec![image::Frame::new(picture)])))),
        }
    }
    Ok(strips)
}

#[cfg(test)]
mod tests {
    use betterletter_core::html;
    use betterletter_core::page::pages;
    use gpui_kit::{black, white};

    use super::{Looks, by_night, document, dressed};

    #[test]
    fn the_styles_of_a_mail_cannot_end_their_element() {
        let mail = r#"<style>p{content:"</head><a href='file:///etc/passwd'>x</a>"}</style><p style="background:#eee">Hi</p>"#;
        let page = pages(mail, &html::clean(mail), false, false).own.unwrap();
        let looks = Looks { dark: false, card: white(), marks: [(white(), black()); 2] };
        let html = document(&dressed(&page, false, black()), &looks, 1);
        let (before, _) = html.split_once("<a href='file:").expect("the styles are kept as they are");
        assert!(before.rfind("<style>") > before.rfind("</style>"), "{html}");
        assert!(before.contains("::selection{"), "{html}");
    }

    #[test]
    fn the_dark_looks_of_a_page_are_its_looks_in_the_dark() {
        let css = "@media (prefers-color-scheme: dark){a{color:red}} @media (prefers-color-scheme:light) {b{color:red}} @media screen{i{color:red}}";
        assert_eq!(by_night(css), "@media (min-width:0px){a{color:red}} @media (max-width:0px) {b{color:red}} @media screen{i{color:red}}");
        assert_eq!(by_night("@media (prefers-color-scheme){}"), "@media (prefers-color-scheme){}");
    }
}
