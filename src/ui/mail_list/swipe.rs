//! Two fingers across a line on a trackpad: to the left they bring out what puts it away, to the right what marks it as
//! read. Pulled far enough it is done at once, else the button waits for a click.

use std::time::{Duration, Instant};

use betterletter_core::{Raise, Role as Purpose};
use gpui_kit::component::{ActiveTheme as _, Icon, StyledExt as _, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::rows::{self, Line};
use super::{MailList, MailListEvent};
use crate::acts::Act;
use crate::post::Post;
use crate::settings::Settings;
use crate::tr;
use crate::ui;
use crate::ui::icons::AppIcon;

/// How far a line stays pulled while the button beside it waits: with the name under its icon, and in columns, where
/// there is room for the icon alone.
const OPEN: f32 = 96.;
const NARROW: f32 = 52.;
/// How far it is pulled before letting go does it at once: half its width, but no further than this.
const FAR: f32 = 200.;
/// What is free between the line and the button.
const GAP: f32 = 4.;
/// What two fingers move by before it is clear where they go.
const SLOP: f32 = 4.;
/// A pause this long ends a movement where the system does not say when the fingers go.
const PAUSE: Duration = Duration::from_millis(120);
/// Fingers that stood still before they went did not throw the line.
const STILL: Duration = Duration::from_millis(60);
/// How long the speed at the end carries it on, in seconds.
const THROW: f32 = 0.12;

/// What a scroll event is about.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Means {
    /// The list, as ever.
    List,
    /// The line under the pointer goes to a side, for the `first` time in this movement or further.
    Pull { first: bool, by: f32 },
    /// The fingers let go of the line.
    LetGo,
    /// The momentum a system adds after that, which is not for the list either.
    Nobody,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Way {
    #[default]
    Up,
    /// The fingers are down, and it is not clear yet where they go.
    Down {
        x: f32,
        y: f32,
    },
    Along,
    Across,
    /// They are up again after a swipe.
    After,
}

/// Tells swipes from scrolling.
#[derive(Default)]
pub struct Fingers {
    way: Way,
    last: Option<Instant>,
    /// The system says when they come and go.
    told: bool,
    /// In pixels a second.
    speed: f32,
}

impl Fingers {
    fn feed(&mut self, delta: Point<Pixels>, phase: TouchPhase, now: Instant) -> Means {
        let (x, y) = (f32::from(delta.x), f32::from(delta.y));
        let since = self.last.replace(now).map_or(Duration::MAX, |last| now.saturating_duration_since(last));
        match phase {
            TouchPhase::Started => (self.way, self.told) = (Way::Down { x: 0., y: 0. }, true),
            TouchPhase::Ended | TouchPhase::Cancelled => {
                if since > STILL {
                    self.speed = 0.;
                }
                let swiped = self.way == Way::Across;
                self.way = if swiped { Way::After } else { Way::Up };
                return if swiped { Means::LetGo } else { Means::List };
            }
            TouchPhase::Moved => {
                let ends = matches!(self.way, Way::Up | Way::After) || !self.told;
                if since > PAUSE && ends {
                    (self.way, self.told) = (Way::Down { x: 0., y: 0. }, false);
                }
            }
        }
        match self.way {
            Way::Down { x: before, y: down } => {
                let (x, y) = (before + x, down + y);
                self.way = if x.abs().max(y.abs()) < SLOP {
                    Way::Down { x, y }
                } else if x.abs() > y.abs() * 1.5 {
                    Way::Across
                } else {
                    Way::Along
                };
                self.speed = 0.;
                if self.way == Way::Across { Means::Pull { first: true, by: x } } else { Means::List }
            }
            Way::Across => {
                let speed = x / since.as_secs_f32().clamp(0.004, 1.);
                self.speed += (speed - self.speed) * 0.4;
                Means::Pull { first: false, by: x }
            }
            Way::After => Means::Nobody,
            Way::Up | Way::Along => Means::List,
        }
    }

    /// The pointer moves, or the pause was long enough: the fingers cannot be across a line any more.
    fn lift(&mut self, told: bool) -> bool {
        let lifted = self.way == Way::Across && self.told == told;
        if lifted {
            (self.way, self.speed) = (Way::After, 0.);
        }
        lifted
    }
}

/// Where a line goes once it is let go of.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Rest {
    Shut,
    Open,
    Done,
}

