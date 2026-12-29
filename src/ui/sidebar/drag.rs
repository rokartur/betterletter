//! How rows of the sidebar get to other places. Under a drag a line shows where a row would stand between others, the
//! list goes by when it is held at an edge, and what is folded away opens when it rests on that.

use std::time::{Duration, Instant};

use betterletter_core::{AccountId, FolderId, Place, SmartId};
use gpui_kit::*;

use super::rows::{Fold, Heading, Key, Row, Spot, Stand};
use super::{INDENT, Moved, Sidebar};
use crate::settings::{self, Settings};
use crate::ui::CONTROL;
use crate::ui::mail_list::Dragging;

/// How near its edge the list starts to go by, and how far it goes in a second at the very edge.
const EDGE: Pixels = px(36.);
const PULL: f32 = 620.;
/// How long a drag rests on something folded before that opens.
const REST: Duration = Duration::from_millis(700);

/// What a drop would do.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Aim {
    /// It goes into what this row is.
    Into(Key),
    /// It stands between two rows: over the one with this key, or at the end, and so many folders deep.
    Between { over: Option<Key>, depth: usize, order: Order },
}

/// How things would follow each other then.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Order {
    Accounts(Vec<AccountId>),
    Smarts(Vec<SmartId>),
    Favourites(Vec<Place>),
    /// Folders beside each other, and the one they are in.
    Folders(Option<FolderId>, Vec<FolderId>),
}

/// A drag over the list.
pub(super) struct Drag {
    /// The row that is dragged; None for conversations.
    row: Option<Row>,
    at: Point<Pixels>,
    list: Bounds<Pixels>,
    aim: Option<Aim>,
    /// When the list went by last.
    pulled: Option<Instant>,
    /// What opens when the drag stays on it.
    rest: Option<(Key, Task<()>)>,
}

/// `now` with `moved` right before or after `on`; None when it stands there already.
fn beside<T: Clone + PartialEq>(now: Vec<T>, moved: &T, on: &T, after: bool) -> Option<Vec<T>> {
    let mut order: Vec<T> = now.iter().filter(|own| *own != moved).cloned().collect();
    let to = order.iter().position(|own| own == on)? + usize::from(after);
    order.insert(to, moved.clone());
    (order != now).then_some(order)
}

fn accounts(rows: &[Row]) -> Vec<AccountId> {
    rows.iter().filter_map(|row| if let Row::Heading(Heading::Account { id, .. }) = row { Some(*id) } else { None }).collect()
}

fn smarts(rows: &[Row]) -> Vec<SmartId> {
    rows.iter().filter_map(|row| if let Row::Spot(Spot { place: Place::Smart(id), favourite: false, .. }) = row { Some(*id) } else { None }).collect()
}

fn favourites(rows: &[Row]) -> Vec<Place> {
    rows.iter().filter_map(|row| if let Row::Spot(Spot { favourite: true, place, .. }) = row { Some(place.clone()) } else { None }).collect()
}

/// The folders right in another one, or in none, that have no place of their own.
fn folders(rows: &[Row], account: AccountId, parent: Option<FolderId>) -> Vec<FolderId> {
    let inside = |stand: &Stand| stand.account == account && !stand.fixed && stand.over.first().copied() == parent;
    rows.iter().filter_map(|row| if let Row::Spot(Spot { folder: Some(id), stand: Some(stand), .. }) = row { inside(stand).then_some(*id) } else { None }).collect()
}

