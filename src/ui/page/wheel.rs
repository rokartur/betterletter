//! AppKit sends the scroll wheel over a web view straight to WebKit. A page as high as its text has nowhere to scroll,
//! so vertical movement goes to the conversation instead; sideways it still moves a wide table.

use std::ptr::NonNull;

use block2::RcBlock;
use gpui_kit::{Pixels, Point, point, px};
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_app_kit::{NSEvent, NSEventMask, NSView};
use wry::WebViewExtMacOS as _;

/// What a notch of a mouse without smooth scrolling is worth.
const LINE: f64 = 20.;

/// Watches as long as it lives.
pub struct Watch {
    monitor: Retained<AnyObject>,
}

impl Drop for Watch {
    fn drop(&mut self) {
        // SAFETY: `monitor` came from `addLocalMonitorForEventsMatchingMask:handler:`.
        unsafe { NSEvent::removeMonitor(&self.monitor) };
    }
}

/// Calls `moved` with each vertical movement over `webview`, and keeps it from WebKit.
pub fn watch(webview: &wry::WebView, moved: impl Fn(Point<Pixels>) + 'static) -> Option<Watch> {
    let page = webview.webview();
    let block = RcBlock::new(move |event: NonNull<NSEvent>| -> *mut NSEvent {
        // SAFETY: AppKit passes a valid event and runs local monitors on the main thread.
        let wheel = unsafe { event.as_ref() };
        let (x, y) = (wheel.scrollingDeltaX(), wheel.scrollingDeltaY());
        if y.abs() <= x.abs() || !is_over(&page, wheel) {
            return event.as_ptr();
        }
        let by = if wheel.hasPreciseScrollingDeltas() { 1. } else { LINE };
        moved(point(px(0.), px((y * by) as f32)));
        std::ptr::null_mut()
    });
    // SAFETY: the handler returns the event it was given, which AppKit keeps alive, or null to end it there.
    let monitor = unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(NSEventMask::ScrollWheel, &block) }?;
    Some(Watch { monitor })
}

/// Whether the event's point is on the page and not on something drawn over it.
fn is_over(page: &NSView, event: &NSEvent) -> bool {
    let over = || {
        let window = event.window(objc2::MainThreadMarker::new()?)?;
        if page.window().as_deref().map(|own| own as *const _) != Some(&*window as *const _) {
            return None;
        }
        let content = window.contentView()?;
        let location = event.locationInWindow();
        // SAFETY: on the main thread; the content view's superview is the window's frame view, whose coordinates
        // `hitTest:` takes.
        let point = unsafe { content.superview() }.map_or(location, |frame| frame.convertPoint_fromView(location, None));
        Some(content.hitTest(point)?.isDescendantOf(page))
    };
    over().unwrap_or(false)
}
