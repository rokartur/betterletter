//! ade's switch. The kit's has a white thumb, which is lost on the light track that a switch has in the dark while it
//! is on; here the thumb takes the colour that stands on the track.

use std::rc::Rc;

use gpui_kit::base::spring;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Colorize as _, ThemeStyled as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::motion::folding;

const WIDTH: f32 = 30.;
const HEIGHT: f32 = 20.;
const THUMB: f32 = 16.;
const INSET: f32 = 2.;

type Turned = Rc<dyn Fn(bool, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct Switch {
    id: ElementId,
    name: SharedString,
    on: bool,
    disabled: bool,
    tip: bool,
    turned: Turned,
}

/// A switch that tells `turned` what it was asked to become; `name` is what a screen reader calls it.
pub fn switch(id: impl Into<ElementId>, name: impl Into<SharedString>, on: bool, turned: impl Fn(bool, &mut Window, &mut App) + 'static) -> Switch {
    Switch { id: id.into(), name: name.into(), on, disabled: false, tip: false, turned: Rc::new(turned) }
}

impl Switch {
    pub fn disabled(mut self, disabled: bool) -> Switch {
        self.disabled = disabled;
        self
    }

    /// Shows the name under the pointer, for a switch without a text beside it.
    pub fn tip(mut self) -> Switch {
        self.tip = true;
        self
    }
}

impl RenderOnce for Switch {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let focus = window.use_keyed_state(self.id.clone(), cx, |_, cx| cx.focus_handle()).read(cx).clone();
        let ringed = focus.is_focused(window) && window.last_input_was_keyboard();
        let travel = cx.theme().motion_tokens().spring_move.with_travel(!self.disabled);
        let at = spring((self.id.clone(), "thumb"), if self.on { px(WIDTH - THUMB - 2. * INSET) } else { px(0.) }, travel, window, cx);
        let share = folding(ElementId::NamedChild(self.id.clone().into(), "on".into()), self.on, window, cx);
        let theme = cx.theme();
        let track = theme.switch.mix_oklab(theme.primary, 1. - share).opacity(if self.disabled { 0.5 } else { 1. });
        let thumb = theme.switch_thumb.mix_oklab(theme.primary_foreground, 1. - share);
        let (name, turned) = (self.name.clone(), self.turned);
        gpui_kit::base::Switch::new(self.id)
            .checked(self.on)
            .disabled(self.disabled)
            .accessibility_label(self.name)
            .track_focus(&focus)
            .on_change(move |on, _, window, cx| {
                // What the switch stands in is not clicked with it.
                cx.stop_propagation();
                turned(on, window, cx);
            })
            .when(self.tip, |this| this.tooltip(move |window, cx| Tooltip::new(name.clone()).build(window, cx)))
            .flex()
            .flex_none()
            .items_center()
            .w(px(WIDTH))
            .h(px(HEIGHT))
            .rounded_full()
            .bg(track)
            // A line of its own, so that the ring can be seen on a track that is off as well.
            .border_1()
            .border_color(transparent_black())
            .p(px(INSET - 1.))
            .when(ringed, |this| this.focus_ring_style(window, cx))
            .child(div().relative().left(at).size(px(THUMB)).flex_none().rounded_full().bg(thumb))
    }
}
