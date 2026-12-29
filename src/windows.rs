//! The windows of the app, so that what comes from outside, such as a click on a notification, finds the right one.

use betterletter_core::{MessageId, Place, Role};
use gpui_kit::component::TitleBar;
use gpui_kit::*;

use crate::app::BetterLetter;
use crate::settings::Settings;
use crate::{APP_ID, tr, ui};

/// Windows of this name can stand together as tabs.
const TABS: &str = "betterletter";

#[derive(Default)]
pub struct Windows {
    /// The windows with a sidebar and a list, the last active first.
    mains: Vec<(AnyWindowHandle, WeakEntity<BetterLetter>)>,
    /// The windows for one conversation, each with the key of its line.
    singles: Vec<(i64, AnyWindowHandle, WeakEntity<BetterLetter>)>,
    /// The first of them is being opened: what comes meanwhile waits for it.
    opening: Vec<Waiting>,
    /// The windows there is one of each: the settings, an account being added.
    ones: Vec<(String, AnyWindowHandle, AnyWeakEntity)>,
}

type Waiting = Box<dyn FnOnce(&mut BetterLetter, &mut Window, &mut Context<BetterLetter>)>;

impl Global for Windows {}

pub fn install(cx: &mut App) {
    cx.set_global(Windows::default());
}

/// A trial run with `BETTERLETTER_UNSEEN` stays out of the way of whoever uses this computer.
fn unseen() -> bool {
    cfg!(feature = "driver") && std::env::var_os("BETTERLETTER_UNSEEN").is_some()
}

pub fn to_front(window: &Window) {
    if !unseen() {
        window.activate_window();
    }
}

fn last_active(cx: &App) -> Option<(AnyWindowHandle, Entity<BetterLetter>)> {
    cx.global::<Windows>().mains.iter().find_map(|(handle, betterletter)| Some((*handle, betterletter.upgrade()?)))
}

/// Runs `run` in the main window used last, which comes to the front, or opens one if there is none.
pub fn with_main(cx: &mut App, run: impl FnOnce(&mut BetterLetter, &mut Window, &mut Context<BetterLetter>) + 'static) {
    if let Some((handle, betterletter)) = last_active(cx) {
        let _ = handle.update(cx, |_, window, cx| {
            to_front(window);
            betterletter.update(cx, |betterletter, cx| run(betterletter, window, cx));
        });
        return;
    }
    let windows = cx.global_mut::<Windows>();
    windows.opening.push(Box::new(run));
    if windows.opening.len() == 1 {
        open_main(Place::Role(Role::Inbox), None, false, cx);
    }
}

/// Runs `run` in the main window used last, wherever it is, if there is one.
pub fn in_main(cx: &mut App, run: impl FnOnce(&mut BetterLetter, &mut Window, &mut Context<BetterLetter>)) {
    if let Some((handle, betterletter)) = last_active(cx) {
        let _ = handle.update(cx, |_, window, cx| betterletter.update(cx, |betterletter, cx| run(betterletter, window, cx)));
    }
}

/// A main window came to the front, so it is the one to use from now on.
pub fn became_active(window: &Window, cx: &mut App) {
    let handle = window.window_handle();
    let mains = &mut cx.global_mut::<Windows>().mains;
    if let Some(at) = mains.iter().position(|(own, _)| *own == handle) {
        let own = mains.remove(at);
        mains.insert(0, own);
    }
}

/// Whether this window tells what happened in the app as a whole: the main one used last, or any when there is none.
pub fn speaks_for_app(window: &Window, cx: &App) -> bool {
    last_active(cx).is_none_or(|(handle, _)| handle == window.window_handle())
}

/// The messages chosen in the main window used last, to go along with one that is being written.
pub fn chosen_messages(cx: &App) -> Vec<MessageId> {
    last_active(cx).map(|(_, betterletter)| betterletter.read(cx).chosen_messages(cx)).unwrap_or_default()
}

pub fn options(title: SharedString) -> WindowOptions {
    WindowOptions {
        // 18 + a 16 pt button + 18 centers the traffic lights in the top bars.
        titlebar: Some(TitlebarOptions { title: Some(title), traffic_light_position: Some(point(px(16.), px((f32::from(ui::BAR) - 14.) / 2.))), ..TitleBar::title_bar_options() }),
        // Linux draws its own frame and buttons through TitleBar; macOS and Windows ignore this.
        window_decorations: Some(WindowDecorations::Client),
        app_id: Some(APP_ID.into()),
        show: !unseen(),
        ..TitleBar::window_options()
    }
}

/// Opens a window for one thing: a message being written, a source, the settings.
pub fn open<V: Render + 'static>(title: SharedString, wanted: Size<Pixels>, cx: &mut App, build: impl FnOnce(&mut Window, &mut App) -> Entity<V> + 'static) {
    let options = WindowOptions { window_bounds: Some(WindowBounds::centered(None, wanted, cx)), window_min_size: Some(size(px(440.), px(360.))), ..options(title) };
    gpui_kit::open_window(options, cx, move |window, cx| {
        ui::theme::install(window, cx);
        build(window, cx)
    })
    .detach_and_log_err(cx);
}

