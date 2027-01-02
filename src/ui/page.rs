//! A message in its own design inside the conversation: a web view with nothing to run and no way to the network. The app
//! brings its pictures, follows its links and scrolls it along with everything around it.

use betterletter_core::page::Page;
use gpui_kit::{Hsla, Pixels, Point, SharedString};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
use linux as system;

pub use system::View;

/// What a page looks like for the theme there is.
#[derive(Clone, PartialEq)]
pub struct Looks {
    pub dark: bool,
    /// The colour of the card it stands in.
    pub card: Hsla,
    /// The colours of a found place and of the words there: of the one at hand, and of the others.
    pub marks: [(Hsla, Hsla); 2],
}

/// How a page gets along with a dark theme.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Fit {
    /// The theme is light, or the page is made for both.
    AsItIs,
    /// It has colours behind its text, so it keeps the white sheet it was made for.
    Sheet,
    /// It is text on nothing: that turns light.
    Turned,
}

impl Looks {
    pub fn fit(&self, page: &Page) -> Fit {
        match self.dark {
            true if page.dark => Fit::AsItIs,
            true if page.ground => Fit::Sheet,
            true => Fit::Turned,
            false => Fit::AsItIs,
        }
    }
}

/// What a page tells the app.
#[cfg_attr(not(any(target_os = "macos", target_os = "linux")), expect(dead_code, reason = "there are no pages here to say it"))]
pub enum Said {
    /// How high it is, and how wide it has to be when that is more than it has; in its own pixels.
    Size {
        load: u32,
        height: f32,
        need: f32,
    },
    /// The link under the pointer.
    Link {
        load: u32,
        address: Option<SharedString>,
    },
    /// The words that are chosen in it.
    Words {
        load: u32,
        words: SharedString,
    },
    /// Where the place it was asked for is.
    Found {
        load: u32,
        bottom: f32,
    },
    /// It needs a picture: the number to answer to, and the address.
    Wants(u64, String),
    #[cfg_attr(target_os = "linux", expect(dead_code, reason = "the wheel turns over the window itself here"))]
    Scrolled(Point<Pixels>),
    Clicked(String),
    /// The process that draws it is gone.
    Died,
    /// It looks different.
    #[cfg(target_os = "linux")]
    Drawn,
}

/// What `page.js` says, as it writes it.
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn heard(text: &str) -> Option<Said> {
    #[derive(serde::Deserialize)]
    struct Heard {
        load: u32,
        #[serde(flatten)]
        what: What,
    }

    #[derive(serde::Deserialize)]
    #[serde(tag = "kind", rename_all = "lowercase")]
    enum What {
        Size { height: f32, need: f32 },
        Link { address: Option<String> },
        Words { words: String },
        Found { bottom: f32 },
    }

    let Heard { load, what } = serde_json::from_str(text).ok()?;
    Some(match what {
        What::Size { height, need } => Said::Size { load, height, need },
        What::Link { address } => Said::Link { load, address: address.map(Into::into) },
        What::Words { words } => Said::Words { load, words: words.into() },
        What::Found { bottom } => Said::Found { load, bottom },
    })
}

/// The whole document. `load` comes back in everything its script says.
#[cfg(any(test, target_os = "macos", target_os = "linux"))]
fn document(page: &Page, looks: &Looks, load: u32) -> String {
    use gpui_kit::component::Colorize as _;
    let fit = looks.fit(page);
    let card = if fit == Fit::Sheet { "#ffffff".to_string() } else { looks.card.to_hex() };
    let scheme = if looks.dark && fit == Fit::AsItIs { "dark" } else { "light" };
    let [(at, on_at), (found, on_found)] = looks.marks.map(|(mark, words)| (mark.to_hex(), words.to_hex()));
    // Turning the pictures twice gives them their own colours back.
    let turned = match fit {
        Fit::Turned => format!(
            ":root:root{{background:{card}!important}} body{{filter:invert(1) hue-rotate(180deg)}} img{{filter:invert(1) hue-rotate(180deg)}} body,body *{{background-color:transparent!important}}"
        ),
        _ => String::new(),
    };
    let above = if fit == Fit::Sheet { 16 } else { 4 };
    format!(
        "{doctype}<html data-load=\"{load}\" data-card=\"{card}\"><head><meta charset=\"utf-8\">\
         <meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; img-src data: {scheme_of_pictures}:; style-src 'unsafe-inline'\">\
         <meta http-equiv=\"x-dns-prefetch-control\" content=\"off\"><style>\
         :root{{color-scheme:{scheme};font:14px -apple-system,\"Helvetica Neue\",Arial,sans-serif;padding:{above}px 16px 16px;overflow-wrap:break-word}}\
         body{{margin:0}} pre{{white-space:pre-wrap}} img:not([width]):not([style*=width]){{max-width:100%;height:auto}}</style>\
         <style>{css}</style><style>\
         :root:root{{height:1px!important;min-height:0!important;overflow-x:auto!important;overflow-y:hidden!important}}\
         body{{height:auto!important;min-height:0!important}} betterletter-all{{display:flow-root!important}} {turned}\
         ::highlight(betterletter-found){{background-color:{found};color:{on_found}}} ::highlight(betterletter-at){{background-color:{at};color:{on_at}}}\
         </style></head>{body}</html>",
        doctype = page.doctype,
        scheme_of_pictures = betterletter_core::page::PICTURE,
        css = page.css,
        body = page.body,
    )
}

