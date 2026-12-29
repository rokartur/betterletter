//! The HTML of a message in a web view: as high as its text, so that the conversation around it scrolls as one piece.
//! Nothing in the page runs and nothing leaves it but a click on a link. The HTML was cleaned (`betterletter_core::html`), the
//! page's own JavaScript is off, and the content policy it comes with stops the network until the user wants pictures.

#[cfg(target_os = "macos")]
mod wheel;

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;
use gpui_webview::WebView;
use betterletter_core::html::Clean;
use betterletter_core::engine::Engine;
use betterletter_core::{AttachmentId, File};
use rust_i18n::t;
use wry::http::{Request, Response};
use wry::{NewWindowResponse, RequestAsyncResponder, WebViewBuilder};

const SCRIPT: &str = include_str!("page.js");
/// Our own address space: the page and the pictures inside the message.
const SCHEME: &str = "betterletter";
/// No message is higher than this; a page that says so is broken or means harm.
const TALLEST: f32 = 200_000.;

pub enum PageEvent {
    /// The page got higher by this much, or lower.
    Grown(Pixels),
    /// A link was clicked.
    Open(String),
    /// The link under the pointer, or none.
    Over(Option<String>),
    /// A key the page has no use for.
    Key(Keystroke),
    /// The user scrolls over the page, which itself has nowhere to scroll.
    Wheel(Point<Pixels>),
}

/// What the script in the page says.
#[derive(serde::Deserialize, Debug, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Said {
    Height { page: u64, height: f32 },
    Over(Option<String>),
    Key { key: String, shift: bool, alt: bool },
}

enum Heard {
    Said(Said),
    Open(String),
    #[cfg(target_os = "macos")]
    Wheel(Point<Pixels>),
    /// WebKit's process for the page ended.
    Died,
}

/// What the page may ask for. The web view asks from a thread of its own.
#[derive(Default)]
struct Served {
    number: u64,
    html: String,
    policy: String,
    /// The pictures inside the message; those already here with their file.
    pictures: HashMap<AttachmentId, (String, Option<PathBuf>)>,
    /// Requests for a picture that is still on its way.
    waiting: HashMap<AttachmentId, Vec<RequestAsyncResponder>>,
}

pub struct HtmlPage {
    /// None where there are no web views, as in tests.
    view: Option<Entity<WebView>>,
    served: Arc<Mutex<Served>>,
    height: Pixels,
    /// The page said how high it is.
    ready: bool,
    dark: bool,
    _listen: Task<()>,
    #[cfg(target_os = "macos")]
    _wheel: Option<wheel::Watch>,
}

impl EventEmitter<PageEvent> for HtmlPage {}

