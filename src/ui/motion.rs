//! What moves and how: parts that fold open and shut, and things that come and go. The timing is the theme's, and the
//! system's "Reduce motion" turns all of it off.

use std::collections::{HashMap, HashSet};
use std::hash::Hash;
use std::time::{Duration, Instant};

use gpui_kit::base::motion::TransitionId;
use gpui_kit::base::{Transition, transition};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

/// How open something is, from 0 to 1, on its way there or back. What asks for it in every frame, also while it is shut,
/// sees it open; asked for the first time it is where it should be already.
pub fn folding(id: impl Into<ElementId>, open: bool, window: &mut Window, cx: &mut App) -> f32 {
    let motion = cx.theme().motion_tokens();
    let policy = Transition::new(motion.duration_normal).easing(motion.easing_move.clone());
    transition(TransitionId::from(id.into()), if open { 1. } else { 0. }, policy, window, cx).clamp(0., 1.)
}

/// The same for a whole pane, which takes a little longer.
pub fn sliding(id: impl Into<ElementId>, open: bool, window: &mut Window, cx: &mut App) -> f32 {
    let motion = cx.theme().motion_tokens();
    let policy = Transition::new(motion.duration_slow).easing(motion.easing_move.clone());
    transition(TransitionId::from(id.into()), if open { 1. } else { 0. }, policy, window, cx).clamp(0., 1.)
}

/// How much something that floats over the rest is there. It goes faster than it came: what is dismissed is done with.
pub fn presence(id: impl Into<ElementId>, here: bool, window: &mut Window, cx: &mut App) -> f32 {
    let motion = cx.theme().motion_tokens();
    let policy = if here { Transition::new(motion.duration_normal).easing(motion.easing_enter.clone()) } else { Transition::new(motion.duration_fast).easing(motion.easing_exit.clone()) };
    transition(TransitionId::from(id.into()), if here { 1. } else { 0. }, policy, window, cx).clamp(0., 1.)
}

/// How far an icon has turned that tells of work going on, in turns: it turns while `busy`, and ends the turn it is in.
pub fn turning(id: impl Into<ElementId>, busy: bool, window: &mut Window, cx: &mut App) -> f32 {
    const TURN: f32 = 0.9;
    // Since when it turns, and once the work is over, with which turn it ends.
    let state = window.use_keyed_state(id, cx, |_, _| None::<(Instant, Option<f32>)>);
    let now = cx.background_executor().now();
    let (since, end) = match *state.read(cx) {
        Some((since, end)) => (since, end),
        None if busy && !cx.reduce_motion() => (now, None),
        None => return 0.,
    };
    let turns = now.saturating_duration_since(since).as_secs_f32() / TURN;
    let end = if busy { None } else { end.or(Some(turns.ceil())) };
    let over = end.is_some_and(|end| turns >= end) || cx.reduce_motion();
    state.update(cx, |state, _| *state = (!over).then_some((since, end)));
    if over {
        return 0.;
    }
    window.request_animation_frame();
    turns.fract()
}

/// How far what began at `since` has come by now, from 0 to 1.
pub fn done(since: Instant, takes: Duration, cx: &App) -> f32 {
    by(cx.background_executor().now(), since, takes, cx)
}

fn by(now: Instant, since: Instant, takes: Duration, cx: &App) -> f32 {
    let gone = now.saturating_duration_since(since);
    if cx.reduce_motion() || gone >= takes {
        return 1.;
    }
    cx.theme().motion_tokens().easing_move.sample(gone.as_secs_f32() / takes.as_secs_f32())
}

/// The same for what is being drawn: the next frame is asked for until it is there.
pub fn come(since: Instant, takes: Duration, window: &mut Window, cx: &App) -> f32 {
    let done = done(since, takes, cx);
    if done < 1. {
        window.request_animation_frame();
    }
    done
}

/// A part that is there at times: its place opens when it comes and closes when it has gone.
pub fn at_times(id: impl Into<ElementId>, part: Option<impl IntoElement>, window: &mut Window, cx: &mut App) -> Option<Reveal> {
    let id = id.into();
    let shown = folding(id.clone(), part.is_some(), window, cx);
    (part.is_some() || shown > 0.).then(|| match part {
        Some(part) => Reveal::fading(id, shown, part),
        None => Reveal::closing(id, shown),
    })
}