/// The order with a row one step further down, or up, among those it stands with.
pub(super) fn step(rows: &[Row], moved: &Row, down: bool) -> Option<Order> {
    fn shifted<T: PartialEq>(mut order: Vec<T>, moved: &T, down: bool) -> Option<Vec<T>> {
        let at = order.iter().position(|own| own == moved)?;
        let to = if down { at + 1 } else { at.checked_sub(1)? };
        (to < order.len()).then(|| order.swap(at, to))?;
        Some(order)
    }
    match moved {
        Row::Heading(Heading::Account { id, .. }) => shifted(accounts(rows), id, down).map(Order::Accounts),
        Row::Spot(Spot { favourite: true, place, .. }) => shifted(favourites(rows), place, down).map(Order::Favourites),
        Row::Spot(Spot { place: Place::Smart(id), .. }) => shifted(smarts(rows), id, down).map(Order::Smarts),
        Row::Spot(Spot { folder: Some(id), stand: Some(stand), .. }) => {
            let parent = stand.over.first().copied();
            shifted(folders(rows, stand.account, parent), id, down).map(|order| Order::Folders(parent, order))
        }
        _ => None,
    }
}

/// Where `moved` would go at a height of the list, counted in rows, and so far from the left edge of the rows.
fn aim(rows: &[Row], height: f32, x: Pixels, moved: &Row) -> Option<Aim> {
    let (at, part) = (height as usize, height.fract());
    let on = rows.get(at)?;
    let key = |at: usize| rows.get(at).map(Row::key);
    let until_heading = |from: usize| rows[from..].iter().take_while(|row| !matches!(row, Row::Heading(_)));
    let after = part >= 0.5;
    match (moved, on) {
        (Row::Heading(Heading::Account { id: moved, .. }), _) => {
            // All of an account is one thing to go before or after.
            let first = rows[..=at].iter().rposition(|row| matches!(row, Row::Heading(_)))?;
            let Row::Heading(Heading::Account { id: on, .. }) = &rows[first] else { return None };
            let end = first + 1 + until_heading(first + 1).count();
            let after = height > (first + end) as f32 / 2.;
            Some(Aim::Between { over: key(if after { end } else { first }), depth: 0, order: Order::Accounts(beside(accounts(rows), moved, on, after)?) })
        }
        (Row::Spot(moved), Row::Heading(Heading::Favourites)) => (!favourites(rows).contains(&moved.place)).then(|| Aim::Into(on.key())),
        (Row::Spot(moved), Row::Spot(Spot { favourite: true, place, .. })) => {
            Some(Aim::Between { over: key(at + usize::from(after)), depth: 0, order: Order::Favourites(beside(favourites(rows), &moved.place, place, after)?) })
        }
        (Row::Spot(Spot { place: Place::Smart(moved), favourite: false, .. }), Row::Spot(Spot { place: Place::Smart(on), .. })) => {
            Some(Aim::Between { over: key(at + usize::from(after)), depth: 0, order: Order::Smarts(beside(smarts(rows), moved, on, after)?) })
        }
        (Row::Spot(Spot { folder: Some(moved), stand: Some(from), .. }), _) if !from.fixed => match on {
            // Out of the folder it is in, to the top of its account.
            Row::Heading(_) => {
                let own = until_heading(at + 1).any(|row| matches!(row, Row::Spot(Spot { stand: Some(stand), .. }) if stand.account == from.account));
                (own && !from.over.is_empty()).then(|| Aim::Into(on.key()))
            }
            Row::Spot(spot) => near_folder(rows, at, part, x, (*moved, from), spot),
            Row::Outbox { .. } => None,
        },
        _ => None,
    }
}

