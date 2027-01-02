//! WebKitGTK on a thread of its own, for a message in the looks its writer gave it, for paper and for PDFs. GTK runs a loop of
//! its own there, so neither its windows nor its print dialog hold up the app. The thread starts with the first page.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::time::Duration;

use betterletter_core::engine::Engine;
use betterletter_core::{Error, MessageId, Reason};
use gpui_kit::component::{ActiveTheme as _, Theme, WindowExt as _, notification::Notification};
use gpui_kit::{App, Hsla, Rgba, Task, WindowButton, WindowButtonLayout};
use gtk::prelude::*;
use gtk::{cairo, gdk, glib};
use webkit2gtk::{HardwareAccelerationPolicy, LoadEvent, NavigationPolicyDecision, NavigationType, PolicyDecisionType, PrintOperation, PrintOperationResponse, WebContext, WebView};
use webkit2gtk::{NavigationPolicyDecisionExt as _, PolicyDecisionExt as _, PrintOperationExt as _, SettingsExt as _, URIRequestExt as _, WebContextExt as _, WebViewExt as _};

use crate::errors::explain;
use crate::paper::Paper;
use crate::ui::{self, original::follow};
use crate::{APP_ID, tr, windows};

/// A page that does not come up by then has a picture that never answers; it is printed without it.
pub const PATIENCE: Duration = Duration::from_secs(20);

type Job = Box<dyn FnOnce() + Send>;

static LINE: OnceLock<async_channel::Sender<Job>> = OnceLock::new();

/// Runs `job` on the thread of GTK. Where there is no GTK it is dropped, and with it the channel it would answer on.
pub fn on_gtk(job: impl FnOnce() + Send + 'static) {
    let line = LINE.get_or_init(|| {
        let (line, jobs) = async_channel::unbounded::<Job>();
        if let Err(error) = std::thread::Builder::new().name("webkit".into()).spawn(move || serve(jobs)) {
            eprintln!("betterletter: no thread for WebKit: {error}");
        }
        line
    });
    let _ = line.try_send(Box::new(job));
}

fn serve(jobs: async_channel::Receiver<Job>) {
    // What a Wayland desktop finds the icon of its windows by.
    glib::set_prgname(Some(APP_ID));
    if let Err(error) = gtk::init() {
        eprintln!("betterletter: no GTK: {error}");
        jobs.close();
        while jobs.try_recv().is_ok() {}
        return;
    }
    glib::MainContext::default().spawn_local(async move {
        while let Ok(job) = jobs.recv().await {
            // Not in here: a print dialog runs a loop of its own, and no future may wait inside another.
            glib::idle_add_local_once(job);
        }
    });
    gtk::main();
}

/// Gives the windows of GTK the bar, the frame and the colors of the app's own, if there may be any; again after each change.
pub fn dress(cx: &App) {
    if LINE.get().is_some() {
        wear(cx);
    }
}

pub fn wear(cx: &App) {
    let (sheet, dark) = (sheet(cx.theme()), cx.theme().is_dark());
    on_gtk(move || {
        thread_local!(static WORN: gtk::CssProvider = {
            let worn = gtk::CssProvider::new();
            if let Some(screen) = gdk::Screen::default() {
                // Over the user's own gtk.css, where KDE keeps the buttons of its title bars.
                gtk::StyleContext::add_provider_for_screen(&screen, &worn, gtk::STYLE_PROVIDER_PRIORITY_USER + 1);
            }
            worn
        });
        if let Some(settings) = gtk::Settings::default() {
            settings.set_gtk_theme_name(Some("Adwaita"));
            settings.set_gtk_application_prefer_dark_theme(false);
            settings.set_gtk_dialogs_use_header(true);
        }
        // Not by the setting: pages would go by it too, and put what they have for the dark on white paper.
        if let Some((screen, night)) = gdk::Screen::default().zip(gtk::CssProvider::named("Adwaita", Some("dark"))) {
            if dark {
                gtk::StyleContext::add_provider_for_screen(&screen, &night, gtk::STYLE_PROVIDER_PRIORITY_USER);
            } else {
                gtk::StyleContext::remove_provider_for_screen(&screen, &night);
            }
        }
        if let Err(error) = WORN.with(|worn| worn.load_from_data(sheet.as_bytes())) {
            eprintln!("betterletter: the windows of GTK keep their own looks: {error}");
        }
    });
}