#[cfg(target_os = "macos")]
mod system {
    use std::cell::{Cell, RefCell};
    use std::ffi::c_void;
    use std::ptr::NonNull;

    use async_channel::{Receiver, Sender};
    use betterletter_core::page::{PICTURE, Page, picture_address};
    use block2::DynBlock;
    use gpui_kit::{App, NativeView, Pixels, Window, point, px};
    use objc2::rc::{Retained, Weak};
    use objc2::runtime::{NSObjectProtocol, ProtocolObject};
    use objc2::{AnyThread as _, DefinedClass as _, MainThreadMarker, MainThreadOnly, Message as _, define_class, msg_send, sel};
    use objc2_app_kit::{NSAppearance, NSAppearanceCustomization as _, NSAppearanceNameAqua, NSAppearanceNameDarkAqua, NSEvent, NSMenu};
    use objc2_foundation::{NSData, NSError, NSObject, NSPoint, NSRect, NSSize, NSString, NSURLResponse};
    use objc2_web_kit::{
        WKContentWorld, WKNavigationAction, WKNavigationActionPolicy, WKNavigationDelegate, WKNavigationType, WKScriptMessage, WKScriptMessageHandler, WKURLSchemeHandler, WKURLSchemeTask,
        WKUserContentController, WKUserScript, WKUserScriptInjectionTime, WKWebView, WKWebViewConfiguration, WKWebsiteDataStore,
    };

    use super::{Fit, Looks, Said, document, heard};

    /// A step of a mouse wheel without exact deltas, in pixels, as GPUI has it for the rest of the window.
    const LINE: f64 = 20.;

    thread_local! {
        /// The last page made. Another beside it shares its process, which costs less memory and is there at once.
        static LAST: RefCell<Weak<WKWebView>> = RefCell::default();
    }

    struct Mouth {
        tell: Sender<Said>,
        /// It is wider than its room and scrolls sideways by itself.
        wide: Cell<bool>,
    }

    define_class!(
        // SAFETY: WKWebView asks nothing of its subclasses that these methods break, and this one has no `Drop`.
        #[unsafe(super(WKWebView))]
        #[thread_kind = MainThreadOnly]
        #[ivars = Mouth]
        struct Sheet;

        impl Sheet {
            #[unsafe(method(scrollWheel:))]
            fn scrolled(&self, event: &NSEvent) {
                let (x, y) = (event.scrollingDeltaX(), event.scrollingDeltaY());
                if self.ivars().wide.get() && x.abs() > y.abs() {
                    // SAFETY: the method of the superclass, with its own argument.
                    return unsafe { msg_send![super(self), scrollWheel: event] };
                }
                let line = if event.hasPreciseScrollingDeltas() { 1. } else { LINE };
                let _ = self.ivars().tell.try_send(Said::Scrolled(point(px((x * line) as f32), px((y * line) as f32))));
            }

            // Its own menu offers to load the page again and to open links in windows there are not.
            #[unsafe(method(willOpenMenu:withEvent:))]
            fn opens_menu(&self, menu: &NSMenu, _: &NSEvent) {
                menu.removeAllItems();
            }
        }
    );

    /// A picture WebKit asked for.
    type Wanted = Retained<ProtocolObject<dyn WKURLSchemeTask>>;

    struct Hands {
        tell: Sender<Said>,
        /// Pictures the page still waits for. WebKit throws when one it took back is answered.
        tasks: RefCell<Vec<(u64, Wanted)>>,
        count: Cell<u64>,
    }