/// Where a folder would go over another one: beside it near its edges, else into it.
fn near_folder(rows: &[Row], at: usize, part: f32, x: Pixels, (moved, from): (FolderId, &Stand), on: &Spot) -> Option<Aim> {
    let (id, to) = (on.folder?, on.stand.as_ref()?);
    // Nothing goes into itself.
    if from.account != to.account || moved == id || to.over.contains(&moved) {
        return None;
    }
    let into = to.nests && from.over.first() != Some(&id);
    let open = on.fold.as_ref().is_some_and(|fold| !fold.folded);
    let (before, after) = match (to.fixed, into) {
        // The usual mailboxes keep their places.
        (true, _) => (false, false),
        (false, true) => (part < 0.3, part > 0.7 && !open),
        (false, false) => (part < 0.5, part >= 0.5),
    };
    if !before && !after {
        return into.then(|| Aim::Into(Key::Place(on.place.clone(), false)));
    }
    let (mut beside_id, mut over, mut depth) = (id, to.over.as_slice(), on.depth);
    let deep = |at: usize| match rows.get(at) {
        Some(Row::Spot(Spot { stand: Some(stand), depth, .. })) if stand.account == to.account && !stand.fixed => Some(*depth),
        _ => None,
    };
    let mut end = at;
    if after {
        // Behind what is in it.
        end = at + 1;
        while deep(end).is_some_and(|own| own > depth) {
            end += 1;
        }
        // Behind the last one in a folder, further left is behind that folder.
        while depth > 0 && deep(end).is_none_or(|own| own < depth) && x < px(10. + INDENT * depth as f32) && !is_fixed(rows, over[0]) {
            (beside_id, over, depth) = (over[0], &over[1..], depth - 1);
        }
    }
    let parent = over.first().copied();
    let order = beside(folders(rows, to.account, parent), &moved, &beside_id, after)?;
    Some(Aim::Between { over: rows.get(end).map(Row::key), depth, order: Order::Folders(parent, order) })
}

fn is_fixed(rows: &[Row], folder: FolderId) -> bool {
    rows.iter().any(|row| matches!(row, Row::Spot(Spot { folder: Some(id), stand: Some(stand), .. }) if *id == folder && stand.fixed))
}

impl Sidebar {
    /// Lets the list hear of drags over it, and take a row that is dropped on it.
    pub(super) fn follow_drags(&self, list: Stateful<Div>, cx: &mut Context<Sidebar>) -> Stateful<Div> {
        list.on_drag_move(cx.listener(|this, event: &DragMoveEvent<Moved>, _, cx| {
            let row = event.drag(cx).row.clone();
            this.dragged(Some(row), event.event.position, event.bounds, cx);
        }))
        .on_drag_move(cx.listener(|this, event: &DragMoveEvent<Dragging>, _, cx| this.dragged(None, event.event.position, event.bounds, cx)))
        .on_drop(cx.listener(|this, moved: &Moved, _, cx| this.put(&moved.row, cx)))
    }

    fn dragged(&mut self, row: Option<Row>, at: Point<Pixels>, list: Bounds<Pixels>, cx: &mut Context<Sidebar>) {
        if !list.contains(&at) {
            if self.drag.take().is_some() {
                cx.notify();
            }
            return;
        }
        let (aim, pulled, rest) = self.drag.take().map_or((None, None, None), |drag| (drag.aim, drag.pulled, drag.rest));
        self.drag = Some(Drag { row, at, list, aim, pulled, rest });
        self.take_aim(cx);
        cx.notify();
    }

    /// The row under the drag, as a height in the list counted in rows.
    fn height_of(&self, drag: &Drag) -> f32 {
        ((drag.at.y - drag.list.top() - self.scroll.offset().y) / CONTROL).max(0.)
    }

    /// Finds out what the drag is over now, which the list may have changed under it.
    fn take_aim(&mut self, cx: &mut Context<Sidebar>) {
        let Some(mut drag) = self.drag.take() else { return };
        let height = self.height_of(&drag);
        // Rows stand a little in from the edges of the list.
        drag.aim = drag.row.as_ref().and_then(|row| aim(&self.rows, height, drag.at.x - drag.list.left() - px(8.), row));
        let folded = self.rows.get(height as usize).filter(|_| !matches!(drag.row, Some(Row::Heading(_)))).and_then(|row| Some((row.key(), row.fold(cx).filter(|fold| fold.folded)?)));
        match folded {
            Some((key, _)) if drag.rest.as_ref().is_some_and(|(own, _)| *own == key) => {}
            Some((key, fold)) => drag.rest = Some((key.clone(), self.open_after_rest(key, fold, cx))),
            None => drag.rest = None,
        }
        self.drag = Some(drag);
    }