/// The same for a part that can still be drawn while it goes.
pub fn folded(id: impl Into<ElementId>, open: bool, part: impl IntoElement, window: &mut Window, cx: &mut App) -> Option<Reveal> {
    let id = id.into();
    let shown = folding(id.clone(), open, window, cx);
    (open || shown > 0.).then(|| Reveal::fading(id, shown, part))
}

/// What was there last, for as long as this is asked in every frame: a part that goes is drawn with it until it is gone.
pub fn last<T: Clone + 'static>(id: impl Into<ElementId>, value: Option<T>, window: &mut Window, cx: &mut App) -> Option<T> {
    let kept = window.use_keyed_state(id, cx, |_, _| None::<T>);
    if value.is_some() {
        kept.update(cx, |kept, _| kept.clone_from(&value));
        return value;
    }
    kept.read(cx).clone()
}

/// One of several things that come and go by themselves.
pub struct Place<K> {
    pub key: K,
    /// From 0 to 1.
    pub shown: f32,
    /// False for what has left: only its place is there, and closes.
    pub here: bool,
}

/// Several things that come and go one by one. What has left keeps its place, behind what it stood behind, until that
/// has closed. All that is there the first time is there at once.
pub fn places<K: Clone + Eq + Hash + 'static>(id: impl Into<ElementId>, keys: Vec<K>, window: &mut Window, cx: &mut App) -> Vec<Place<K>> {
    let (now, takes) = (cx.background_executor().now(), cx.theme().motion_tokens().duration_normal);
    let state = window.use_keyed_state(id, cx, |_, _| None::<Vec<Slot<K>>>);
    let slots = match state.read(cx) {
        None => keys.into_iter().map(|key| Slot { key, here: true, from: 1., since: None }).collect(),
        Some(slots) if slots.len() == keys.len() && slots.iter().zip(&keys).all(|(slot, key)| slot.here && slot.key == *key) => slots.clone(),
        Some(slots) => {
            let shown: Vec<f32> = slots.iter().map(|slot| slot.shown(now, takes, cx)).collect();
            merged(slots, &shown, keys, now)
        }
    };
    let places = slots.iter().map(|slot| Place { key: slot.key.clone(), shown: slot.shown(now, takes, cx), here: slot.here }).collect::<Vec<_>>();
    if places.iter().any(|place| place.shown < 1.) {
        window.request_animation_frame();
    }
    state.update(cx, |state, _| *state = Some(slots));
    places
}

/// A thing with its place. One that has left is still what it was last, to be drawn while it goes.
pub struct Kept<T> {
    pub thing: T,
    place: Place<ElementId>,
}

impl<T> Kept<T> {
    /// Its look in its place, which opens and closes downwards or to the side.
    pub fn show(self, axis: Axis, look: impl IntoElement) -> Reveal {
        let Place { key, shown, here } = self.place;
        // What leaves is a picture of what was there.
        let cover = (!here).then(|| div().absolute().inset_0().occlude());
        let look = div().relative().when(axis == Axis::Vertical, |this| this.w_full()).opacity(shown).child(look).children(cover);
        Reveal { axis, ..Reveal::new(key, shown, look) }
    }
}

/// The same with the things themselves.
pub fn kept<T: Clone + 'static>(id: impl Into<ElementId>, things: Vec<(ElementId, T)>, window: &mut Window, cx: &mut App) -> Vec<Kept<T>> {
    let id = id.into();
    let places = places(id.clone(), things.iter().map(|(key, _)| key.clone()).collect(), window, cx);
    window.use_keyed_state(id, cx, |_, _| HashMap::<ElementId, T>::new()).update(cx, |last, _| {
        last.extend(things);
        last.retain(|key, _| places.iter().any(|place| place.key == *key));
        places.into_iter().filter_map(|place| Some(Kept { thing: last.get(&place.key)?.clone(), place })).collect()
    })
}

/// A thing that is there or has left, and since when.
#[derive(Clone, Debug, PartialEq)]
struct Slot<K> {
    key: K,
    here: bool,
    /// How much of it there was when that changed.
    from: f32,
    since: Option<Instant>,
}

impl<K> Slot<K> {
    fn shown(&self, now: Instant, takes: Duration, cx: &App) -> f32 {
        let to = if self.here { 1. } else { 0. };
        self.since.map_or(to, |since| self.from + (to - self.from) * by(now, since, takes, cx))
    }
}