/// The measures are those of `TitleBar` and `window_border`, which draw the other windows.
fn sheet(theme: &Theme) -> String {
    let css = |color: Hsla| {
        let Rgba { r, g, b, a } = color.into();
        format!("rgba({:.0},{:.0},{:.0},{a})", r * 255., g * 255., b * 255.)
    };
    let (bar, text, frame) = (css(theme.background), css(theme.foreground), css(theme.window_border));
    let (quiet, hover, active) = (css(theme.secondary_foreground), css(theme.secondary_hover), css(theme.secondary_active));
    let (danger, danger_text, danger_active) = (css(theme.danger), css(theme.danger_foreground), css(theme.danger_active));
    let (primary, primary_text, border, ring) = (css(theme.primary), css(theme.primary_foreground), css(theme.border), css(theme.ring));
    let (height, size, font) = (f32::from(ui::BAR), f32::from(ui::TEXT), &theme.font_family);
    let (corner, radius) = (f32::from(theme.window_radius), f32::from(theme.radius));
    format!(
        r#"
@define-color frame {frame};
.background, notebook > header, notebook > stack {{ background-color: {bar}; color: {text}; }}
.background {{ border-radius: {corner}px; }}
notebook, notebook > stack {{ border-radius: 0 0 {corner}px {corner}px; }}
decoration, decoration:backdrop {{ border: none; border-radius: {corner}px; box-shadow: 0 0 0 1px {frame}, 0 2px 10px -1px rgba(0,0,0,.18), 0 1px 3px rgba(0,0,0,.18); }}
headerbar, headerbar * {{ all: unset; }}
headerbar {{ min-height: {height}px; padding: 0 0 0 12px; background-color: {bar}; color: {text}; border-radius: {corner}px {corner}px 0 0; font: 600 {size}px "{font}", sans-serif; }}
headerbar button {{ min-height: 26px; padding: 0 10px; margin: 0 4px; border: 1px solid {border}; border-radius: {radius}px; color: {quiet}; }}
headerbar button:hover {{ background-color: {hover}; }}
headerbar button:active {{ background-color: {active}; }}
headerbar button:focus {{ border-color: {ring}; }}
headerbar button:disabled {{ opacity: .5; }}
headerbar button.suggested-action {{ background-color: {primary}; border-color: {primary}; color: {primary_text}; }}
headerbar button.control {{ min-width: 34px; min-height: {height}px; padding: 0; margin: 0; border: none; border-radius: 0; color: {text}; }}
headerbar button.control.close:hover {{ background-color: {danger}; color: {danger_text}; }}
headerbar button.control.close:active {{ background-color: {danger_active}; color: {danger_text}; }}
headerbar button.control.outer {{ border-radius: 0 {corner}px 0 0; }}
.maximized, .tiled, .fullscreen, .maximized decoration, .tiled decoration, .fullscreen decoration, .maximized headerbar, .tiled headerbar, .fullscreen headerbar,
.maximized headerbar button.control, .tiled headerbar button.control, .fullscreen headerbar button.control {{ border-radius: 0; }}
"#
    )
}

/// One of the buttons that minimize, maximize and close `window`, with the drawing the other windows have on theirs.
fn control(window: &gtk::Window, what: WindowButton) -> gtk::Button {
    let (class, name) = match what {
        WindowButton::Minimize => ("minimize", tr!("menu.minimize_here")),
        WindowButton::Maximize => ("maximize", tr!("menu.zoom")),
        WindowButton::Close => ("close", tr!("command.close")),
    };
    let icon = gtk::DrawingArea::new();
    icon.set_size_request(14, 14);
    icon.set_halign(gtk::Align::Center);
    icon.set_valign(gtk::Align::Center);
    let of = window.downgrade();
    icon.connect_draw(move |icon, pen| {
        let style = icon.style_context();
        let color = style.color(style.state());
        pen.set_source_rgba(color.red(), color.green(), color.blue(), color.alpha());
        // The icons are drawn on a grid of 24.
        pen.scale(14. / 24., 14. / 24.);
        pen.set_line_width(1.6);
        pen.set_line_cap(cairo::LineCap::Round);
        pen.set_line_join(cairo::LineJoin::Round);
        let strokes: &[&[(f64, f64)]] = match what {
            WindowButton::Minimize => &[&[(4.8, 11.2), (19.2, 11.2)]],
            WindowButton::Maximize if of.upgrade().is_some_and(|window| window.is_maximized()) => {
                &[&[(4.8, 8.), (16., 8.), (16., 19.2), (4.8, 19.2), (4.8, 8.)], &[(8., 4.8), (19.2, 4.8), (19.2, 16.)]]
            }
            WindowButton::Maximize => &[&[(4.8, 4.8), (19.2, 4.8), (19.2, 19.2), (4.8, 19.2), (4.8, 4.8)]],
            WindowButton::Close => &[&[(4.8, 4.8), (19.2, 19.2)], &[(19.2, 4.8), (4.8, 19.2)]],
        };
        for stroke in strokes {
            pen.new_sub_path();
            stroke.iter().for_each(|(x, y)| pen.line_to(*x, *y));
        }
        let _ = pen.stroke();
        glib::Propagation::Proceed
    });
    let button = gtk::Button::new();
    button.add(&icon);
    button.set_can_focus(false);
    button.style_context().add_class("control");
    button.style_context().add_class(class);
    if let Some(accessible) = button.accessible() {
        accessible.set_name(&name);
    }
    let of = window.downgrade();
    button.connect_clicked(move |_| {
        let Some(window) = of.upgrade() else { return };
        match what {
            WindowButton::Minimize => window.iconify(),
            WindowButton::Maximize if window.is_maximized() => window.unmaximize(),
            WindowButton::Maximize => window.maximize(),
            WindowButton::Close => window.close(),
        }
    });
    button
}