    fn open_after_rest(&self, key: Key, fold: Fold, cx: &mut Context<Sidebar>) -> Task<()> {
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(REST).await;
            let _ = this.update(cx, |this, cx| {
                let rests = this.drag.as_ref().and_then(|drag| drag.rest.as_ref()).is_some_and(|(own, _)| *own == key);
                if rests && cx.has_active_drag() {
                    settings::change(cx, |settings: &mut Settings| settings.fold(&fold.key, fold.starts));
                }
            });
        })
    }

    /// Moves the list on under a drag held at its edge; called while it is drawn.
    pub(super) fn pull(&mut self, window: &mut Window, cx: &mut Context<Sidebar>) {
        if self.drag.is_some() && !cx.has_active_drag() {
            self.drag = None;
        }
        let Some(drag) = &mut self.drag else { return };
        let (top, bottom) = (drag.at.y - drag.list.top(), drag.list.bottom() - drag.at.y);
        let speed = if top < EDGE { PULL * (1. - top / EDGE) } else { -PULL * (1. - bottom / EDGE).max(0.) };
        let (now, offset) = (cx.background_executor().now(), self.scroll.offset());
        let last = -self.scroll.max_offset().y;
        if speed == 0. || speed > 0. && offset.y >= px(0.) || speed < 0. && offset.y <= last {
            drag.pulled = None;
            return;
        }
        let passed = drag.pulled.replace(now).map_or(0., |then| (now - then).as_secs_f32());
        self.scroll.set_offset(point(offset.x, (offset.y + px(speed * passed)).clamp(last, px(0.))));
        window.request_animation_frame();
        self.take_aim(cx);
    }

    /// The row a drop would go into.
    pub(super) fn aims_into(&self, key: &Key) -> bool {
        matches!(self.drag.as_ref().and_then(|drag| drag.aim.as_ref()), Some(Aim::Into(own)) if own == key)
    }

    /// The row the line of a drop stands over, or None for the end, and how far in it starts.
    pub(super) fn line(&self) -> Option<(Option<&Key>, usize)> {
        match self.drag.as_ref()?.aim.as_ref()? {
            Aim::Between { over, depth, .. } => Some((over.as_ref(), *depth)),
            Aim::Into(_) => None,
        }
    }

    /// Ends the drag of a row where it is.
    fn put(&mut self, moved: &Row, cx: &mut Context<Sidebar>) {
        let Some(aim) = self.drag.take().and_then(|drag| drag.aim) else { return };
        cx.notify();
        let into = match (aim, moved) {
            (Aim::Between { order, .. }, _) => return self.arrange(moved, order, cx),
            (Aim::Into(Key::Heading(_, "favourites")), Row::Spot(moved)) => {
                return settings::change(cx, |settings: &mut Settings| settings.favourites.push(moved.place.clone()));
            }
            (Aim::Into(Key::Place(Place::Folder(into), _)), _) => Some(into),
            (Aim::Into(_), _) => None,
        };
        if let Row::Spot(Spot { folder: Some(folder), .. }) = moved {
            let done = self.post.read(cx).engine.move_folder(*folder, into, &[]);
            self.report(done, cx);
        }
    }

    /// Puts things into an order in which `moved` stands somewhere else.
    pub(super) fn arrange(&mut self, moved: &Row, order: Order, cx: &mut Context<Sidebar>) {
        let post = self.post.read(cx);
        let done = match order {
            Order::Accounts(mut order) => {
                // Those that do not show keep their place behind the others.
                order.extend(post.known.iter().map(|account| account.id).filter(|id| !order.contains(id)).collect::<Vec<_>>());
                post.engine.order_accounts(&order)
            }
            Order::Smarts(order) => post.engine.order_smarts(&order),
            Order::Favourites(mut order) => {
                return settings::change(cx, |settings: &mut Settings| {
                    order.extend(settings.favourites.iter().filter(|own| !order.contains(own)).cloned().collect::<Vec<_>>());
                    settings.favourites = order;
                });
            }
            Order::Folders(parent, order) => match moved {
                Row::Spot(Spot { folder: Some(folder), stand: Some(from), .. }) if from.over.first().copied() != parent => post.engine.move_folder(*folder, parent, &order),
                _ => post.engine.order_folders(&order),
            },
        };
        self.report(done, cx);
    }
}