/// Opens the one window for `key`, or brings it to the front. `again` tells an open one what is wanted of it now.
pub fn open_one<V: Render + 'static>(
    key: impl Into<String>,
    title: SharedString,
    wanted: Size<Pixels>,
    cx: &mut App,
    build: impl FnOnce(&mut Window, &mut App) -> Entity<V> + 'static,
    again: impl FnOnce(&mut V, &mut Window, &mut Context<V>),
) {
    let key = key.into();
    let ones = &mut cx.global_mut::<Windows>().ones;
    ones.retain(|(.., view)| view.upgrade().is_some());
    let known = ones.iter().find(|(own, ..)| *own == key).map(|(_, handle, view)| (*handle, view.clone()));
    if let Some((handle, view)) = known.and_then(|(handle, view)| Some((handle, view.upgrade()?.downcast::<V>().ok()?))) {
        let _ = handle.update(cx, |_, window, cx| {
            to_front(window);
            view.update(cx, |view, cx| again(view, window, cx));
        });
        return;
    }
    open(title, wanted, cx, move |window, cx| {
        let view = build(window, cx);
        cx.global_mut::<Windows>().ones.push((key, window.window_handle(), view.downgrade().into()));
        view
    });
}

/// Where the window was, if that is still on a screen.
fn remembered_bounds(cx: &App) -> Option<Bounds<Pixels>> {
    let [x, y, width, height] = cx.global::<Settings>().window?;
    let bounds = Bounds::new(point(px(x), px(y)), size(px(width.max(760.)), px(height.max(480.))));
    // Enough of the top bar has to be there to take hold of it.
    let bar = Bounds::new(bounds.origin, size(bounds.size.width, ui::BAR));
    let seen = cx.displays().iter().any(|display| {
        let common = display.bounds().intersect(&bar);
        common.size.width >= px(160.) && common.size.height >= px(20.)
    });
    seen.then_some(bounds)
}

/// Opens a main window at `place`, or with `only` a window for that one conversation of it, unless it has one already.
/// `tab` puts it beside the others in one frame.
pub fn open_main(place: Place, only: Option<i64>, tab: bool, cx: &mut App) {
    let singles = &mut cx.global_mut::<Windows>().singles;
    singles.retain(|(.., betterletter)| betterletter.upgrade().is_some());
    if let Some(open) = singles.iter().find(|(key, ..)| Some(*key) == only).map(|(_, handle, _)| *handle) {
        let _ = open.update(cx, |_, window, _| to_front(window));
        return;
    }
    let others = cx.global::<Windows>().mains.iter().filter(|(_, betterletter)| betterletter.upgrade().is_some()).count();
    let wanted = if only.is_some() { size(px(860.), px(720.)) } else { size(px(1240.), px(800.)) };
    let bounds = match remembered_bounds(cx).filter(|_| only.is_none()) {
        // A further window stands a little lower than the one before it.
        Some(bounds) => WindowBounds::Windowed(Bounds::new(bounds.origin + point(px(28.), px(28.)) * others as f32, bounds.size)),
        None => WindowBounds::centered(None, wanted, cx),
    };
    let options = WindowOptions {
        window_bounds: Some(bounds),
        window_min_size: Some(if only.is_some() { size(px(480.), px(360.)) } else { size(px(760.), px(480.)) }),
        tabbing_identifier: tab.then(|| TABS.to_string()),
        ..options(tr!("app.name"))
    };
    gpui_kit::open_window(options, cx, move |window, cx| {
        ui::theme::install(window, cx);
        let betterletter = cx.new(|cx| BetterLetter::new(place, only, window, cx));
        if tab {
            // The system puts it there by itself only for those who asked it to in its settings.
            window.defer(cx, |window, _| window.merge_all_windows());
        }
        if let Some(key) = only {
            cx.global_mut::<Windows>().singles.push((key, window.window_handle(), betterletter.downgrade()));
        } else {
            let windows = cx.global_mut::<Windows>();
            windows.mains.retain(|(_, betterletter)| betterletter.upgrade().is_some());
            windows.mains.insert(0, (window.window_handle(), betterletter.downgrade()));
            let waiting = std::mem::take(&mut windows.opening);
            let opened = betterletter.clone();
            window.defer(cx, move |window, cx| {
                for run in waiting {
                    opened.update(cx, |betterletter, cx| run(betterletter, window, cx));
                }
            });
        }
        betterletter
    })
    .detach_and_log_err(cx);
}

/// Opens a further main window as a tab of the one used last.
pub fn open_tab(cx: &mut App) {
    let Some((handle, _)) = last_active(cx) else { return with_main(cx, |_, _, _| {}) };
    let _ = handle.update(cx, |_, window, _| window.set_tabbing_identifier(Some(TABS.to_string())));
    open_main(Place::Role(Role::Inbox), None, true, cx);
}