fn lock(served: &Mutex<Served>) -> MutexGuard<'_, Served> {
    served.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl HtmlPage {
    pub fn new(engine: Engine, window: &mut Window, cx: &mut Context<HtmlPage>) -> HtmlPage {
        let served = Arc::new(Mutex::new(Served::default()));
        let (says, heard) = async_channel::unbounded();
        let serves = served.clone();
        let (clicked, opened, died) = (says.clone(), says.clone(), says.clone());
        let builder = WebViewBuilder::new()
            .with_transparent(true)
            .with_incognito(true)
            // Scripts of the page itself; the one below still runs.
            .with_javascript_disabled()
            .with_initialization_script(SCRIPT)
            .with_asynchronous_custom_protocol(SCHEME.into(), move |_, request, responder| answer(&serves, &engine, &request, responder))
            .with_ipc_handler({
                let says = says.clone();
                move |request| {
                    if let Ok(said) = serde_json::from_str(request.body()) {
                        let _ = says.try_send(Heard::Said(said));
                    }
                }
            })
            .with_navigation_handler(move |url| {
                let own = url.starts_with("betterletter://") || url.starts_with("http://betterletter.localhost") || url == "about:blank";
                if !own {
                    let _ = clicked.try_send(Heard::Open(url));
                }
                own
            })
            .with_new_window_req_handler(move |url, _| {
                let _ = opened.try_send(Heard::Open(url));
                NewWindowResponse::Deny
            });
        #[cfg(target_os = "macos")]
        let builder = wry::WebViewBuilderExtDarwin::with_on_web_content_process_terminate_handler(builder, move || drop(died.try_send(Heard::Died)));
        #[cfg(not(target_os = "macos"))]
        drop(died);
        let view = match WebView::build(builder, window, cx) {
            Ok(view) => Some(cx.new(|_| view)),
            Err(error) => {
                if !cfg!(test) {
                    eprintln!("betterletter: no web view: {error}");
                }
                None
            }
        };
        #[cfg(target_os = "macos")]
        let _wheel = view.as_ref().and_then(|view| wheel::watch(view.read(cx).raw(), move |delta| drop(says.try_send(Heard::Wheel(delta)))));
        if let Some(view) = &view {
            PAGES.with_borrow_mut(|pages| pages.push((view.downgrade(), window.window_handle())));
        }
        let listen = cx.spawn(async move |this, cx| {
            while let Ok(heard) = heard.recv().await {
                if this.update(cx, |this: &mut HtmlPage, cx| this.hear(heard, cx)).is_err() {
                    break;
                }
            }
        });
        HtmlPage {
            view,
            served,
            height: px(0.),
            ready: false,
            dark: false,
            _listen: listen,
            #[cfg(target_os = "macos")]
            _wheel,
        }
    }

    /// Whether there is a web view to show HTML in.
    pub fn works(&self) -> bool {
        self.view.is_some()
    }

    pub fn is_ready(&self) -> bool {
        self.ready
    }

    pub fn height(&self) -> Pixels {
        self.height
    }

    /// Where the page was last drawn.
    pub fn bounds(&self, cx: &App) -> Bounds<Pixels> {
        self.view.as_ref().map(|view| view.read(cx).bounds()).unwrap_or_default()
    }

    /// Shows another message. `guess` is how high it was the last time, so that nothing jumps.
    pub fn load(&mut self, clean: &Clean, files: &[File], pictures: bool, guess: Option<Pixels>, cx: &mut Context<HtmlPage>) {
        let look = Look::new(clean, cx);
        self.ready = false;
        self.height = guess.unwrap_or(px(120.));
        self.dark = look.dark;
        let number = {
            let mut served = lock(&self.served);
            for responder in served.waiting.drain().flat_map(|(_, responders)| responders) {
                responder.respond(empty(404));
            }
            served.number += 1;
            served.html = document(served.number, clean, files, &look);
            served.policy = policy(pictures);
            served.pictures = files.iter().filter(|file| file.cid.is_some()).map(|file| (file.id, (file.mime.clone(), file.path.clone()))).collect();
            served.number
        };
        if let Some(view) = &self.view {
            // The page before stays drawn until the new one is there; without this it would show under the new header.
            veil(view.read(cx), true);
            let _ = view.read(cx).set_theme(if self.dark { wry::Theme::Dark } else { wry::Theme::Light });
            view.update(cx, |view, _| view.load_url(&format!("{SCHEME}://localhost/page/{number}")));
        }
        cx.notify();
    }

    /// Gives the page a picture it waits for, or tells it that there will be none.
    pub fn file_here(&self, id: AttachmentId, path: Option<&PathBuf>) {
        let mut served = lock(&self.served);
        let Some((mime, own)) = served.pictures.get_mut(&id) else { return };
        *own = path.cloned();
        let mime = mime.clone();
        for responder in served.waiting.remove(&id).into_iter().flatten() {
            match path {
                Some(path) => send_file(path.clone(), mime.clone(), responder),
                None => responder.respond(empty(404)),
            }
        }
    }

    pub fn print(&self, cx: &App) {
        if let Some(view) = &self.view
            && let Err(error) = view.read(cx).raw().print()
        {
            eprintln!("betterletter: {error}");
        }
    }

    fn hear(&mut self, heard: Heard, cx: &mut Context<HtmlPage>) {
        match heard {
            Heard::Said(Said::Height { page, height }) => {
                if page != lock(&self.served).number || !height.is_finite() {
                    return;
                }
                let height = px(height.clamp(0., TALLEST));
                let grown = height - self.height;
                if !std::mem::replace(&mut self.ready, true)
                    && let Some(view) = &self.view
                {
                    veil(view.read(cx), false);
                }
                self.height = height;
                cx.emit(PageEvent::Grown(grown));
                cx.notify();
            }
            Heard::Said(Said::Over(link)) => cx.emit(PageEvent::Over(link)),
            Heard::Said(Said::Key { key, shift, alt }) => {
                if let Some(keystroke) = keystroke(&key, shift, alt) {
                    cx.emit(PageEvent::Key(keystroke));
                }
            }
            Heard::Open(url) => cx.emit(PageEvent::Open(url)),
            #[cfg(target_os = "macos")]
            Heard::Wheel(delta) => cx.emit(PageEvent::Wheel(delta)),
            Heard::Died => {
                if let Some(view) = &self.view {
                    let _ = view.read(cx).raw().reload();
                }
            }
        }
    }
}

