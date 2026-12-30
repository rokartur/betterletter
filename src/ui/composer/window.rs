//! A composer in a window of its own.

use betterletter_core::Draft;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{ActiveTheme as _, TitleBar, WindowExt as _, v_flex};
use gpui_kit::*;

use super::{Coming, Composer, ComposerEvent};
use crate::errors::explain;
use crate::{keys, ui};

pub struct ComposerWindow {
    composer: Entity<Composer>,
    _events: Subscription,
}

impl ComposerWindow {
    /// `heard` gets what happens in it; the window closes by itself when the message is on its way or thrown away.
    pub fn new(draft: Draft, along: Vec<Coming>, window: &mut Window, cx: &mut Context<ComposerWindow>, heard: impl Fn(&ComposerEvent, &mut App) + 'static) -> ComposerWindow {
        let composer = cx.new(|cx| Composer { alone: true, ..Composer::new(draft, along, true, window, cx) });
        let events = cx.subscribe_in(&composer, window, move |_, _, event: &ComposerEvent, window, cx| {
            match event {
                ComposerEvent::Sent(_) | ComposerEvent::Closed => window.remove_window(),
                ComposerEvent::Failed(error) => window.push_notification(Notification::error(explain(error)), cx),
                ComposerEvent::PopOut(..) => {}
            }
            heard(event, cx);
        });
        composer.update(cx, |composer, cx| composer.focus_first(window, cx));
        ComposerWindow { composer, _events: events }
    }
}

impl Render for ComposerWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<ComposerWindow>) -> impl IntoElement {
        let title = self.composer.read(cx).title(cx);
        window.set_window_title(&title);
        let bar = self.composer.update(cx, |composer, cx| composer.render_bar(cx).into_any_element());
        v_flex()
            .size_full()
            .bg(cx.theme().background)
            .on_action(|_: &keys::CloseWindow, window, _| window.remove_window())
            .child(TitleBar::new().h(ui::BAR).pr(ui::bar_end(cx)).border_0().bg(cx.theme().background).child(bar))
            .child(div().flex_1().min_h_0().child(self.composer.clone()))
    }
}