/// The bar of `window`: its title, `more`, and the buttons where the desktop wants them.
fn bar(window: &gtk::Window, title: &str, more: &gtk::Button, buttons: WindowButtonLayout) -> gtk::HeaderBar {
    let bar = gtk::HeaderBar::new();
    bar.set_spacing(0);
    // The title stands at the left, as in the other windows, so nothing is in the middle.
    bar.set_custom_title(Some(&gtk::Box::new(gtk::Orientation::Horizontal, 0)));
    for what in buttons.left.into_iter().flatten() {
        bar.pack_start(&control(window, what));
    }
    let name = gtk::Label::new(Some(title));
    name.set_ellipsize(gtk::pango::EllipsizeMode::End);
    bar.pack_start(&name);
    for (place, what) in buttons.right.into_iter().flatten().collect::<Vec<_>>().into_iter().rev().enumerate() {
        let control = control(window, what);
        if place == 0 {
            control.style_context().add_class("outer");
        }
        bar.pack_end(&control);
    }
    bar.pack_end(more);
    bar
}

/// Rounds the lower corners of a window: GTK rounds only its frame, and the page would stick out of it.
fn round_off(window: &gtk::Window, inside: &gtk::Box, corner: f64) {
    let of = window.downgrade();
    inside.connect_local("draw", true, move |values| {
        // A handler that answers nothing panics, also where there is nothing to do.
        let go_on = Some(false.to_value());
        let (Ok(inside), Ok(pen), Some(window)) = (values[0].get::<gtk::Box>(), values[1].get::<cairo::Context>(), of.upgrade()) else { return go_on };
        let style = window.style_context();
        if !["maximized", "tiled", "fullscreen"].iter().any(|class| style.has_class(class)) {
            let (width, height) = (f64::from(inside.allocated_width()), f64::from(inside.allocated_height()));
            for (edge, middle, from) in [(0., corner, 0.5), (width, width - corner, 0.)] {
                let (start, end) = (from * std::f64::consts::PI, (from + 0.5) * std::f64::consts::PI);
                pen.set_operator(cairo::Operator::Clear);
                pen.move_to(edge, height);
                pen.arc(middle, height - corner, corner, start, end);
                pen.close_path();
                let _ = pen.fill();
                pen.set_operator(cairo::Operator::Over);
                let frame = style.lookup_color("frame").unwrap_or(gdk::RGBA::BLACK);
                pen.set_source_rgba(frame.red(), frame.green(), frame.blue(), frame.alpha());
                pen.set_line_width(1.);
                pen.arc(middle, height - corner, corner + 0.5, start, end);
                let _ = pen.stroke();
            }
        }
        go_on
    });
}

/// How many windows and print jobs of GTK are open; the app stays for them.
static OPEN: AtomicUsize = AtomicUsize::new(0);

struct Stay;

impl Stay {
    fn new() -> Stay {
        OPEN.fetch_add(1, Relaxed);
        Stay
    }
}

impl Drop for Stay {
    fn drop(&mut self) {
        OPEN.fetch_sub(1, Relaxed);
    }
}

/// Ends the app once nothing of it is on the screen.
pub fn quit_if_done(cx: &mut App) {
    if cx.windows().is_empty() && OPEN.load(Relaxed) == 0 {
        cx.quit();
    }
}

/// A view that runs nothing, keeps nothing and never leaves its page; the links the user clicks go to `clicked`.
fn view(clicked: Option<async_channel::Sender<Told>>) -> WebView {
    let context = WebContext::new_ephemeral();
    context.set_sandbox_enabled(true);
    let view = WebView::with_context(&context);
    if let Some(settings) = webkit2gtk::WebViewExt::settings(&view) {
        settings.set_enable_javascript(false);
        settings.set_enable_javascript_markup(false);
    }
    keep_on_page(&view, clicked);
    view
}