/// `by` is how far it was pulled, `speed` how fast it still goes, `far` from where on it is done, `open` the room of the
/// button.
fn rest(by: f32, speed: f32, far: f32, open: f32) -> Rest {
    let carried = by + speed * THROW;
    if by * carried <= 0. || carried.abs() < open * 0.5 {
        Rest::Shut
    } else if carried.abs() >= far && by.abs() >= far * 0.6 {
        Rest::Done
    } else {
        Rest::Open
    }
}

/// A line that was pulled, on its way since it was let go of.
pub struct Swipe {
    key: i64,
    from: f32,
    to: f32,
    /// None while it is held, and while it stands open.
    since: Option<Instant>,
    wide: f32,
    far: bool,
    /// Whether it was unread when the button did what it says, which it keeps saying while it goes.
    was: Option<bool>,
}

/// Where such a line is drawn.
#[derive(Clone, Copy)]
pub struct Swiped {
    pub key: i64,
    /// To the right, or below zero to the left.
    pub by: f32,
    pub far: bool,
    was: Option<bool>,
}

/// What a line pulled to a side is for.
struct Deed {
    act: Act,
    icon: AppIcon,
    name: SharedString,
    ground: Hsla,
    ink: Hsla,
    /// The line goes with it, if nothing is asked first.
    leaves: bool,
}

fn deed(line: &Line, right: bool, was: Option<bool>, cx: &App) -> Option<Deed> {
    let (theme, conversation) = (cx.theme(), &line.conversation);
    let role = Post::of(cx).read(cx).folder(conversation.folder).and_then(|folder| folder.role);
    if right {
        // What the user writes themselves is neither read nor unread.
        let unread = was.unwrap_or(conversation.unread);
        let (icon, name) = if unread { (AppIcon::MailOpen, tr!("swipe.read")) } else { (AppIcon::Mail, tr!("swipe.unread")) };
        let deed = Deed { act: Act::Read(unread), icon, name, ground: theme.info, ink: theme.info_foreground, leaves: false };
        return (role != Some(Purpose::Drafts)).then_some(deed);
    }
    if let Some((_, Raise::FollowUp)) = conversation.raised {
        return Some(Deed { act: Act::Lower, icon: AppIcon::BellMinus, name: tr!("swipe.no_follow_up"), ground: theme.warning, ink: theme.warning_foreground, leaves: true });
    }
    let (red, white) = (theme.danger, theme.danger_foreground);
    Some(match Act::discard(cx) {
        _ if role == Some(Purpose::Trash) => Deed { act: Act::Trash, icon: AppIcon::Trash, name: tr!("swipe.delete"), ground: red, ink: white, leaves: false },
        // What is in the archive is put away further.
        Act::Archive if role != Some(Purpose::Archive) => Deed { act: Act::Archive, icon: AppIcon::Archive, name: tr!("swipe.archive"), ground: theme.info, ink: theme.info_foreground, leaves: true },
        _ => Deed { act: Act::Trash, icon: AppIcon::Trash, name: tr!("swipe.trash"), ground: red, ink: white, leaves: true },
    })
}

fn open(cx: &App) -> f32 {
    if cx.global::<Settings>().compact { NARROW } else { OPEN }
}

