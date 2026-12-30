//! Messages as they leave the app on paper, as a PDF or as a text document: each with its head over it, in the looks its
//! writer gave it.

use std::path::Path;

use base64::Engine as _;
use betterletter_core::engine::Engine;
use betterletter_core::{Error, File, Message, MessageId, Reason, html};
use gpui_kit::{App, Task, Window};

use crate::files;
use crate::ui::reader::head_lines;

pub struct Paper {
    /// A page of its own, which loads nothing but the pictures it may.
    pub html: String,
    pub text: String,
    /// Some of its pictures are in the network.
    pub remote: bool,
}

impl Paper {
    /// Reads the messages off the store; `pictures` lets their pictures come from the network.
    pub fn of(engine: &Engine, messages: &[MessageId], pictures: bool) -> Result<Paper, Error> {
        let store = engine.store();
        let (mut sheets, mut texts, mut remote) = (Vec::new(), Vec::new(), false);
        for id in messages {
            let (Some(message), Some(body)) = (store.message(*id)?, store.body(*id)?) else {
                // One that stays closed says why; the others are on their way.
                let closed = store.opened(*id).and_then(|opened| opened.failure);
                return Err(closed.unwrap_or(Error::Refused(Reason::NotHere.into())));
            };
            let files = store.files(*id)?;
            let inside = match &body.html {
                Some(html) => {
                    let clean = html::clean(html);
                    remote |= clean.remote;
                    clean.html
                }
                None => html::from_text(&body.text),
            };
            let text = if body.text.trim().is_empty() { body.html.as_deref().map(html::to_text).unwrap_or_default() } else { body.text };
            sheets.push(sheet(&message, &embed(inside, &files), &files));
            texts.push(plain(&message, &text, &files));
        }
        Ok(Paper { html: page(&sheets, pictures), text: texts.join(&format!("\n\n{}\n\n", "-".repeat(72))), remote })
    }
}

fn named(files: &[File]) -> Vec<String> {
    files.iter().filter(|file| !file.inline).map(|file| format!("{} ({})", file.name, files::size_text(file.size))).collect()
}

fn plain(message: &Message, text: &str, files: &[File]) -> String {
    let mut out: String = head_lines(message).into_iter().map(|(name, value)| format!("{name}: {value}\n")).collect();
    out += "\n";
    out += text.trim_end();
    out += "\n";
    for file in named(files) {
        out += &format!("\n[{file}]");
    }
    out
}

fn sheet(message: &Message, text: &str, files: &[File]) -> String {
    let rows: String = head_lines(message).into_iter().map(|(name, value)| format!("<tr><th>{}</th><td>{}</td></tr>", html::escape(&name), html::escape(&value))).collect();
    let files: String = named(files).iter().map(|file| format!("<li>{}</li>", html::escape(file))).collect();
    let files = if files.is_empty() { files } else { format!("<ul class=\"betterletter-files\">{files}</ul>") };
    format!("<section><table class=\"betterletter-head\">{rows}</table><div>{text}</div>{files}</section>")
}

/// The pictures inside a message go into the page itself, as it may read no files.
fn embed(mut text: String, files: &[File]) -> String {
    for file in files {
        let (Some(cid), Some(path)) = (&file.cid, &file.path) else { continue };
        let address = format!("cid:{cid}");
        if text.contains(&address)
            && let Ok(bytes) = std::fs::read(path)
        {
            text = text.replace(&address, &format!("data:{};base64,{}", html::escape(&file.mime), base64::prelude::BASE64_STANDARD.encode(bytes)));
        }
    }
    text
}