    define_class!(
        // SAFETY: NSObject has no rules for its subclasses, and this one has no `Drop`.
        #[unsafe(super(NSObject))]
        #[thread_kind = MainThreadOnly]
        #[ivars = Hands]
        struct Helper;

        // SAFETY: the protocol asks for nothing.
        unsafe impl NSObjectProtocol for Helper {}

        // SAFETY: the methods have the types the protocol gives them.
        unsafe impl WKNavigationDelegate for Helper {
            #[unsafe(method(webView:decidePolicyForNavigationAction:decisionHandler:))]
            fn decide(&self, _: &WKWebView, action: &WKNavigationAction, decide: &DynBlock<dyn Fn(WKNavigationActionPolicy)>) {
                // SAFETY: plain getters.
                let (kind, address) = unsafe { (action.navigationType(), action.request().URL().and_then(|url| url.absoluteString()).map(|url| url.to_string()).unwrap_or_default()) };
                // The app itself loads its text as `about:blank`; a file dropped on the page would come here too.
                let own = kind == WKNavigationType::Other && address.starts_with("about:");
                if kind == WKNavigationType::LinkActivated {
                    self.tell(Said::Clicked(address));
                }
                decide.call((if own { WKNavigationActionPolicy::Allow } else { WKNavigationActionPolicy::Cancel },));
            }

            #[unsafe(method(webViewWebContentProcessDidTerminate:))]
            fn died(&self, _: &WKWebView) {
                self.tell(Said::Died);
            }
        }

        // SAFETY: as above.
        unsafe impl WKScriptMessageHandler for Helper {
            #[unsafe(method(userContentController:didReceiveScriptMessage:))]
            fn hears(&self, _: &WKUserContentController, message: &WKScriptMessage) {
                // SAFETY: a plain getter.
                let Ok(text) = unsafe { message.body() }.downcast::<NSString>() else { return };
                if let Some(said) = heard(&text.to_string()) {
                    self.tell(said);
                }
            }
        }

        // SAFETY: as above.
        unsafe impl WKURLSchemeHandler for Helper {
            #[unsafe(method(webView:startURLSchemeTask:))]
            fn starts(&self, _: &WKWebView, task: &ProtocolObject<dyn WKURLSchemeTask>) {
                let own = self.ivars();
                let number = own.count.get() + 1;
                own.count.set(number);
                own.tasks.borrow_mut().push((number, task.retain()));
                // SAFETY: a plain getter.
                let address = unsafe { task.request() }.URL().and_then(|url| url.absoluteString()).and_then(|url| picture_address(&url.to_string()));
                self.tell(Said::Wants(number, address.unwrap_or_default()));
            }

            #[unsafe(method(webView:stopURLSchemeTask:))]
            fn stops(&self, _: &WKWebView, task: &ProtocolObject<dyn WKURLSchemeTask>) {
                self.ivars().tasks.borrow_mut().retain(|(_, own)| !std::ptr::eq(&**own, task));
            }
        }
    );

    impl Helper {
        fn tell(&self, said: Said) {
            let _ = self.ivars().tell.try_send(said);
        }
    }

    /// A web view that shows one page after another.
    pub struct View {
        sheet: Retained<Sheet>,
        helper: Retained<Helper>,
        native: NativeView,
        main: MainThreadMarker,
        load: u32,
        zoom: f32,
    }