/// The button beside a line that is pulled, as wide as the line has made room for it. `inset` is where the line starts.
pub fn button(line: &Line, swiped: Swiped, inset: Pixels, list: &WeakEntity<MailList>, window: &mut Window, cx: &mut App) -> Option<impl IntoElement + use<>> {
    let (key, right) = (swiped.key, swiped.by > 0.);
    let deed = deed(line, right, swiped.was, cx)?;
    let far = ui::motion::folding(("swiped-far", key as u64), swiped.far, window, cx);
    let wide = (swiped.by.abs() - GAP).max(0.);
    let flat = cx.global::<Settings>().compact;
    let label = (!flat).then(|| div().text_size(px(11.)).line_height(px(14.)).font_medium().whitespace_nowrap().child(deed.name.clone()));
    let content = v_flex().flex_none().items_center().gap_1().opacity((wide / open(cx)).min(1.)).child(Icon::new(deed.icon).size(px(16. + 3. * far))).children(label);
    let list = list.clone();
    Some(
        v_flex()
            .id("swiped")
            .role(Role::Button)
            .aria_label(deed.name)
            .absolute()
            .top_px()
            .bottom_px()
            .map(|this| if right { this.left(inset) } else { this.right(rows::SIDE) })
            .w(px(wide))
            .overflow_hidden()
            .items_center()
            .justify_center()
            .rounded(if flat { px(6.) } else { cx.theme().radius })
            .bg(deed.ground)
            .text_color(deed.ink)
            .child(content)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                let _ = list.update(cx, |list, cx| list.do_swiped(key, right, cx));
            }),
    )
}

impl MailList {
    /// Hears a scroll event over the rows in `bounds` before the list does. True when it is not for the list.
    pub(super) fn swipe(&mut self, event: &ScrollEvent, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut Context<MailList>) -> bool {
        // A wheel with notches only scrolls.
        let ScrollDelta::Pixels(delta) = event.delta else { return false };
        match self.fingers.feed(delta, event.touch_phase, cx.background_executor().now()) {
            Means::List => {
                if !delta.y.is_zero() {
                    self.shut_swipes(None, cx);
                }
                return false;
            }
            Means::Pull { first, by } => {
                if first && !self.grab(event.position, bounds, cx) {
                    self.fingers.way = Way::After;
                    return true;
                }
                self.pull_aside(by, cx);
                if !self.fingers.told {
                    self.lifting = cx.spawn_in(window, async move |this, cx| {
                        cx.background_executor().timer(PAUSE).await;
                        let _ = this.update(cx, |this, cx| {
                            if this.fingers.lift(false) {
                                this.let_go(cx);
                            }
                        });
                    });
                }
            }
            Means::LetGo => self.let_go(cx),
            Means::Nobody => {}
        }
        true
    }

    /// Takes hold of the line at `position`.
    fn grab(&mut self, position: Point<Pixels>, bounds: Bounds<Pixels>, cx: &mut Context<MailList>) -> bool {
        let state = self.state.read(cx);
        let y = position.y - bounds.top() - state.scroll_handle().base_handle().offset().y;
        let at = state.delegate().at(y, rows::height(cx)).filter(|(_, inside)| *inside >= px(0.));
        let Some((key, _)) = at.filter(|_| self.motion.is_none()) else { return false };
        self.shut_swipes(Some(key), cx);
        let (from, wide) = (self.swiped(key, cx), f32::from(bounds.size.width));
        self.swipes.retain(|swipe| swipe.key != key);
        self.swipes.push(Swipe { key, from, to: from, since: None, wide, far: false, was: None });
        true
    }

    /// How far a line is pulled now.
    fn swiped(&self, key: i64, cx: &App) -> f32 {
        let takes = cx.theme().motion_tokens().duration_normal;
        self.swipes.iter().find(|swipe| swipe.key == key).map_or(0., |swipe| swipe.from + (swipe.to - swipe.from) * swipe.since.map_or(1., |since| ui::motion::done(since, takes, cx)))
    }

    /// Pulls the line held last further.
    fn pull_aside(&mut self, by: f32, cx: &mut Context<MailList>) {
        let rows = self.state.read(cx).delegate();
        let Some(swipe) = self.swipes.last_mut() else { return };
        let Some(line) = rows.find(swipe.key).and_then(|ix| rows.line(ix)) else { return };
        let room = |right: bool| if deed(line, right, None, cx).is_some() { swipe.wide } else { 0. };
        swipe.from = (swipe.from + by).clamp(-room(false), room(true));
        swipe.to = swipe.from;
        let far = swipe.from.abs() >= FAR.min(swipe.wide * 0.5);
        if std::mem::replace(&mut swipe.far, far) != far {
            tick();
        }
        cx.notify();
    }