/// The things that are there `now`, among them those that left and still show.
fn merged<K: Clone + Eq + Hash>(old: &[Slot<K>], shown: &[f32], keys: Vec<K>, now: Instant) -> Vec<Slot<K>> {
    let stay: HashSet<&K> = keys.iter().collect();
    let places: HashMap<&K, usize> = old.iter().enumerate().map(|(at, slot)| (&slot.key, at)).collect();
    // What leaves, by what it stood behind.
    let mut leaving: HashMap<Option<&K>, Vec<Slot<K>>> = HashMap::new();
    let mut last = None;
    for (slot, shown) in old.iter().zip(shown) {
        if stay.contains(&slot.key) {
            last = Some(&slot.key);
        } else if *shown > 0. {
            leaving.entry(last).or_default().push(if slot.here { Slot { here: false, from: *shown, since: Some(now), ..slot.clone() } } else { slot.clone() });
        }
    }
    let mut slots = leaving.remove(&None).unwrap_or_default();
    for key in &keys {
        slots.push(match places.get(key) {
            Some(at) if old[*at].here => old[*at].clone(),
            Some(at) => Slot { here: true, from: shown[*at], since: Some(now), ..old[*at].clone() },
            None => Slot { key: key.clone(), here: true, from: 0., since: Some(now) },
        });
        slots.extend(leaving.remove(&Some(key)).unwrap_or_default());
    }
    slots
}

/// Where rows of one height are while some of them come or go: the top of each and how much of it shows, and how high
/// all of it is. Those that do so together open and close as one block, from its end.
pub fn strips<K>(places: &[Place<K>], row: Pixels) -> (Vec<(Pixels, Pixels)>, Pixels) {
    let mut strips = Vec::with_capacity(places.len());
    let mut top = px(0.);
    for block in places.chunk_by(|one, next| one.shown < 1. && one.shown == next.shown && one.here == next.here) {
        let whole = row * block.len() as f32 * block[0].shown;
        for at in 0..block.len() {
            let start = (row * at as f32).min(whole);
            strips.push((top + start, (whole - start).min(row)));
        }
        top += whole;
    }
    (strips, top)
}

/// A part that folds open and shut: its child at its own height, or width, cut off where it has got to. Open, the child
/// is laid out as if this were not here, so what was always open takes its place in the first frame. What is shut and
/// stays so should not be drawn at all.
pub struct Reveal {
    id: ElementId,
    axis: Axis,
    shown: f32,
    /// Where there is too little room, how readily it takes less, and how much it needs.
    gives: Option<(f32, Pixels)>,
    /// None when only its place is left, which closes.
    child: Option<AnyElement>,
}

/// The size of the child when it was measured last.
#[derive(Clone, Copy, Default)]
struct Natural(Option<Size<Pixels>>);

impl Reveal {
    pub fn new(id: impl Into<ElementId>, shown: f32, child: impl IntoElement) -> Reveal {
        Reveal { child: Some(child.into_any_element()), ..Reveal::closing(id, shown) }
    }

    /// The place of what has gone.
    pub fn closing(id: impl Into<ElementId>, shown: f32) -> Reveal {
        Reveal { id: id.into(), axis: Axis::Vertical, shown, gives: None, child: None }
    }

    /// The same, growing solid as it opens.
    pub fn fading(id: impl Into<ElementId>, shown: f32, child: impl IntoElement) -> Reveal {
        Reveal::new(id, shown, div().w_full().opacity(shown).child(child))
    }

    /// Opens to the side and not downwards.
    pub fn sideways(mut self) -> Reveal {
        self.axis = Axis::Horizontal;
        self
    }

    /// For a child that scrolls: where not everything fits it gives way, `readily` times as much as the rest, down to
    /// `least`.
    pub fn giving(mut self, readily: f32, least: Pixels) -> Reveal {
        self.gives = Some((readily, least));
        self
    }

    fn remember(&self, id: Option<&GlobalElementId>, size: Size<Pixels>, window: &mut Window) -> bool {
        window.with_element_state(id.expect("a reveal has an id"), |natural: Option<Natural>, _| (natural.unwrap_or_default().0 != Some(size), Natural(Some(size))))
    }
}