    impl View {
        /// None where there are no web views, as in tests.
        #[expect(deprecated, reason = "a pool no longer does anything, but macOS 26 still compares them")]
        pub fn new(width: Pixels, window: &mut Window, cx: &mut App) -> Option<(View, Receiver<Said>)> {
            let main = MainThreadMarker::new()?;
            let (tell, told) = async_channel::unbounded();
            let helper = Helper::alloc(main).set_ivars(Hands { tell: tell.clone(), tasks: RefCell::default(), count: Cell::new(0) });
            // SAFETY: NSObject's `init` takes nothing.
            let helper: Retained<Helper> = unsafe { msg_send![super(helper), init] };
            // SAFETY: made and used on the main thread. The private switches are asked for before they are used, and take
            // what they are given here: a view and a BOOL.
            let sheet = unsafe {
                let configuration = WKWebViewConfiguration::new(main);
                configuration.setWebsiteDataStore(&WKWebsiteDataStore::nonPersistentDataStore(main));
                // The page's own scripts stay off; the app's runs in a world the page cannot reach.
                configuration.defaultWebpagePreferences().setAllowsContentJavaScript(false);
                configuration.setURLSchemeHandler_forURLScheme(Some(ProtocolObject::from_ref(&*helper)), &NSString::from_str(PICTURE));
                let world = WKContentWorld::defaultClientWorld(main);
                let script = WKUserScript::initWithSource_injectionTime_forMainFrameOnly_inContentWorld(
                    WKUserScript::alloc(main),
                    &NSString::from_str(include_str!("page.js")),
                    WKUserScriptInjectionTime::AtDocumentEnd,
                    true,
                    &world,
                );
                let controller = configuration.userContentController();
                controller.addUserScript(&script);
                controller.addScriptMessageHandler_contentWorld_name(ProtocolObject::from_ref(&*helper), &world, &NSString::from_str("page"));
                if configuration.respondsToSelector(sel!(_setRelatedWebView:))
                    && let Some(last) = LAST.with_borrow(Weak::load)
                {
                    // WebKit throws when each has its own.
                    let own = last.configuration();
                    configuration.setWebsiteDataStore(&own.websiteDataStore());
                    configuration.setProcessPool(&own.processPool());
                    let _: () = msg_send![&configuration, _setRelatedWebView: &*last];
                }
                let frame = NSRect::new(NSPoint::new(0., 0.), NSSize::new(f64::from(width), 100.));
                let sheet = Sheet::alloc(main).set_ivars(Mouth { tell, wide: Cell::new(false) });
                let sheet: Retained<Sheet> = msg_send![super(sheet), initWithFrame: frame, configuration: &*configuration];
                sheet.setNavigationDelegate(Some(ProtocolObject::from_ref(&*helper)));
                // A deep press would open the link's page in a bubble, and tell its owner.
                sheet.setAllowsLinkPreview(false);
                // What is dropped on a message is for the app.
                sheet.unregisterDraggedTypes();
                // A long page paints only the part in sight, not all of itself.
                if sheet.respondsToSelector(sel!(_setClipsToVisibleRect:)) {
                    let _: () = msg_send![&sheet, _setClipsToVisibleRect: true];
                }
                sheet
            };
            LAST.set(Weak::from_retained(&Retained::into_super(sheet.clone())));
            // SAFETY: the view was just made and stands in no window; `sheet` keeps it for as long as `native` lives.
            let native = unsafe { NativeView::new(NonNull::from(&*sheet).cast::<c_void>(), window, cx) }.ok()?;
            Some((View { sheet, helper, native, main, load: 0, zoom: 1. }, told))
        }

        /// The view as an element that fills its place.
        pub fn element(&self) -> NativeView {
            self.native.clone()
        }

        /// The number of the page it shows, to tell its news from those of the one before.
        pub fn number(&self) -> u32 {
            self.load
        }

        pub fn show(&mut self, page: &Page, looks: &Looks, cx: &mut App) {
            self.load += 1;
            self.helper.ivars().tasks.borrow_mut().clear();
            let fit = looks.fit(page);
            self.native.set_background(if fit == Fit::Sheet { gpui_kit::white() } else { looks.card }, cx);
            // SAFETY: plain setters, on the main thread; the names of the appearances are constants of AppKit.
            unsafe {
                let name = if looks.dark && fit == Fit::AsItIs { NSAppearanceNameDarkAqua } else { NSAppearanceNameAqua };
                self.sheet.setAppearance(NSAppearance::appearanceNamed(name).as_deref());
                self.sheet.loadHTMLString_baseURL(&NSString::from_str(&document(page, looks, self.load)), None);
            }
        }

        /// How large it draws, and whether it is still wider than its room then.
        pub fn set_zoom(&mut self, zoom: f32, wide: bool) {
            self.sheet.ivars().wide.set(wide);
            if self.zoom != zoom {
                self.zoom = zoom;
                // SAFETY: a plain setter.
                unsafe { self.sheet.setPageZoom(f64::from(zoom)) };
            }
        }

        /// Marks these words wherever they stand.
        pub fn find(&self, words: &str) {
            self.run(&format!("find({})", serde_json::Value::from(words)));
        }

        /// Marks one of the places as the one at hand.
        pub fn mark(&self, number: usize) {
            self.run(&format!("at({number})"));
        }

        /// Asks where one of the places is.
        pub fn seek(&self, number: usize) {
            self.run(&format!("seek({number})"));
        }

        pub fn unselect(&self) {
            self.run("unselect()");
        }

        fn run(&self, call: &str) {
            // SAFETY: nothing comes back, and the world is the one the script lives in.
            unsafe {
                let world = WKContentWorld::defaultClientWorld(self.main);
                self.sheet.evaluateJavaScript_inFrame_inContentWorld_completionHandler(&NSString::from_str(&format!("globalThis.betterletter?.{call}; null")), None, &world, None);
            }
        }