impl Render for HtmlPage {
    fn render(&mut self, _: &mut Window, _: &mut Context<HtmlPage>) -> impl IntoElement {
        div().w_full().h(self.height).children(self.view.clone())
    }
}

/// Makes a page unseen while it keeps its place and size, by which it lays itself out.
fn veil(view: &WebView, on: bool) {
    #[cfg(target_os = "macos")]
    {
        use wry::WebViewExtMacOS as _;
        view.raw().webview().setAlphaValue(if on { 0. } else { 1. });
    }
    #[cfg(not(target_os = "macos"))]
    let _ = (view, on);
}

/// A key as the browser names it, as GPUI does.
fn keystroke(key: &str, shift: bool, alt: bool) -> Option<Keystroke> {
    let name = match key {
        " " => "space".to_string(),
        "Backspace" | "Delete" | "Enter" | "Escape" | "Home" | "End" | "PageUp" | "PageDown" | "Tab" => key.to_ascii_lowercase(),
        "ArrowUp" | "ArrowDown" | "ArrowLeft" | "ArrowRight" => key.trim_start_matches("Arrow").to_ascii_lowercase(),
        key if key.chars().count() == 1 || key.strip_prefix('F').is_some_and(|number| number.parse::<u8>().is_ok()) => key.to_lowercase(),
        _ => return None,
    };
    let mut typed = String::new();
    typed += if shift { "shift-" } else { "" };
    typed += if alt { "alt-" } else { "" };
    Keystroke::parse(&(typed + &name)).ok()
}

// What the page is served.

fn empty(status: u16) -> Response<Cow<'static, [u8]>> {
    Response::builder().status(status).body(Cow::Borrowed(&[][..])).expect("a status and no headers")
}

fn answer(served: &Mutex<Served>, engine: &Engine, request: &Request<Vec<u8>>, responder: RequestAsyncResponder) {
    let path = request.uri().path().trim_start_matches('/');
    let mut served = lock(served);
    match path.split_once('/') {
        Some(("page", number)) if number.parse() == Ok(served.number) => {
            let response = Response::builder()
                .header("Content-Type", "text/html; charset=utf-8")
                .header("Content-Security-Policy", &served.policy)
                .header("Referrer-Policy", "no-referrer")
                .body(Cow::Owned(served.html.clone().into_bytes()));
            responder.respond(response.unwrap_or_else(|_| empty(500)));
        }
        Some(("picture", id)) => {
            let Ok(id) = id.parse::<AttachmentId>() else { return responder.respond(empty(404)) };
            match served.pictures.get(&id) {
                Some((mime, Some(path))) => send_file(path.clone(), mime.clone(), responder),
                Some((_, None)) => {
                    served.waiting.entry(id).or_default().push(responder);
                    if let Err(error) = engine.fetch_file(id) {
                        eprintln!("betterletter: {error}");
                    }
                }
                None => responder.respond(empty(404)),
            }
        }
        _ => responder.respond(empty(404)),
    }
}

fn send_file(path: PathBuf, mime: String, responder: RequestAsyncResponder) {
    std::thread::spawn(move || {
        // Only pictures: whatever else a message calls one is not for the page.
        let response = std::fs::read(path).ok().filter(|_| mime.starts_with("image/")).and_then(|bytes| Response::builder().header("Content-Type", mime).body(Cow::Owned(bytes)).ok());
        responder.respond(response.unwrap_or_else(|| empty(404)));
    });
}

fn policy(pictures: bool) -> String {
    let network = if pictures { " https: http:" } else { "" };
    format!("default-src 'none'; style-src 'unsafe-inline'; img-src {SCHEME}: data:{network}; font-src data:{network}; base-uri 'none'; form-action 'none'; frame-ancestors 'none'")
}