#[cfg(test)]
mod tests {
    use betterletter_core::{FolderId, Place, Role};
    use gpui_kit::component::IconName;
    use gpui_kit::{Pixels, SharedString, px};

    use super::{Aim, Fold, Heading, Key, Order, Row, Spot, Stand, aim, step};

    fn spot(place: Place) -> Spot {
        Spot {
            icon: IconName::Folder.into(),
            tint: None,
            name: SharedString::default(),
            count: 0,
            loud: false,
            depth: 0,
            folder: if let Place::Folder(id) = place { Some(id) } else { None },
            open: true,
            fold: None,
            favourite: false,
            stand: None,
            place,
        }
    }

    /// A folder of an account with the folders it is in, the nearest first.
    fn folder(account: i64, id: FolderId, over: &[FolderId], fixed: bool, open: Option<bool>) -> Row {
        let fold = open.map(|open| Fold { key: id.to_string(), starts: false, folded: !open });
        Row::Spot(Spot { depth: over.len(), fold, stand: Some(Stand { account, over: over.to_vec(), fixed, nests: !fixed }), ..spot(Place::Folder(id)) })
    }

    fn account(id: i64) -> Row {
        Row::Heading(Heading::Account { id, name: SharedString::default() })
    }

    /// 0 favourites, 1 sent, 2 folder 12; 3 account 1 with 4 its inbox, 5 folder 11 with 6 and 7 in it, 8 folder 12;
    /// 9 account 2 with 10 its inbox.
    fn rows() -> Vec<Row> {
        vec![
            Row::Heading(Heading::Favourites),
            Row::Spot(Spot { favourite: true, ..spot(Place::Role(Role::Sent)) }),
            Row::Spot(Spot { favourite: true, ..spot(Place::Folder(12)) }),
            account(1),
            folder(1, 10, &[], true, None),
            folder(1, 11, &[], false, Some(true)),
            folder(1, 21, &[11], false, None),
            folder(1, 22, &[11], false, None),
            folder(1, 12, &[], false, None),
            account(2),
            folder(2, 30, &[], true, None),
        ]
    }

    const FAR: Pixels = px(120.);

    fn order(aim: Option<Aim>) -> Option<Order> {
        match aim? {
            Aim::Between { order, .. } => Some(order),
            Aim::Into(_) => None,
        }
    }

    fn into(aim: Option<Aim>) -> Option<Key> {
        match aim? {
            Aim::Into(key) => Some(key),
            Aim::Between { .. } => None,
        }
    }