/// Lets the view go nowhere: a link the user clicks goes to `clicked`.
pub fn keep_on_page(view: &WebView, clicked: Option<async_channel::Sender<Told>>) {
    view.connect_decide_policy(move |_, decision, kind| {
        if !matches!(kind, PolicyDecisionType::NavigationAction | PolicyDecisionType::NewWindowAction) {
            return false;
        }
        let action = decision.downcast_ref::<NavigationPolicyDecision>().and_then(|decision| decision.navigation_action());
        let address = action.as_ref().and_then(|action| action.request()).and_then(|request| request.uri()).unwrap_or_default();
        // The page itself is `about:blank`, also where a link leads to another part of it.
        if kind == PolicyDecisionType::NavigationAction && address.starts_with("about:") {
            return false;
        }
        if let Some(clicked) = clicked.as_ref().filter(|_| action.is_some_and(|action| action.navigation_type() == NavigationType::LinkClicked)) {
            let _ = clicked.try_send(Told::Clicked(address.into()));
        }
        decision.ignore();
        true
    });
}

pub enum Told {
    Opened,
    Clicked(String),
}

/// Opens the message in a window of GTK, or brings the one it has to the front.
pub fn show(engine: Engine, message: MessageId, title: String, pictures: bool, cx: &mut App) {
    let (tell, told) = async_channel::bounded(16);
    let (buttons, corner) = (cx.button_layout().unwrap_or_else(WindowButtonLayout::linux_default), f32::from(cx.theme().window_radius));
    wear(cx);
    on_gtk(move || original(engine, message, &title, pictures, buttons, corner.into(), tell));
    let stay = Stay::new();
    cx.spawn(async move |cx| {
        let mut opened = false;
        while let Ok(told) = told.recv().await {
            match told {
                Told::Opened => opened = true,
                Told::Clicked(address) => cx.update(|cx| follow(&address, cx)),
            }
        }
        drop(stay);
        cx.update(|cx| {
            if !opened {
                windows::with_main(cx, |_, window, cx| window.push_notification(Notification::error(tr!("reader.no_webkit")), cx));
            }
            quit_if_done(cx);
        });
    })
    .detach();
}

fn original(engine: Engine, message: MessageId, title: &str, pictures: bool, buttons: WindowButtonLayout, corner: f64, tell: async_channel::Sender<Told>) {
    thread_local!(static SHOWN: RefCell<HashMap<MessageId, gtk::Window>> = RefCell::default());
    let _ = tell.try_send(Told::Opened);
    if let Some(window) = SHOWN.with_borrow(|shown| shown.get(&message).cloned()) {
        return window.present();
    }
    let window = gtk::Window::new(gtk::WindowType::Toplevel);
    window.set_title(title);
    window.set_icon_name(Some(APP_ID));
    window.set_default_size(820, 760);
    let view = view(Some(tell));
    if let Some(settings) = webkit2gtk::WebViewExt::settings(&view) {
        // Nothing moves in the page, and what the graphics card draws has no corners to take off.
        settings.set_hardware_acceleration_policy(HardwareAccelerationPolicy::Never);
    }
    let withheld = gtk::Button::with_label(&tr!("reader.show_pictures"));
    withheld.set_valign(gtk::Align::Center);
    withheld.set_tooltip_text(Some(&tr!("reader.pictures_withheld")));
    window.set_titlebar(Some(&bar(&window, title, &withheld, buttons)));
    let failure = gtk::InfoBar::new();
    failure.set_message_type(gtk::MessageType::Error);
    let why = line("");
    failure.content_area().add(&why);
    let all = gtk::Box::new(gtk::Orientation::Vertical, 0);
    all.pack_start(&failure, false, false, 0);
    all.pack_start(&view, true, true, 0);
    round_off(&window, &all, corner);
    window.add(&all);
    window.show_all();

    let with_pictures = Rc::new(Cell::new(pictures));
    let load = {
        let (view, withheld, failure, why, with_pictures) = (view.clone(), withheld.clone(), failure.clone(), why.clone(), with_pictures.clone());
        move |pictures| {
            with_pictures.set(pictures);
            let paper = Paper::of(&engine, &[message], pictures);
            withheld.set_visible(paper.as_ref().is_ok_and(|paper| paper.remote && !pictures));
            failure.set_visible(paper.is_err());
            match paper {
                Ok(paper) => view.load_html(&paper.html, None),
                Err(error) => why.set_text(&explain(&error)),
            }
        }
    };
    load(pictures);
    view.connect_web_process_terminated({
        let (load, withheld, first) = (load.clone(), withheld.clone(), Cell::new(true));
        move |_, _| {
            // Once: a page that ends its process each time would start over for good.
            if first.replace(false) {
                load(with_pictures.get());
            } else {
                withheld.set_visible(false);
                why.set_text(&tr!("reader.page_died"));
                failure.set_visible(true);
            }
        }
    });
    withheld.connect_clicked(move |_| load(true));
    window.connect_key_press_event(|window, key| {
        let closes = key.keyval() == gdk::keys::constants::Escape || key.state().contains(gdk::ModifierType::CONTROL_MASK) && matches!(key.keyval().to_unicode(), Some('w' | 'W'));
        if closes {
            window.close();
        }
        // What closes nothing goes on to the page, which scrolls and copies by its own keys.
        if closes { glib::Propagation::Stop } else { glib::Propagation::Proceed }
    });
    window.connect_destroy(move |_| _ = SHOWN.with_borrow_mut(|shown| shown.remove(&message)));
    view.grab_focus();
    SHOWN.with_borrow_mut(|shown| shown.insert(message, window));
}