    fn let_go(&mut self, cx: &mut Context<MailList>) {
        let (speed, open) = (self.fingers.speed, open(cx));
        let Some(swipe) = self.swipes.last_mut() else { return };
        let (key, right) = (swipe.key, swipe.from > 0.);
        swipe.since = Some(cx.background_executor().now());
        match rest(swipe.from, speed, FAR.min(swipe.wide * 0.5), open) {
            Rest::Done => return self.do_swiped(key, right, cx),
            Rest::Open => swipe.to = open.copysign(swipe.from),
            Rest::Shut => swipe.to = 0.,
        }
        swipe.far = false;
        cx.notify();
    }

    /// Does what the button beside a line says.
    fn do_swiped(&mut self, key: i64, right: bool, cx: &mut Context<MailList>) {
        let at = self.swiped(key, cx);
        let rows = self.state.read(cx).delegate();
        let Some(line) = rows.find(key).and_then(|ix| rows.line(ix)).cloned() else { return };
        let Some(deed) = deed(&line, right, None, cx) else { return };
        if let Some(swipe) = self.swipes.iter_mut().find(|swipe| swipe.key == key) {
            let gone = if right { swipe.wide } else { -swipe.wide };
            (swipe.from, swipe.to, swipe.since) = (at, if deed.leaves { gone } else { 0. }, Some(cx.background_executor().now()));
            swipe.was = Some(line.conversation.unread);
        }
        cx.emit(MailListEvent::Act(deed.act, vec![line.conversation.clone()]));
        cx.notify();
    }

    /// Lets the pulled lines go back, all but one.
    pub(super) fn shut_swipes(&mut self, but: Option<i64>, cx: &mut Context<MailList>) {
        let now = cx.background_executor().now();
        for at in 0..self.swipes.len() {
            let (key, to) = (self.swipes[at].key, self.swipes[at].to);
            if Some(key) != but && to != 0. {
                let from = self.swiped(key, cx);
                let swipe = &mut self.swipes[at];
                (swipe.from, swipe.to, swipe.since, swipe.far) = (from, 0., Some(now), false);
                cx.notify();
            }
        }
    }

    /// The pointer moves, which it cannot while two fingers pull a line: they left without a word.
    pub(super) fn pointer_moved(&mut self, cx: &mut Context<MailList>) {
        if self.fingers.lift(true) {
            self.let_go(cx);
        }
    }

    /// Tells the rows where the pulled lines are by now. A line that went away and is there still comes back.
    pub(super) fn place_swipes(&mut self, window: &mut Window, cx: &mut Context<MailList>) {
        if self.swipes.is_empty() {
            return;
        }
        let (now, takes) = (cx.background_executor().now(), cx.theme().motion_tokens().duration_normal);
        let (rows, moving) = (self.state.read(cx).delegate(), self.motion.is_some());
        self.swipes.retain_mut(|swipe| {
            let there = rows.find(swipe.key).is_some();
            if swipe.since.is_some_and(|since| ui::motion::done(since, takes, cx) >= 1.) {
                if there && swipe.to.abs() >= swipe.wide {
                    (swipe.from, swipe.to, swipe.since, swipe.far) = (swipe.to, 0., Some(now), false);
                } else {
                    (swipe.from, swipe.since) = (swipe.to, None);
                }
            }
            // Pulled back to where it was it is a line like any other, once nobody holds it.
            let shut = swipe.since.is_none() && swipe.to == 0. && self.fingers.way != Way::Across;
            !shut && (there || moving)
        });
        let placed: Vec<Swiped> = self.swipes.iter().map(|swipe| Swiped { key: swipe.key, by: self.swiped(swipe.key, cx), far: swipe.far, was: swipe.was }).collect();
        if self.swipes.iter().any(|swipe| swipe.since.is_some()) {
            window.request_animation_frame();
        }
        self.state.update(cx, |state, cx| {
            state.delegate_mut().swiped = placed;
            cx.notify();
        });
    }
}