/// How the page around a message looks.
struct Look {
    /// The page is dark, as the app is.
    dark: bool,
    /// The message is made for a white page and gets one, though the app is dark.
    paper: bool,
    text: String,
    muted: String,
    border: String,
    fill: String,
    link: String,
}

impl Look {
    fn new(clean: &Clean, cx: &App) -> Look {
        let theme = cx.theme();
        let css = |color: Hsla| {
            let Rgba { r, g, b, a } = color.into();
            let part = |value: f32| (value.clamp(0., 1.) * 255.).round() as u8;
            format!("rgba({}, {}, {}, {a:.3})", part(r), part(g), part(b))
        };
        let paper = theme.is_dark() && clean.styled && !clean.dark;
        let dark = theme.is_dark() && !paper;
        if paper {
            let (text, muted, border, fill, link) = ("#111", "#666", "#ddd", "#eee", "#0b57d0");
            return Look { dark, paper, text: text.into(), muted: muted.into(), border: border.into(), fill: fill.into(), link: link.into() };
        }
        Look { dark, paper, text: css(theme.foreground), muted: css(theme.muted_foreground), border: css(theme.border), fill: css(theme.muted), link: css(theme.link) }
    }
}

fn document(number: u64, clean: &Clean, files: &[File], look: &Look) -> String {
    let Look { dark, paper, text, muted, border, fill, link } = look;
    let scheme = if *dark { "dark" } else { "light" };
    let paper = if *paper { "background: #fff; border-radius: 8px; padding: 16px;" } else { "" };
    // A message with a look of its own keeps the defaults it counts on; a plain one is set as the app sets text.
    let plain = if clean.styled {
        String::new()
    } else {
        format!(
            "body {{ line-height: 1.5; }} img {{ max-width: 100%; height: auto; }} table {{ max-width: 100%; }} p {{ margin: 0 0 1em; }} p:last-child {{ margin-bottom: 0; }} \
             blockquote {{ margin: 0.5em 0; padding-left: 12px; border-left: 2px solid {border}; color: {muted}; }} pre, code {{ font: 12.5px ui-monospace, Menlo, monospace; }} pre {{ white-space: pre-wrap; }}"
        )
    };
    format!(
        "<!doctype html><html data-page=\"{number}\" data-quoted=\"{quoted}\"><head><meta charset=\"utf-8\"><meta name=\"referrer\" content=\"no-referrer\"><style>\
         :root {{ color-scheme: {scheme}; }} html {{ background: transparent; overflow-y: hidden; }} \
         body {{ margin: 0; font: 14px -apple-system, system-ui, 'Segoe UI', sans-serif; color: {text}; overflow-wrap: break-word; }} \
         #betterletter {{ display: flow-root; box-sizing: border-box; {paper} }} a {{ color: {link}; }} {plain} \
         .betterletter-fold {{ margin: 8px 0 2px; }} .betterletter-fold > summary {{ display: inline-block; list-style: none; padding: 0 8px; border-radius: 6px; background: {fill}; color: {muted}; font: 11px/18px -apple-system, system-ui, sans-serif; letter-spacing: 1px; cursor: default; user-select: none; -webkit-user-select: none; }} \
         .betterletter-fold > summary::-webkit-details-marker {{ display: none; }} .betterletter-fold[open] > summary {{ margin-bottom: 8px; }}\
         </style></head><body><div id=\"betterletter\">{body}</div></body></html>",
        quoted = betterletter_core::html::escape(&t!("reader.quoted")),
        body = with_pictures(&clean.html, files),
    )
}

/// Points `cid:` addresses, which name the pictures inside the message, at our own.
fn with_pictures<'a>(html: &'a str, files: &[File]) -> Cow<'a, str> {
    if !html.contains("cid:") {
        return Cow::Borrowed(html);
    }
    let mut result = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(at) = rest.find("cid:") {
        // Only where an address starts, not in the text.
        let starts = rest[..at].ends_with(['"', '\'', '(']);
        let name = &rest[at + 4..];
        let end = name.find(['"', '\'', ')', '<', '>']).unwrap_or(name.len());
        let wanted = percent_encoding::percent_decode_str(&name[..end]).decode_utf8_lossy().replace("&amp;", "&");
        let file = files.iter().find(|file| file.cid.as_deref() == Some(wanted.trim()));
        match file.filter(|_| starts) {
            Some(file) => {
                result += &rest[..at];
                result += &format!("{SCHEME}://localhost/picture/{}", file.id);
                rest = &name[end..];
            }
            None => {
                result += &rest[..at + 4];
                rest = name;
            }
        }
    }
    result += rest;
    Cow::Owned(result)
}