fn line(text: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.set_line_wrap(true);
    label.set_xalign(0.);
    label
}

/// Prints `html` into the file at `to`, or without one where the user says in the dialog.
pub fn print(html: &str, to: Option<PathBuf>, cx: &mut App) -> Task<Result<(), Error>> {
    let (tell, told) = async_channel::bounded(1);
    let html = html.to_string();
    wear(cx);
    on_gtk(move || lay_out(&html, to, tell));
    let stay = Stay::new();
    cx.spawn(async move |cx| {
        let done = told.recv().await;
        drop(stay);
        cx.update(quit_if_done);
        if done == Ok(true) { Ok(()) } else { Err(Error::Store(Reason::NotMade.into())) }
    })
}

/// Loads the page in a view nobody sees, and prints it once it is there.
fn lay_out(html: &str, to: Option<PathBuf>, done: async_channel::Sender<bool>) {
    let view = view(None);
    let died = done.clone();
    let waiting = Rc::new(Cell::new(Some((view.clone(), to, done))));
    let gone = waiting.clone();
    view.connect_web_process_terminated(move |_, _| {
        // Else the print dialog would still open once `PATIENCE` ends, for a page that is no more.
        gone.take();
        let _ = died.try_send(false);
    });
    let go = move || {
        if let Some((view, to, done)) = waiting.take() {
            put_on_paper(view, to, done);
        }
    };
    glib::timeout_add_local_once(PATIENCE, go.clone());
    view.connect_load_changed(move |_, event| {
        if event == LoadEvent::Finished {
            glib::idle_add_local_once(go.clone());
        }
    });
    view.load_html(html, None);
}

fn put_on_paper(view: WebView, to: Option<PathBuf>, done: async_channel::Sender<bool>) {
    let job = PrintOperation::new(&view);
    let sheet = gtk::PageSetup::new();
    for set in [gtk::PageSetup::set_top_margin, gtk::PageSetup::set_bottom_margin, gtk::PageSetup::set_left_margin, gtk::PageSetup::set_right_margin] {
        set(&sheet, 40., gtk::Unit::Points);
    }
    job.set_page_setup(&sheet);
    let failed = done.clone();
    job.connect_failed(move |_, error| {
        eprintln!("betterletter: the page was not printed: {error}");
        let _ = failed.try_send(false);
    });
    // The view and the job live until it is over: nobody else holds them.
    let held = Rc::new(RefCell::new(Some((view, job.clone()))));
    let (over, printed) = (held.clone(), done.clone());
    job.connect_finished(move |_| {
        let _ = printed.try_send(true);
        over.take();
    });
    let Some(path) = to else {
        // The user may think better of it in the dialog.
        if job.run_dialog(gtk::Window::NONE) == PrintOperationResponse::Cancel {
            let _ = done.try_send(true);
            held.take();
        }
        return;
    };
    let Ok(address) = glib::filename_to_uri(&path, None) else {
        let _ = done.try_send(false);
        held.take();
        return;
    };
    let settings = gtk::PrintSettings::new();
    // GTK knows its printer into files only by the name it has in the user's language.
    settings.set_printer(&glib::dgettext(Some("gtk30"), "Print to File"));
    settings.set("output-file-format", Some("pdf"));
    settings.set("output-uri", Some(&address));
    job.set_print_settings(&settings);
    job.print();
}