        /// Gives the page a picture it asked for, or says that there is none.
        pub fn answer(&self, number: u64, picture: Option<Vec<u8>>) {
            let mut tasks = self.helper.ivars().tasks.borrow_mut();
            let Some(at) = tasks.iter().position(|(own, _)| *own == number) else { return };
            let (_, task) = tasks.remove(at);
            // WebKit may take back other pictures while it hears of this one.
            drop(tasks);
            // SAFETY: the task was not taken back, and each hears its end once, on the main thread.
            unsafe {
                let Some((address, bytes)) = task.request().URL().zip(picture) else {
                    return task.didFailWithError(&NSError::new(-1, &NSString::from_str("betterletter")));
                };
                // WebKit tells the kinds of pictures apart by itself, but for the one that is text.
                let text = bytes.trim_ascii_start().starts_with(b"<");
                let kind = NSString::from_str(if text { "image/svg+xml" } else { "image/png" });
                let response = NSURLResponse::initWithURL_MIMEType_expectedContentLength_textEncodingName(NSURLResponse::alloc(), &address, Some(&kind), bytes.len() as isize, None);
                task.didReceiveResponse(&response);
                task.didReceiveData(&NSData::from_vec(bytes));
                task.didFinish();
            }
        }
    }

    impl Drop for View {
        fn drop(&mut self) {
            self.helper.ivars().tasks.borrow_mut().clear();
            // SAFETY: a plain call on the main thread, where the view was made and is kept.
            unsafe { self.sheet.stopLoading() };
        }
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
mod system {
    use async_channel::Receiver;
    use betterletter_core::page::Page;
    use gpui_kit::{App, Empty, Pixels, Window};

    use super::{Looks, Said};

    /// There is none here: every message is shown as text and pictures.
    pub enum View {}

    impl View {
        pub fn new(_: Pixels, _: &mut Window, _: &mut App) -> Option<(View, Receiver<Said>)> {
            None
        }

        pub fn element(&self) -> Empty {
            match *self {}
        }

        pub fn number(&self) -> u32 {
            match *self {}
        }

        pub fn show(&mut self, _: &Page, _: &Looks, _: &mut App) {
            match *self {}
        }

        pub fn set_zoom(&mut self, _: f32, _: bool) {
            match *self {}
        }

        pub fn find(&self, _: &str) {
            match *self {}
        }

        pub fn mark(&self, _: usize) {
            match *self {}
        }

        pub fn seek(&self, _: usize) {
            match *self {}
        }

        pub fn unselect(&self) {
            match *self {}
        }

        pub fn answer(&self, _: u64, _: Option<Vec<u8>>) {
            match *self {}
        }
    }
}

#[cfg(test)]
mod tests {
    use betterletter_core::page::Page;
    use gpui_kit::{black, white};

    use super::{Fit, Looks, document};

    fn looks(dark: bool) -> Looks {
        Looks { dark, card: if dark { black() } else { white() }, marks: [(white(), black()); 2] }
    }

    #[test]
    fn a_page_may_run_nothing_and_ask_the_network_for_nothing() {
        let page = Page { doctype: "<!DOCTYPE html>", css: "p{color:red}".into(), body: "<body><betterletter-all>Hi</betterletter-all></body>".into(), ..Page::default() };
        let html = document(&page, &looks(false), 7);
        assert!(html.starts_with("<!DOCTYPE html><html data-load=\"7\""), "{html}");
        assert!(html.contains("default-src 'none'; img-src data: betterletter-picture:; style-src 'unsafe-inline'"), "{html}");
        assert!(html.find("Content-Security-Policy").unwrap() < html.find("p{color:red}").unwrap(), "{html}");
        assert!(!html.contains("invert"));
    }

    #[test]
    fn a_dark_theme_turns_only_text_on_nothing() {
        let page = |ground, dark| Page { ground, dark, ..Page::default() };
        assert_eq!(looks(true).fit(&page(false, false)), Fit::Turned);
        assert_eq!(looks(true).fit(&page(true, false)), Fit::Sheet);
        assert_eq!(looks(true).fit(&page(true, true)), Fit::AsItIs);
        assert_eq!(looks(false).fit(&page(false, false)), Fit::AsItIs);
        assert!(document(&page(false, false), &looks(true), 1).contains("invert(1)"));
        assert!(document(&page(true, false), &looks(true), 1).contains("data-card=\"#ffffff\""));
    }
}