impl Element for Reveal {
    /// Whether the child is laid out with everything around it.
    type RequestLayoutState = bool;
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(&mut self, id: Option<&GlobalElementId>, _: Option<&InspectorElementId>, window: &mut Window, cx: &mut App) -> (LayoutId, bool) {
        let mut style = Style { flex_shrink: 0., ..Style::default() };
        if self.axis == Axis::Vertical {
            style.size.width = relative(1.).into();
        }
        if let Some((readily, least)) = self.gives {
            (style.flex_shrink, style.min_size.height) = (readily, (least * self.shown).into());
            (style.display, style.flex_direction) = (Display::Flex, FlexDirection::Column);
        }
        if self.shown >= 1.
            && let Some(child) = &mut self.child
        {
            let child = child.request_layout(window, cx);
            return (window.request_layout(style, [child], cx), true);
        }
        let natural = window.with_element_state(id.expect("a reveal has an id"), |natural: Option<Natural>, _| {
            let natural = natural.unwrap_or_default();
            (natural.0, natural)
        });
        let natural = natural.unwrap_or_default();
        match self.axis {
            Axis::Vertical => style.size.height = (natural.height * self.shown).into(),
            Axis::Horizontal => style.size = size((natural.width * self.shown).into(), natural.height.into()),
        }
        (window.request_layout(style, None, cx), false)
    }

    fn prepaint(&mut self, id: Option<&GlobalElementId>, _: Option<&InspectorElementId>, bounds: Bounds<Pixels>, flows: &mut bool, window: &mut Window, cx: &mut App) {
        if *flows {
            self.remember(id, bounds.size, window);
        }
        let Some(child) = &mut self.child else { return };
        if *flows {
            child.prepaint(window, cx);
            return;
        }
        let room = match self.axis {
            Axis::Vertical => size(AvailableSpace::Definite(bounds.size.width), AvailableSpace::MinContent),
            Axis::Horizontal => size(AvailableSpace::MaxContent, AvailableSpace::MinContent),
        };
        let measured = child.layout_as_root(room, window, cx);
        // Also while nothing shows of it yet: what is not drawn cannot take the keyboard, and what opens may want it.
        window.with_content_mask(Some(ContentMask { bounds }), |window| child.prepaint_at(bounds.origin, window, cx));
        if self.remember(id, measured, window) {
            window.request_animation_frame();
        }
    }

    fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, bounds: Bounds<Pixels>, flows: &mut bool, _: &mut (), window: &mut Window, cx: &mut App) {
        let Some(child) = &mut self.child else { return };
        if *flows {
            child.paint(window, cx);
        } else {
            window.with_content_mask(Some(ContentMask { bounds }), |window| child.paint(window, cx));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use gpui_kit::px;

    use super::{Place, Slot, merged, strips};

    fn slot(key: char, here: bool, from: f32, since: Option<Instant>) -> Slot<char> {
        Slot { key, here, from, since }
    }

    #[test]
    fn what_has_left_stays_behind_its_neighbour_until_it_is_gone() {
        let now = Instant::now();
        let old = [slot('a', true, 1., None), slot('b', true, 1., None), slot('c', true, 1., None)];
        let left = merged(&old, &[1., 1., 1.], vec!['a', 'c'], now);
        assert_eq!(left, [slot('a', true, 1., None), slot('b', false, 1., Some(now)), slot('c', true, 1., None)]);
        assert_eq!(merged(&left, &[1., 0., 1.], vec!['a', 'c'], now), [slot('a', true, 1., None), slot('c', true, 1., None)]);
        let first = merged(&old, &[1., 1., 1.], vec!['b', 'c'], now);
        assert_eq!(first.iter().map(|slot| (slot.key, slot.here)).collect::<Vec<_>>(), [('a', false), ('b', true), ('c', true)]);
    }

    #[test]
    fn what_comes_back_goes_on_from_where_it_was() {
        let (then, now) = (Instant::now(), Instant::now() + Duration::from_millis(50));
        let old = [slot('a', true, 1., None), slot('b', false, 1., Some(then))];
        assert_eq!(merged(&old, &[1., 0.4], vec!['a', 'b', 'd'], now), [slot('a', true, 1., None), slot('b', true, 0.4, Some(now)), slot('d', true, 0., Some(now))]);
        assert_eq!(merged(&old, &[1., 0.4], vec!['a'], now)[1], old[1]);
    }

    #[test]
    fn rows_that_go_together_close_from_the_last_one() {
        let place = |shown| Place { key: (), shown, here: shown == 1. };
        let (rows, whole) = strips(&[place(1.), place(0.5), place(0.5), place(0.5), place(1.)], px(10.));
        assert_eq!(rows, [(px(0.), px(10.)), (px(10.), px(10.)), (px(20.), px(5.)), (px(25.), px(0.)), (px(25.), px(10.))]);
        assert_eq!(whole, px(35.));
    }
}