    #[test]
    fn a_folder_goes_beside_another_one_or_into_it() {
        let rows = rows();
        let place = |id| Key::Place(Place::Folder(id), false);
        // Near the upper edge before it, in the middle into it.
        assert_eq!(order(aim(&rows, 5.1, FAR, &rows[8])), Some(Order::Folders(None, vec![12, 11])));
        assert_eq!(into(aim(&rows, 5.5, FAR, &rows[8])), Some(place(11)));
        // One that is open is followed by what is in it, so its lower edge is no place behind it.
        assert_eq!(into(aim(&rows, 5.9, FAR, &rows[8])), Some(place(11)));
        assert_eq!(aim(&rows, 6.9, FAR, &rows[8]), Some(Aim::Between { over: Some(place(22)), depth: 1, order: Order::Folders(Some(11), vec![21, 12, 22]) }));
        // Within its folder only the order changes, and there it is already.
        assert_eq!(order(aim(&rows, 7.8, FAR, &rows[6])), Some(Order::Folders(Some(11), vec![22, 21])));
        assert_eq!(aim(&rows, 7.2, FAR, &rows[6]), None);
        // Behind the last one of a folder, further left is out of that folder.
        assert_eq!(order(aim(&rows, 7.9, px(4.), &rows[6])), Some(Order::Folders(None, vec![11, 21, 12])));
        assert_eq!(aim(&rows, 7.9, px(4.), &rows[6]).and_then(|aim| if let Aim::Between { over, depth, .. } = aim { Some((over, depth)) } else { None }), Some((Some(place(12)), 0)));
        // The heading takes it out as well.
        assert_eq!(into(aim(&rows, 3.5, FAR, &rows[6])), Some(Key::Heading(Some(1), "account")));
        assert_eq!(aim(&rows, 3.5, FAR, &rows[8]), None);
    }

    #[test]
    fn a_folder_does_not_go_into_itself_or_away_from_its_account() {
        let rows = rows();
        for height in [5.1, 5.5, 6.5, 7.9, 9.5, 10.5, 0.] {
            let aim = aim(&rows, height, FAR, &rows[5]);
            assert!(!matches!(&aim, Some(Aim::Between { order: Order::Folders(..), .. }) | Some(Aim::Into(Key::Place(..)))), "{height}: {aim:?}");
        }
        // The usual mailboxes stay where they are and take nothing in that they cannot hold.
        assert_eq!(aim(&rows, 5.5, FAR, &rows[4]), None);
        assert_eq!(aim(&rows, 4.5, FAR, &rows[8]), None);
    }

    #[test]
    fn a_row_goes_one_step_up_or_down_among_its_own() {
        let rows = rows();
        assert_eq!(step(&rows, &rows[5], true), Some(Order::Folders(None, vec![12, 11])));
        assert_eq!(step(&rows, &rows[5], false), None, "it is the first one");
        assert_eq!(step(&rows, &rows[7], false), Some(Order::Folders(Some(11), vec![22, 21])));
        assert_eq!(step(&rows, &rows[4], true), None, "the usual ones keep their places");
        assert_eq!(step(&rows, &rows[2], false), Some(Order::Favourites(vec![Place::Folder(12), Place::Role(Role::Sent)])));
        assert_eq!(step(&rows, &rows[9], false), Some(Order::Accounts(vec![2, 1])));
        assert_eq!(step(&rows, &rows[9], true), None);
    }

    #[test]
    fn favourites_and_accounts_change_their_order() {
        let rows = rows();
        assert_eq!(order(aim(&rows, 1.2, FAR, &rows[2])), Some(Order::Favourites(vec![Place::Folder(12), Place::Role(Role::Sent)])));
        assert_eq!(aim(&rows, 1.8, FAR, &rows[2]), None);
        assert_eq!(into(aim(&rows, 0.5, FAR, &rows[5])), Some(Key::Heading(None, "favourites")));
        assert_eq!(aim(&rows, 0.5, FAR, &rows[8]), None, "it is one already");
        assert_eq!(order(aim(&rows, 2.9, FAR, &rows[5])), Some(Order::Favourites(vec![Place::Role(Role::Sent), Place::Folder(12), Place::Folder(11)])));
        // Anywhere over the other account.
        assert_eq!(aim(&rows, 4.5, FAR, &rows[9]), Some(Aim::Between { over: Some(Key::Heading(Some(1), "account")), depth: 0, order: Order::Accounts(vec![2, 1]) }));
        assert_eq!(aim(&rows, 8.5, FAR, &rows[9]), None);
        assert_eq!(aim(&rows, 10.5, FAR, &rows[3]), Some(Aim::Between { over: None, depth: 0, order: Order::Accounts(vec![2, 1]) }));
        assert_eq!(aim(&rows, 1.5, FAR, &rows[3]), None);
    }
}