// A native page stays on screen where it was last placed once its element leaves the frame: a message folded, another
// conversation, a page of the app drawn over it. As in ade's browser, each page shows only if the last frame drew it.

thread_local! {
    static PAGES: RefCell<Vec<(WeakEntity<WebView>, AnyWindowHandle)>> = const { RefCell::new(Vec::new()) };
    /// Windows whose sweep is already scheduled.
    static DUE: RefCell<Vec<AnyWindowHandle>> = const { RefCell::new(Vec::new()) };
}

/// Hides the pages of `window` that its next frame does not draw. Costs nothing in a window without pages.
pub fn sweep_soon(window: &Window) {
    let handle = window.window_handle();
    let has_pages = PAGES.with_borrow(|pages| pages.iter().any(|(_, of)| *of == handle));
    if !has_pages || DUE.with_borrow(|due| due.contains(&handle)) {
        return;
    }
    DUE.with_borrow_mut(|due| due.push(handle));
    window.on_next_frame(move |window, cx| {
        DUE.with_borrow_mut(|due| due.retain(|of| *of != handle));
        sweep(window, cx);
    });
}

fn sweep(window: &mut Window, cx: &mut App) {
    let handle = window.window_handle();
    let pages: Vec<Entity<WebView>> = PAGES.with_borrow_mut(|pages| {
        pages.retain(|(page, _)| page.upgrade().is_some());
        pages.iter().filter(|(_, of)| *of == handle).filter_map(|(page, _)| page.upgrade()).collect()
    });
    for page in pages {
        let drawn = page.read(cx).focus_handle(cx).is_rendered(window);
        if drawn != page.read(cx).visible() {
            // Notified, so a page shown again is placed by its next prepaint.
            page.update(cx, |page, cx| {
                let _ = page.set_visible(drawn);
                cx.notify();
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::Keystroke;
    use betterletter_core::File;

    use super::{Said, keystroke, policy, with_pictures};

    #[test]
    fn the_policy_lets_pictures_from_the_network_in_only_when_asked() {
        assert!(!policy(false).contains("http"));
        assert!(policy(true).contains("img-src betterletter: data: https: http:"));
        assert!(policy(true).starts_with("default-src 'none'") && !policy(true).contains("script-src"));
    }

    #[test]
    fn pictures_inside_the_message_get_our_address() {
        let files = [File { id: 7, cid: Some("logo@x".into()), ..File::default() }];
        let html = r#"<img src="cid:logo%40x"><p>cid:logo@x</p><td background='cid:none@x'><a style="background:url(cid:logo@x)">"#;
        assert_eq!(with_pictures(html, &files), r#"<img src="betterletter://localhost/picture/7"><p>cid:logo@x</p><td background='cid:none@x'><a style="background:url(betterletter://localhost/picture/7)">"#);
    }

    #[test]
    fn the_script_is_understood() {
        let said = |text: &str| serde_json::from_str::<Said>(text).unwrap();
        assert_eq!(said(r#"{"height":{"page":3,"height":120}}"#), Said::Height { page: 3, height: 120. });
        assert_eq!(said(r#"{"over":null}"#), Said::Over(None));
        assert_eq!(said(r#"{"key":{"key":"j","shift":false,"alt":false}}"#), Said::Key { key: "j".into(), shift: false, alt: false });
    }

    #[test]
    fn keys_of_the_page_are_the_apps_keys() {
        assert_eq!(keystroke("ArrowDown", false, false), Some(Keystroke::parse("down").unwrap()));
        assert_eq!(keystroke("3", true, false), Some(Keystroke::parse("shift-3").unwrap()));
        assert_eq!(keystroke(" ", false, false), Some(Keystroke::parse("space").unwrap()));
        assert_eq!(keystroke("Unidentified", false, false), None);
    }
}