fn page(sheets: &[String], pictures: bool) -> String {
    let from = if pictures { "data: http: https:" } else { "data:" };
    format!(
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; img-src {from}; style-src 'unsafe-inline'\"><style>\
         body{{font:13px/1.5 -apple-system,\"Helvetica Neue\",Arial,sans-serif;color:#111;margin:0;overflow-wrap:anywhere}}\
         @media screen{{body{{padding:16px 20px}}}}\
         section+section{{margin-top:32px;padding-top:24px;border-top:1px solid #bbb}}\
         .betterletter-head{{border-collapse:collapse;margin:0 0 16px;padding:0 0 12px;font-size:12px;width:100%;border-bottom:1px solid #ddd}}\
         .betterletter-head th{{text-align:left;color:#666;font-weight:500;padding:1px 16px 1px 0;vertical-align:top;white-space:nowrap;width:1%}}\
         .betterletter-head td{{padding:1px 0}} .betterletter-files{{margin:16px 0 0;padding:8px 0 0 16px;border-top:1px solid #ddd;font-size:12px;color:#444}}\
         img{{max-width:100%;height:auto}} pre{{white-space:pre-wrap}}</style></head><body>{}</body></html>",
        sheets.concat()
    )
}

/// Writes a page as an RTF document. macOS has a converter of its own for that.
pub fn rich(html: &str, path: &Path) -> Result<(), Error> {
    use std::io::Write as _;
    let failed = |error: std::io::Error| Error::file(path, error);
    if !cfg!(target_os = "macos") {
        return Err(Error::Store(Reason::MacOnly.into()));
    }
    let mut converter = std::process::Command::new("/usr/bin/textutil")
        .args(["-convert", "rtf", "-format", "html", "-inputencoding", "UTF-8", "-noload", "-stdin", "-output"])
        .arg(path)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(failed)?;
    converter.stdin.take().expect("a pipe").write_all(html.as_bytes()).map_err(failed)?;
    let done = converter.wait_with_output().map_err(failed)?;
    if done.status.success() { Ok(()) } else { Err(failed(std::io::Error::other(String::from_utf8_lossy(&done.stderr).trim().to_string()))) }
}

/// Writes a page as a PDF, cut into sheets of the usual paper.
pub fn pdf(html: &str, path: &Path, window: &Window, cx: &mut App) -> Task<Result<(), Error>> {
    #[cfg(target_os = "macos")]
    return macos::run(html, Some(path.to_path_buf()), window, cx);
    #[cfg(target_os = "linux")]
    {
        let _ = window;
        crate::webkit::print(html, Some(path.to_path_buf()), cx)
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = (html, path, window, cx);
        Task::ready(Err(Error::Store(Reason::MacOnly.into())))
    }
}

/// Shows the system's print panel for a page.
pub fn print(html: &str, window: &Window, cx: &mut App) -> Task<Result<(), Error>> {
    #[cfg(target_os = "macos")]
    return macos::run(html, None, window, cx);
    #[cfg(target_os = "linux")]
    {
        let _ = window;
        crate::webkit::print(html, None, cx)
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = (html, window, cx);
        Task::ready(Err(Error::Store(Reason::MacOnly.into())))
    }
}

/// WebKit lays the page out in a view nobody sees, with no scripts, no store and no way out of the page.
#[cfg(target_os = "macos")]
mod macos {
    use std::ffi::c_void;
    use std::path::PathBuf;
    use std::time::Duration;

