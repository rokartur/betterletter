//! Toasts with more in them than words: something before the text, level with the button after it, and the time that is
//! left to take something back.

use std::time::{Duration, Instant};

use gpui_kit::component::notification::Notification;
use gpui_kit::component::progress::ProgressCircle;
use gpui_kit::component::{ActiveTheme as _, h_flex};
use gpui_kit::*;

/// Where toasts end at the bottom of a window, and where they do while a message is written there: over its buttons.
const EDGE: Pixels = px(16.);
const OVER_COMPOSER: Pixels = px(100.);

/// A toast with `media` before its text. The kit would hang an icon at the top of a toast that a button makes higher.
pub fn toast(text: impl Into<SharedString>, media: impl Fn(&mut Window, &mut App) -> AnyElement + 'static) -> Notification {
    let text = text.into();
    Notification::new().content(move |_, window, cx| {
        let media = div().flex_none().child(media(window, cx));
        h_flex().w_full().gap_3().child(media).child(div().flex_1().min_w_0().text_sm().line_height(rems(1.25)).child(text.clone())).into_any_element()
    })
}

/// Lifts the toasts over the buttons of a message being written, or lets them down again.
pub fn make_room(composer: bool, cx: &mut App) {
    let bottom = if composer { OVER_COMPOSER } else { EDGE };
    if cx.theme().notification.margins.bottom != bottom {
        gpui_kit::component::Theme::update(cx, |theme| theme.notification.margins.bottom = bottom);
    }
}

/// The seconds that are left, in a ring that empties with them.
pub struct Countdown {
    end: Instant,
    whole: Duration,
    _ticking: Task<()>,
}

impl Countdown {
    pub fn new(whole: Duration, cx: &mut Context<Countdown>) -> Countdown {
        let end = Instant::now() + whole;
        let ticking = cx.spawn(async move |this, cx| {
            while Instant::now() < end {
                // To the next whole second: the clock would drift off it otherwise.
                let left = end.saturating_duration_since(Instant::now());
                let rest = Duration::from_nanos((left.as_nanos() % 1_000_000_000) as u64);
                cx.background_executor().timer(rest.max(Duration::from_millis(20))).await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    return;
                }
            }
        });
        Countdown { end, whole, _ticking: ticking }
    }
}

impl Render for Countdown {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Countdown>) -> impl IntoElement {
        let left = self.end.saturating_duration_since(Instant::now()).as_secs_f32().ceil();
        let theme = cx.theme();
        let share = left / self.whole.as_secs_f32().max(1.) * 100.;
        ProgressCircle::new("left")
            .size(px(24.))
            .color(theme.foreground)
            .value(share)
            .child(div().text_size(px(10.)).font_weight(FontWeight::MEDIUM).text_color(theme.foreground).child(format!("{left:.0}")))
    }
}