/// The trackpad answers when the line is pulled far enough, and when it is not any more.
#[cfg(target_os = "macos")]
fn tick() {
    use objc2_app_kit::{NSHapticFeedbackManager, NSHapticFeedbackPattern, NSHapticFeedbackPerformanceTime, NSHapticFeedbackPerformer as _};
    NSHapticFeedbackManager::defaultPerformer().performFeedbackPattern_performanceTime(NSHapticFeedbackPattern::Alignment, NSHapticFeedbackPerformanceTime::Now);
}

#[cfg(not(target_os = "macos"))]
fn tick() {}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use gpui_kit::{TouchPhase, point, px};

    use super::{Fingers, Means, Rest, rest};

    /// What a row of events means, each 10 ms after the one before it.
    fn means(fingers: &mut Fingers, from: Instant, events: &[(f32, f32, TouchPhase)]) -> Vec<Means> {
        events.iter().enumerate().map(|(at, (x, y, phase))| fingers.feed(point(px(*x), px(*y)), *phase, from + Duration::from_millis(10 * at as u64))).collect()
    }

    #[test]
    fn a_swipe_starts_sideways_and_takes_the_momentum_after_it() {
        use TouchPhase::*;
        let (mut fingers, now) = (Fingers::default(), Instant::now());
        let events = [(0., 0., Started), (-2., 0., Moved), (-6., 1., Moved), (-20., 9., Moved), (0., 0., Ended), (-14., 0., Moved), (-3., 0., Moved)];
        let pull = |first, by| Means::Pull { first, by };
        assert_eq!(means(&mut fingers, now, &events), [Means::List, Means::List, pull(true, -8.), pull(false, -20.), Means::LetGo, Means::Nobody, Means::Nobody]);
        assert!(fingers.speed < -100.);
        // The next movement is a new one, also right after.
        assert_eq!(means(&mut fingers, now + Duration::from_millis(80), &[(0., -9., Started), (-30., -5., Moved), (0., 0., Ended), (-9., -3., Moved)]), [Means::List; 4]);
    }

    #[test]
    fn a_pause_ends_a_movement_only_where_nobody_says_when_it_ends() {
        let (mut fingers, now) = (Fingers::default(), Instant::now());
        let later = |ms: u64| now + Duration::from_millis(ms);
        let moved = |fingers: &mut Fingers, x: f32, y: f32, at: Instant| fingers.feed(point(px(x), px(y)), TouchPhase::Moved, at);
        assert_eq!(moved(&mut fingers, 0., 9., now), Means::List);
        assert_eq!(moved(&mut fingers, 30., 0., later(20)), Means::List, "still the same scroll");
        assert_eq!(moved(&mut fingers, 30., 0., later(300)), Means::Pull { first: true, by: 30. });
        assert!(!fingers.lift(true) && fingers.lift(false));
        // Fingers that rest on a trackpad still hold the line.
        fingers.feed(point(px(9.), px(0.)), TouchPhase::Started, later(600));
        assert_eq!(moved(&mut fingers, 5., 0., later(5000)), Means::Pull { first: false, by: 5. });
        assert!(!fingers.lift(false) && fingers.lift(true));
    }

    #[test]
    fn a_line_goes_where_it_was_pulled_or_thrown() {
        let to = |by: f32, speed: f32| rest(by, speed, 180., 96.);
        assert_eq!([to(20., 0.), to(60., 0.), to(-60., 0.), to(-190., 0.)], [Rest::Shut, Rest::Open, Rest::Open, Rest::Done]);
        // A short throw opens, a long one does it, and one the other way shuts.
        assert_eq!([to(30., 600.), to(120., 900.), to(40., 2000.), to(90., -800.)], [Rest::Open, Rest::Done, Rest::Open, Rest::Shut]);
    }
}