    use betterletter_core::{Error, Reason};
    use block2::DynBlock;
    use gpui_kit::{App, AppContext as _, Task, Window};
    use objc2::rc::Retained;
    use objc2::runtime::{AnyObject, NSObjectProtocol, ProtocolObject};
    use objc2::{DefinedClass as _, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
    use objc2_app_kit::{NSPrintInfo, NSPrintJobSavingURL, NSPrintOperation, NSPrintSaveJob, NSPrintingPaginationMode};
    use objc2_foundation::{NSCopying as _, NSError, NSObject, NSPoint, NSRect, NSSize, NSString, NSURL};
    use objc2_web_kit::{WKNavigation, WKNavigationAction, WKNavigationActionPolicy, WKNavigationDelegate, WKNavigationType, WKWebView, WKWebViewConfiguration, WKWebsiteDataStore};

    /// A page that does not come up by then has a picture that never answers; it is printed without it.
    const PATIENCE: Duration = Duration::from_secs(20);

    enum Told {
        Loaded,
        Failed(String),
        Printed(bool),
    }

    struct Ears {
        told: async_channel::Sender<Told>,
    }

    define_class!(
        // SAFETY: NSObject has no rules for its subclasses, and this one has no `Drop`.
        #[unsafe(super(NSObject))]
        #[thread_kind = MainThreadOnly]
        #[ivars = Ears]
        struct Printer;

        // SAFETY: the protocol asks for nothing.
        unsafe impl NSObjectProtocol for Printer {}

        // SAFETY: the methods have the types the protocol gives them.
        unsafe impl WKNavigationDelegate for Printer {
            #[unsafe(method(webView:didFinishNavigation:))]
            fn finished(&self, _: &WKWebView, _: Option<&WKNavigation>) {
                self.tell(Told::Loaded);
            }

            #[unsafe(method(webView:didFailNavigation:withError:))]
            fn failed(&self, _: &WKWebView, _: Option<&WKNavigation>, error: &NSError) {
                self.tell(Told::Failed(error.localizedDescription().to_string()));
            }

            #[unsafe(method(webView:didFailProvisionalNavigation:withError:))]
            fn did_not_start(&self, _: &WKWebView, _: Option<&WKNavigation>, error: &NSError) {
                self.tell(Told::Failed(error.localizedDescription().to_string()));
            }

            #[unsafe(method(webViewWebContentProcessDidTerminate:))]
            fn died(&self, _: &WKWebView) {
                self.tell(Told::Failed("WebKit".into()));
            }

            #[unsafe(method(webView:decidePolicyForNavigationAction:decisionHandler:))]
            fn decide(&self, _: &WKWebView, action: &WKNavigationAction, decide: &DynBlock<dyn Fn(WKNavigationActionPolicy)>) {
                // Only the page itself loads; one that wants to go elsewhere stays.
                // SAFETY: a plain getter.
                let own = unsafe { action.navigationType() } == WKNavigationType::Other;
                decide.call((if own { WKNavigationActionPolicy::Allow } else { WKNavigationActionPolicy::Cancel },));
            }
        }

        impl Printer {
            #[unsafe(method(printed:success:context:))]
            fn printed(&self, _: &NSPrintOperation, success: bool, _: *mut c_void) {
                self.tell(Told::Printed(success));
            }
        }
    );

    impl Printer {
        fn new(told: async_channel::Sender<Told>, main: MainThreadMarker) -> Retained<Printer> {
            let this = Printer::alloc(main).set_ivars(Ears { told });
            // SAFETY: NSObject's `init` takes nothing.
            unsafe { msg_send![super(this), init] }
        }

        fn tell(&self, told: Told) {
            let _ = self.ivars().told.try_send(told);
        }
    }

    fn tell_late(told: async_channel::Sender<Told>, cx: &App) -> Task<()> {
        let patience = cx.background_executor().timer(PATIENCE);
        cx.background_spawn(async move {
            patience.await;
            let _ = told.try_send(Told::Loaded);
        })
    }

    /// Prints `html` into the file at `to`, or without one where the user says in the panel.
    pub fn run(html: &str, to: Option<PathBuf>, window: &Window, cx: &mut App) -> Task<Result<(), Error>> {
        let main = MainThreadMarker::new().expect("gpui runs on the main thread");
        let Some(owner) = crate::native::view(window).and_then(|view| view.window()) else { return Task::ready(Err(Error::Store(Reason::Bug.into()))) };
        let (tell, told) = async_channel::unbounded();
        let printer = Printer::new(tell, main);
        // SAFETY: made and used on the main thread; `printer` lives until the task ends, longer than the view needs it.
        let page = unsafe {
            let configuration = WKWebViewConfiguration::new(main);
            configuration.setWebsiteDataStore(&WKWebsiteDataStore::nonPersistentDataStore(main));
            configuration.defaultWebpagePreferences().setAllowsContentJavaScript(false);
            let frame = NSRect::new(NSPoint::new(0., 0.), NSSize::new(760., 1000.));
            let page = WKWebView::initWithFrame_configuration(WKWebView::alloc(main), frame, &configuration);
            page.setNavigationDelegate(Some(ProtocolObject::from_ref(&*printer)));
            page.loadHTMLString_baseURL(&NSString::from_str(html), None);
            page
        };
        let late = tell_late(printer.ivars().told.clone(), cx);
        cx.spawn(async move |_| {
            if let Ok(Told::Failed(why)) = told.recv().await {
                eprintln!("betterletter: the page was not laid out: {why}");
                return Err(Error::Store(Reason::NotMade.into()));
            }
            drop(late);
            let quiet = to.is_some();
            // SAFETY: as above, and the selector is the method `printed` defines, with the arguments AppKit gives.
            unsafe {
                let settings = NSPrintInfo::sharedPrintInfo().copy();
                for set in [NSPrintInfo::setTopMargin, NSPrintInfo::setBottomMargin, NSPrintInfo::setLeftMargin, NSPrintInfo::setRightMargin] {
                    set(&settings, 40.);
                }
                settings.setHorizontalPagination(NSPrintingPaginationMode::Fit);
                settings.setVerticalPagination(NSPrintingPaginationMode::Automatic);
                settings.setHorizontallyCentered(false);
                settings.setVerticallyCentered(false);
                if let Some(path) = &to {
                    settings.setJobDisposition(NSPrintSaveJob);
                    let address = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
                    let address: &AnyObject = &address;
                    settings.dictionary().setObject_forKey(address, ProtocolObject::from_ref(NSPrintJobSavingURL));
                }
                let job = page.printOperationWithPrintInfo(&settings);
                job.setShowsPrintPanel(!quiet);
                job.setShowsProgressPanel(!quiet);
                // Without a size of its own WebKit's print view has none, and the sheets stay empty.
                if let Some(view) = job.view() {
                    view.setFrame(page.frame());
                }
                let printer: &AnyObject = &printer;
                job.runOperationModalForWindow_delegate_didRunSelector_contextInfo(&owner, Some(printer), Some(sel!(printed:success:context:)), std::ptr::null_mut());
            }
            loop {
                match told.recv().await {
                    // The user may think better of it in the panel.
                    Ok(Told::Printed(done)) => return if done || !quiet { Ok(()) } else { Err(Error::Store(Reason::NotMade.into())) },
                    Ok(_) => {}
                    Err(_) => return Ok(()),
                }
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use betterletter_core::{Address, File, Message};

    use super::{embed, page, plain, sheet};

    fn message() -> Message {
        Message { subject: "Plan <1>".into(), from: Address::new("Ola", "ola@example.com"), to: vec![Address::new("", "jan@example.com")], date: 1_796_600_000, ..Message::default() }
    }

    fn file(name: &str, cid: Option<&str>) -> File {
        File { name: name.into(), size: 2048, mime: "image/png".into(), cid: cid.map(String::from), inline: cid.is_some(), ..File::default() }
    }

    #[test]
    fn a_sheet_has_the_head_the_text_and_the_names_of_the_files() {
        let _turn = crate::tests::language("en");
        let html = sheet(&message(), "<p>Hello</p>", &[file("plan.pdf", None), file("logo.png", Some("a"))]);
        assert!(html.contains("Plan &lt;1&gt;") && html.contains("<p>Hello</p>") && html.contains("plan.pdf (2 KB)") && !html.contains("logo.png"), "{html}");
        let text = plain(&message(), "Hello\n", &[file("plan.pdf", None)]);
        assert!(text.contains("Subject: Plan <1>\n") && text.ends_with("Hello\n\n[plan.pdf (2 KB)]"), "{text}");
    }

    #[test]
    fn pictures_of_the_message_are_in_the_page_and_others_only_when_wanted() {
        let path = std::env::temp_dir().join(format!("betterletter-paper-{}.png", std::process::id()));
        std::fs::write(&path, b"png").unwrap();
        let logo = File { path: Some(path.clone()), ..file("logo.png", Some("logo@x")) };
        assert_eq!(embed("<img src=\"cid:logo@x\">".into(), &[logo]), "<img src=\"data:image/png;base64,cG5n\">");
        std::fs::remove_file(path).unwrap();
        assert!(page(&[], false).contains("img-src data:;") && page(&[], true).contains("img-src data: http: https:;"));
    }
}
