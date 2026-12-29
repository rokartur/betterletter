//! The conversations of a place, newest first under date headings, with the search field, the categories and the filter
//! over them. The rows are read from the store off the UI thread, a page at a time, and again on each piece of news
//! about the mail.

mod columns;
mod drag;
pub mod menu;
mod motion;
mod rows;
mod search;
mod swipe;
mod unfold;

use std::collections::{BTreeMap, HashSet};
use std::time::{Duration, Instant};

use betterletter_core::engine::{Event, Status};
use betterletter_core::store::Mark;
use betterletter_core::{Account, AccountId, Category, Conversation, Error, Filter, Listing, MessageId, Place, Role as Purpose, Seal, Sort, ThreadId};
use gpui_kit::base::SelectionChange;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::list::{List, ListEvent as KitEvent, ListState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{ActiveTheme as _, Colorize as _, Disableable as _, Icon, IconName, IndexPath, Selectable as _, Side, Sizable as _, StyledExt as _, TitleBar, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use rust_i18n::t;

use crate::acts::Act;
use crate::contacts::Contacts;
use crate::menus::sort_name;
use crate::post::{Post, category_name};
use crate::settings::{self, Column, Layout, Settings};
use crate::ui::icons::AppIcon;
use crate::ui::{self, BAR, CONTROL, CONTROL_SMALL, EmptyState, Submenu as _, Variant};
use crate::{dates, keys, tr};

use columns::Columns;
pub use columns::{choose_columns, column_name, usual_columns};
pub use drag::Dragging;
use motion::{Motion, What};
use rows::{Item, Line, Rows, Whereabouts, count, sections};
use swipe::{Fingers, Swipe};
use unfold::Unfolded;

/// How many conversations are read at once; scrolling to the end reads as many again.
const PAGE: usize = 200;
/// How long the list waits for conversations it should choose: what comes back from another account takes a moment.
const PATIENCE: Duration = Duration::from_secs(5);

/// How the list came to another choice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cause {
    /// The user wants to see these.
    Asked,
    /// The user sent away what was chosen, and the next line follows it.
    SentAway,
    /// News about what is chosen, or another program took it away.
    News,
}

pub enum MailListEvent {
    /// Other conversations are chosen, or the same ones with something new about them.
    Chosen(Cause),
    /// Enter or a double click on one.
    Open,
    Act(Act, Vec<Conversation>),
    /// Something about the senders of these.
    Mark(Mark, Vec<Conversation>),
    /// What the user still has to say something about: where to, when, which.
    Ask(Asking, Vec<Conversation>),
    /// The list shows another place, or in another way.
    Place,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Asking {
    MoveTo,
    CopyTo,
    /// Another time for the reminder than the usual ones.
    Remind,
    Contact,
    Rules,
    Window,
}

pub struct MailList {
    post: Entity<Post>,
    listing: Listing,
    /// The place under a search, for when it ends.
    before: Option<Place>,
    /// The filter the user had on last, for the key that brings it back.
    filtered: Filter,
    state: Entity<ListState<Rows>>,
    field: Entity<InputState>,
    /// What the typed words may mean, under the search field.
    hints: search::Hints,
    /// The keys of the chosen conversations in the list's order.
    chosen: Vec<i64>,
    /// The keys of what the user did something to last. When all that is chosen is among them and goes, at once or after
    /// a trip to another account, the choice moves on; what another device takes away leaves nothing chosen.
    leaving: HashSet<i64>,
    /// Conversations to choose once the list has them, and since when: what an undo brings back, or a notification
    /// leads to.
    expected: Option<(Vec<i64>, Instant)>,
    /// What is expected is what the user wants to see now.
    asked: bool,
    /// The conversations with their messages under them.
    unfolded: Unfolded,
    limit: usize,
    /// The store may have more than `limit` rows.
    more: bool,
    /// The servers may have older messages.
    older: bool,
    /// What the servers found for the search, beside what the store finds by itself.
    found: HashSet<MessageId>,
    /// Accounts whose server still searches.
    searching: usize,
    /// Accounts whose server did not search, and why.
    failures: Vec<(AccountId, Error)>,
    /// Unread mail in each category of the place.
    unread: [u32; 4],
    /// How wide the list is, and the columns that fit into it while it is compact.
    wide: Pixels,
    columns: Columns,
    /// The widths while an edge between two columns is pulled, and the task that remembers them.
    pulled: Option<(BTreeMap<Column, f32>, Task<()>)>,
    /// What two fingers on the trackpad do, and the lines they pulled aside.
    fingers: Fingers,
    swipes: Vec<Swipe>,
    lifting: Task<()>,
    /// The lines on their way to where they are now.
    motion: Option<Motion>,
    /// When the rows of this place came in: they fade in then.
    entered: Option<Instant>,
    /// The rows on their way are those of another search, or of none: they are there at once, as the user types.
    typed: bool,
    /// The rows on their way are the same ones in another order, or some of them, so the list goes back to its top.
    sorted: bool,
    /// The rows on their way are those another filter lets through: what is chosen stays only when it is among them.
    sifted: bool,
    /// Counts what the list shows: an answer for an earlier place or filter is dropped.
    version: usize,
    reading: bool,
    again: bool,
    asking: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<MailListEvent> for MailList {}

impl Focusable for MailList {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.state.focus_handle(cx)
    }
}

impl MailList {
    /// The list of a place, or with `only` the list of one conversation of it, for a window of its own.
    pub fn new(place: Place, only: Option<i64>, window: &mut Window, cx: &mut Context<MailList>) -> MailList {
        let post = Post::of(cx);
        let own = cx.weak_entity();
        let state = cx.new(|cx| ListState::new(Rows::new(own), window, cx).multiple(true));
        let field = cx.new(|cx| InputState::new(window, cx).placeholder(tr!("list.search")).clean_on_escape());
        let choices = state.read(cx).selection_events().clone();
        let (mut looks, mut row) = (Looks::of(cx), rows::height(cx));
        let subscriptions = vec![
            cx.subscribe_in(&post, window, |this, _, event: &Event, window, cx| this.hear(event, window, cx)),
            cx.subscribe(&choices, |this, _, _: &SelectionChange, cx| this.choice_changed(cx)),
            cx.observe(&Contacts::of(cx), |_, _, cx| cx.notify()),
            cx.subscribe(&state, |_, _, event: &KitEvent, cx| {
                if matches!(event, KitEvent::Confirm(_)) {
                    cx.emit(MailListEvent::Open);
                }
            }),
            cx.subscribe_in(&field, window, |this, field, event: &InputEvent, window, cx| match event {
                InputEvent::Change => this.type_search(field.read(cx).value().trim().to_string(), window, cx),
                InputEvent::PressEnter { .. } => this.finish_search(window, cx),
                InputEvent::Blur => drop(this.close_hints(cx)),
                _ => {}
            }),
            // Some settings change what is read, not only how it is drawn.
            cx.observe_global_in::<Settings>(window, move |this, window, cx| {
                let now = rows::height(cx);
                let before = std::mem::replace(&mut row, now);
                if before != now {
                    this.refit(before, now, cx);
                }
                let now = Looks::of(cx);
                if std::mem::replace(&mut looks, now.clone()) != now {
                    this.read_anew(window, cx);
                    cx.emit(MailListEvent::Place);
                }
            }),
        ];
        let mut listing = Listing::of(place);
        match only {
            Some(message) if message < 0 => (listing.single, listing.only) = (true, Some(message)),
            only => listing.only = only,
        }
        let mut list = MailList {
            post,
            listing,
            before: None,
            filtered: Filter { unread: true, ..Filter::default() },
            state,
            field,
            hints: search::Hints::default(),
            chosen: Vec::new(),
            leaving: HashSet::new(),
            expected: only.map(|key| (vec![key], Instant::now())),
            asked: false,
            unfolded: Unfolded::default(),
            limit: PAGE,
            more: false,
            older: only.is_none(),
            found: HashSet::new(),
            searching: 0,
            failures: Vec::new(),
            unread: [0; 4],
            wide: px(0.),
            columns: Columns::default(),
            pulled: None,
            fingers: Fingers::default(),
            swipes: Vec::new(),
            lifting: Task::ready(()),
            motion: None,
            entered: None,
            typed: false,
            sorted: false,
            sifted: false,
            version: 0,
            reading: false,
            again: false,
            asking: Task::ready(()),
            _subscriptions: subscriptions,
        };
        if only.is_none() {
            list.relist(cx);
            list.look(cx);
        }
        list.reload(window, cx);
        // Dates in the rows are relative to today, so they are drawn anew after midnight.
        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(until_midnight()).await;
                if this.update_in(cx, |this, window, cx| this.reload(window, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        list
    }

    pub fn listing(&self) -> &Listing {
        &self.listing
    }

    pub fn place(&self) -> &Place {
        &self.listing.place
    }

    /// The place the sidebar marks: under a search the one it began in.
    pub fn home(&self) -> &Place {
        self.before.as_ref().unwrap_or(&self.listing.place)
    }

    /// Whether the lines are messages or conversations, how they are sorted and which category they are of: what the
    /// settings say about the place.
    fn relist(&mut self, cx: &App) {
        let settings = cx.global::<Settings>();
        if self.listing.only.is_some() {
            return;
        }
        (self.listing.sort, self.listing.ascending) = settings.sort(&self.listing.place);
        self.listing.single = !settings.conversations;
        self.listing.category = settings.category.filter(|_| self.has_categories(cx));
    }

    /// Categories are for the inbox; a search or a filter looks in all of them.
    fn has_categories(&self, cx: &App) -> bool {
        cx.global::<Settings>().categories && self.listing.only.is_none() && self.post.read(cx).role_of(&self.listing.place) == Some(Purpose::Inbox)
    }

    pub fn show(&mut self, place: Place, window: &mut Window, cx: &mut Context<MailList>) {
        let searched = self.before.take().is_some();
        if searched {
            self.post.read(cx).engine.stop_search();
            self.field.update(cx, |field, cx| field.set_value("", window, cx));
        }
        if self.listing.place != place || searched {
            self.go(place, window, cx);
        }
    }

    fn go(&mut self, place: Place, window: &mut Window, cx: &mut Context<MailList>) {
        self.listing = Listing::of(place);
        self.relist(cx);
        self.hints = search::Hints::default();
        self.older = true;
        self.found.clear();
        self.failures.clear();
        self.searching = 0;
        self.look(cx);
        self.start_over(window, cx);
        cx.emit(MailListEvent::Place);
    }

    /// Reads the rows of another place or filter from the top, with nothing chosen.
    fn start_over(&mut self, window: &mut Window, cx: &mut Context<MailList>) {
        self.version += 1;
        self.limit = PAGE;
        self.swipes.clear();
        self.chosen.clear();
        self.expected = None;
        self.state.update(cx, |state, cx| {
            state.delegate_mut().loaded = false;
            state.set_selected_index(None, window, cx);
            state.scroll_to_item(IndexPath::default(), ScrollStrategy::Top, window, cx);
        });
        // A read in flight is for the old rows, so this one does not wait for it.
        self.reading = false;
        self.reload(window, cx);
        cx.notify();
    }

    /// Reads the same place in another way. What was chosen stays so, a message as its conversation and the other way
    /// round.
    fn read_anew(&mut self, window: &mut Window, cx: &mut Context<MailList>) {
        let (single, chosen) = (self.listing.single, self.chosen(cx));
        self.relist(cx);
        let keys: Vec<i64> = match (single, self.listing.single) {
            (false, true) => chosen.iter().filter_map(|conversation| conversation.messages.last()).map(|id| -id).collect(),
            (true, false) => chosen.iter().map(|conversation| conversation.thread).collect(),
            _ => self.chosen.clone(),
        };
        self.read_again(keys, window, cx);
    }

    /// Reads the rows of the place in another order or grouping, and chooses these among them.
    fn read_again(&mut self, keys: Vec<i64>, window: &mut Window, cx: &mut Context<MailList>) {
        self.version += 1;
        self.expected = (!keys.is_empty()).then(|| (keys, Instant::now()));
        self.state.update(cx, |state, _| state.delegate_mut().relaid = true);
        self.reading = false;
        self.reload(window, cx);
    }

    /// Reads the place again after its filter or its category changed.
    fn sift(&mut self, window: &mut Window, cx: &mut Context<MailList>) {
        self.limit = PAGE;
        self.swipes.clear();
        (self.sorted, self.sifted) = (true, true);
        self.read_again(self.chosen.clone(), window, cx);
    }

    /// Keeps the first line in view where it is when the lines get another height.
    fn refit(&mut self, before: Pixels, now: Pixels, cx: &mut Context<MailList>) {
        self.motion = None;
        self.state.update(cx, |state, _| {
            let offset = state.scroll_handle().base_handle().offset();
            if offset.y < px(0.)
                && let Some((key, inside)) = state.delegate().at(-offset.y, before)
                && let Some(top) = state.delegate().top(key, now)
            {
                state.scroll_handle().base_handle().set_offset(point(offset.x, -(top + inside * (now / before))));
            }
        });
    }

    fn look(&self, cx: &App) {
        if let Err(error) = self.post.read(cx).engine.look(&self.listing.place) {
            eprintln!("betterletter: {error}");
        }
    }

    // How the place is listed.

    pub fn set_filter(&mut self, filter: Filter, window: &mut Window, cx: &mut Context<MailList>) {
        if self.listing.filter != filter {
            if filter.is_on() {
                self.filtered = filter.clone();
            }
            self.listing.filter = filter;
            self.sift(window, cx);
            cx.emit(MailListEvent::Place);
        }
    }

    /// Takes the filter off, or puts the last one back on.
    pub fn toggle_filter(&mut self, window: &mut Window, cx: &mut Context<MailList>) {
        let filter = if self.listing.filter.is_on() { Filter::default() } else { self.filtered.clone() };
        self.set_filter(filter, window, cx);
    }

    /// Sorts by something else, or the other way round when it is sorted so already.
    pub fn sort_by(&mut self, sort: Sort, window: &mut Window, cx: &mut Context<MailList>) {
        let ascending = if self.listing.sort == sort { !self.listing.ascending } else { ascends(sort) };
        self.set_sort(sort, ascending, window, cx);
    }

    pub fn set_sort(&mut self, sort: Sort, ascending: bool, window: &mut Window, cx: &mut Context<MailList>) {
        if (self.listing.sort, self.listing.ascending) == (sort, ascending) {
            return;
        }
        (self.listing.sort, self.listing.ascending) = (sort, ascending);
        // What a search found is sorted for as long as it is shown.
        if self.before.is_none() {
            let place = self.place().clone();
            settings::change(cx, |settings| settings.set_sort(&place, sort, ascending));
        }
        self.sorted = true;
        self.read_again(self.chosen.clone(), window, cx);
        cx.emit(MailListEvent::Place);
    }

    fn set_category(&mut self, category: Option<Category>, window: &mut Window, cx: &mut Context<MailList>) {
        if self.listing.category != category {
            self.listing.category = category;
            settings::change(cx, |settings| settings.category = category);
            self.sift(window, cx);
        }
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        self.state.update(cx, |state, cx| state.focus(window, cx));
    }

    /// Whether the place was read and nothing is in it.
    pub fn is_empty(&self, cx: &App) -> bool {
        let rows = self.state.read(cx).delegate();
        rows.loaded && rows.len() == 0
    }

    /// The conversations read so far.
    pub fn loaded(&self, cx: &App) -> Vec<Conversation> {
        self.state.read(cx).delegate().lines().filter(|line| !line.part).map(|line| line.conversation.clone()).collect()
    }

    pub fn is_focused(&self, window: &Window, cx: &App) -> bool {
        self.state.focus_handle(cx).contains_focused(window, cx)
    }

    // News and rows.

    fn hear(&mut self, event: &Event, window: &mut Window, cx: &mut Context<MailList>) {
        match event {
            Event::Mail(_) | Event::Accounts | Event::Marks => self.reload(window, cx),
            Event::Status(_) => cx.notify(),
            // Once an encrypted message is open, its line can say what is in it.
            Event::Body(id) if self.state.read(cx).delegate().lines().any(|line| line.conversation.seal == Seal::Encrypted && line.conversation.messages.contains(id)) => self.reload(window, cx),
            Event::Found { account, query, messages, done, failure } => {
                // Opening the flagged mail asks the servers too, and what they find is in the store by now.
                if !matches!(&self.listing.place, Place::Search { query: own, .. } if own == query) {
                    return;
                }
                self.found.extend(messages);
                self.failures.extend(failure.clone().map(|failure| (*account, failure)));
                if *done {
                    self.searching = self.searching.saturating_sub(1);
                }
                self.reload(window, cx);
                cx.notify();
            }
            _ => {}
        }
    }

    /// Reads the rows again. News that comes meanwhile waits for one more read, however much there is of it.
    pub fn reload(&mut self, window: &mut Window, cx: &mut Context<MailList>) {
        if self.reading {
            self.again = true;
            return;
        }
        self.reading = true;
        let post = self.post.read(cx);
        let engine = post.engine.clone();
        let compact = cx.global::<Settings>().compact;
        let mailboxes = post.folders.iter().map(|folder| (folder.id, crate::post::folder_name(folder).into())).collect();
        let mut whereabouts = Whereabouts { mailboxes, to: compact && self.is_outgoing(cx), ..Whereabouts::default() };
        if post.accounts.len() > 1 && !matches!(self.listing.place, Place::Folder(_)) {
            whereabouts.accounts = post.known.iter().map(|account| (account.id, crate::post::account_name(account).into())).collect();
        }
        let rows = self.state.read(cx).delegate();
        let keep = match self.chosen.as_slice() {
            // A message is there as long as its conversation is.
            [one] if !self.sifted => Some(rows.find(*one).and_then(|ix| rows.line(ix)).filter(|line| line.part).map_or(*one, |line| line.conversation.thread)),
            _ => None,
        };
        let categories = self.has_categories(cx);
        let (listing, found, limit, version) = (self.listing.clone(), self.found.clone(), self.limit, self.version);
        let unfolded = self.unfolded.clone();
        let related = cx.global::<Settings>().related;
        let dated = listing.sort == Sort::Date && !compact;
        let read = cx.background_spawn(async move {
            let store = engine.store();
            let conversations = store.list(&listing, keep, &found, limit)?;
            let older = match &listing.place {
                Place::Role(_) | Place::Folder(_) | Place::Several(_) => store.folders()?.iter().any(|folder| !folder.complete && folder.selectable && covers(&listing.place, folder)),
                _ => false,
            };
            let unread = if categories { store.categories(&listing.place)? } else { [0; 4] };
            let read = conversations.len();
            let now = dates::now();
            let open: Vec<&Conversation> = conversations.iter().filter(|line| count(line, related) > 1 && unfolded.has(line.thread)).collect();
            let mut parts = store.parts(&open, &listing, related)?;
            let lines = conversations.into_iter().map(|conversation| {
                let own = parts.remove(&conversation.thread);
                let line = Line::new(conversation, &whereabouts, related, own.is_some(), &now);
                let own = own.unwrap_or_default().into_iter().map(|part| Line::part(part, &line.conversation, &whereabouts, &now)).collect();
                (line, own)
            });
            Ok::<_, betterletter_core::Error>((sections(lines, dated, &now), read, older, unread))
        });
        cx.spawn_in(window, async move |this, cx| {
            let read = read.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if version != this.version {
                    return;
                }
                this.reading = false;
                match read {
                    Ok((sections, count, older, unread)) => {
                        this.more = count >= limit;
                        this.older = older;
                        this.unread = unread;
                        this.settle(sections, window, cx);
                    }
                    Err(error) => eprintln!("betterletter: {error}"),
                }
                if std::mem::take(&mut this.again) {
                    this.reload(window, cx);
                }
            });
        })
        .detach();
    }

    /// Puts new rows in place of the old ones: what was chosen stays chosen, and what was in view stays in view.
    fn settle(&mut self, sections: rows::Sections, window: &mut Window, cx: &mut Context<MailList>) {
        let expected = self.awaited(cx);
        let had = self.chosen.len();
        let sent_away = had > 0 && self.chosen.iter().all(|key| self.leaving.contains(key));
        let before = self.chosen(cx);
        let row = rows::height(cx);
        let now = cx.background_executor().now();
        let running = self.motion.take().map(|motion| {
            let done = ui::motion::done(motion.since, cx.theme().motion_tokens().duration_normal, cx);
            (motion, done)
        });
        let (sorted, sifted) = (std::mem::take(&mut self.sorted), std::mem::take(&mut self.sifted));
        let (chosen, all, known) = self.state.update(cx, |state, cx| {
            let handle = state.scroll_handle().base_handle().clone();
            let (scrolled, view) = (handle.offset(), handle.bounds().size.height);
            let anchor = state.delegate().at(-scrolled.y, row);
            let rows = state.delegate_mut();
            let next = self.chosen.iter().filter_map(|key| rows.order(*key)).min().filter(|_| sent_away);
            // The conversation of the messages that go, when it is only some of its messages.
            let of = self.chosen.first().and_then(|key| rows.line(rows.find(*key)?)).filter(|line| line.part).map(|line| line.conversation.thread);
            let old = std::mem::replace(&mut rows.sections, sections);
            let relaid = std::mem::take(&mut rows.relaid);
            let loaded = std::mem::replace(&mut rows.loaded, true);
            // Whether these are news about the rows that were there and not another place, or the same one in another way.
            let known = loaded && !relaid;
            // New mail above the first line in view pushes the list down unless the list is at its top.
            let mut offset = if sorted { px(0.) } else { scrolled.y };
            if offset < px(0.)
                && let Some((key, inside)) = anchor
                && let Some(top) = rows.top(key, row)
            {
                offset = -(top + inside);
            }
            let here = |keys: &[i64]| keys.iter().copied().filter(|key| rows.find(*key).is_some()).collect::<Vec<_>>();
            let mut chosen = here(&expected);
            let all = chosen.len() == expected.len();
            let came = chosen.first().filter(|key| relaid || !self.chosen.contains(key)).and_then(|key| rows.find(*key));
            if chosen.is_empty() {
                chosen = here(&self.chosen);
            }
            if chosen.is_empty()
                && let Some(next) = next
            {
                chosen.extend(rows.follower(next, of));
            }
            // A message that came late may show two conversations to be one: it goes on under one number for both.
            if chosen.is_empty() && !sent_away && !before.is_empty() {
                let mut messages = before.iter().flat_map(|gone| &gone.messages);
                let one = messages.find_map(|id| rows.lines().find(|line| !line.part && line.conversation.messages.contains(id)));
                chosen.extend(one.map(|line| line.conversation.key()));
            }
            if known {
                rows.turn(&old, now);
            }
            // What the list waited for comes into view, just as far as it has to.
            if known && let Some(top) = came.and(chosen.first()).and_then(|key| rows.top(*key, row)) {
                offset = offset.min(view - top - row).max(-top);
            }
            offset = offset.max(view - rows.whole(row)).min(px(0.));
            if known && !cx.reduce_motion() {
                self.motion = Motion::between((&old, scrolled.y), (&rows.sections, offset), running, row, view, now);
            }
            let places: Vec<IndexPath> = chosen.iter().filter_map(|key| rows.find(*key)).collect();
            state.set_selected_indices(places, window, cx);
            if loaded {
                handle.set_offset(point(scrolled.x, offset));
            }
            if !known && let Some(ix) = came {
                state.scroll_to_item(ix, ScrollStrategy::Nearest, window, cx);
            }
            cx.notify();
            (chosen, all, known)
        });
        let typed = std::mem::take(&mut self.typed);
        if !known && !typed {
            self.entered = Some(now);
        }
        self.chosen = chosen;
        let cause = match () {
            () if all && !expected.is_empty() && std::mem::take(&mut self.asked) => Cause::Asked,
            () if sent_away => Cause::SentAway,
            () => Cause::News,
        };
        if all || sifted {
            self.expected = None;
        }
        if !self.chosen.iter().any(|key| self.leaving.contains(key)) {
            self.leaving.clear();
        }
        // Also when only the marks of what is chosen changed: the reader's buttons follow them.
        if self.chosen(cx) != before || had != self.chosen.len() || cause == Cause::Asked {
            cx.emit(MailListEvent::Chosen(cause));
        }
        cx.notify();
    }

    /// The keys of what the list still waits for. A message that was in another account meanwhile has another number.
    fn awaited(&self, cx: &App) -> Vec<i64> {
        let Some((keys, since)) = &self.expected else { return Vec::new() };
        if since.elapsed() > PATIENCE {
            return Vec::new();
        }
        let engine = &self.post.read(cx).engine;
        keys.iter().map(|key| if *key < 0 { -engine.present(-key) } else { *key }).collect()
    }

    fn load_more(&mut self, window: &mut Window, cx: &mut Context<MailList>) {
        if self.reading {
            return;
        }
        if self.more {
            self.limit += PAGE;
            self.reload(window, cx);
        } else if self.older && !self.post.read(cx).is_offline() {
            // The answer comes as news about the mail; until then the end of the list must not ask again.
            self.older = false;
            if let Err(error) = self.post.read(cx).engine.load_older(&self.listing.place) {
                eprintln!("betterletter: {error}");
            }
            cx.notify();
        }
    }

    // The choice.

    fn choice_changed(&mut self, cx: &mut Context<MailList>) {
        let state = self.state.read(cx);
        let chosen: Vec<i64> = state.selected_indices(cx).into_iter().filter_map(|ix| state.delegate().line(ix)).map(|line| line.conversation.key()).collect();
        if chosen != self.chosen {
            self.chosen = chosen;
            self.leaving.clear();
            self.expected = None;
            cx.emit(MailListEvent::Chosen(Cause::Asked));
            cx.notify();
        }
    }

    pub fn chosen(&self, cx: &App) -> Vec<Conversation> {
        let rows = self.state.read(cx).delegate();
        let lines = self.chosen.iter().filter_map(|key| rows.line(rows.find(*key)?));
        // A conversation chosen as a whole has its messages in it already.
        lines.filter(|line| !line.part || !self.chosen.contains(&line.conversation.thread)).map(|line| line.conversation.clone()).collect()
    }

    /// What an act on a line is for: the whole choice when it is part of one, else it alone.
    fn targets(&self, key: i64, cx: &App) -> Vec<Conversation> {
        if self.chosen.contains(&key) {
            return self.chosen(cx);
        }
        let rows = self.state.read(cx).delegate();
        rows.find(key).and_then(|ix| rows.line(ix)).map(|line| line.conversation.clone()).into_iter().collect()
    }

    /// Remembers which lines a change may take away, so that the next one is chosen then. A read that began before the
    /// change would show them once more, so it is dropped.
    pub fn advance(&mut self, leaving: &[Conversation], cx: &App) {
        self.leaving = leaving.iter().map(Conversation::key).collect();
        // The lines of its messages go with a conversation.
        let parts: Vec<i64> = self.state.read(cx).delegate().lines().filter(|line| line.part && self.leaving.contains(&line.conversation.thread)).map(|line| line.conversation.key()).collect();
        self.leaving.extend(parts);
        self.expected = None;
        if std::mem::take(&mut self.reading) {
            self.version += 1;
        }
    }

    /// Chooses these as soon as they are among the rows; `asked` when that is what the user wants to see now.
    pub fn expect(&mut self, keys: Vec<i64>, asked: bool, window: &mut Window, cx: &mut Context<MailList>) {
        self.expected = Some((keys, Instant::now()));
        self.asked = asked;
        self.read_now(window, cx);
    }

    /// Reads the rows again without waiting for a read that began before what this one is for.
    fn read_now(&mut self, window: &mut Window, cx: &mut Context<MailList>) {
        if std::mem::take(&mut self.reading) {
            self.version += 1;
        }
        self.reload(window, cx);
    }

    /// The key of the line a message is on.
    pub fn key_of(&self, message: MessageId, thread: ThreadId) -> i64 {
        if self.listing.single { -message } else { thread }
    }

    /// Chooses the conversation `by` lines further down, or the first or last one.
    pub fn step(&mut self, by: isize, window: &mut Window, cx: &mut Context<MailList>) {
        let rows = self.state.read(cx).delegate();
        let at = self.chosen.last().and_then(|key| rows.order(*key));
        let next = match at {
            Some(at) => at.saturating_add_signed(by).min(rows.len().saturating_sub(1)),
            None => 0,
        };
        if let Some(key) = rows.nth(next) {
            self.choose(key, window, cx);
        }
    }

    pub fn choose(&mut self, key: i64, window: &mut Window, cx: &mut Context<MailList>) {
        let Some(ix) = self.state.read(cx).delegate().find(key) else { return };
        self.state.update(cx, |state, cx| {
            state.set_selected_index(Some(ix), window, cx);
            state.scroll_to_item(ix, ScrollStrategy::Nearest, window, cx);
            cx.notify();
        });
        self.choice_changed(cx);
    }

    // What it looks like.

    /// Whether the search field has room in the bar.
    fn searches_in_bar(&self, cx: &App) -> bool {
        // Without the message beside or under the list its buttons are in the same bar.
        self.wide >= if cx.global::<Settings>().layout == Layout::Hidden { px(960.) } else { px(640.) }
    }

    /// The list's top bar, with `left` kept free at its start.
    pub fn render_bar(&self, left: Pixels, window: &mut Window, cx: &mut Context<MailList>) -> TitleBar {
        // What is pressed in the field is not for the bar, which moves the window.
        let field = self
            .searches_in_bar(cx)
            .then(|| div().flex_none().w(px(300.)).mr_1().on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()).child(self.render_field(CONTROL_SMALL, window, cx)));
        let post = self.post.read(cx);
        let theme = cx.theme();
        let place = &self.listing.place;
        let name = post.name(place, cx);
        let count = post.count(place);
        let whole = post.role_of(place) == Some(Purpose::Drafts) || matches!(place, Place::Flagged(_) | Place::Reminders);
        let details = match count {
            0 => None,
            count if whole => Some(count.to_string()),
            count => Some(t!("list.unread", count = count).to_string()),
        };
        let account = match place {
            Place::Folder(id) if post.accounts.len() > 1 => post.folder(*id).and_then(|folder| post.account(folder.account)).map(crate::post::account_name),
            _ => None,
        };
        let title = h_flex()
            .flex_1()
            .min_w_0()
            .gap_2()
            .items_baseline()
            .child(div().min_w_0().truncate().text_size(ui::TEXT).font_semibold().child(name))
            .children(account.map(|account| div().min_w_0().truncate().text_xs().text_color(theme.muted_foreground).child(account)))
            .children(details.map(|details| {
                let mut details = div().min_w_0().truncate().text_xs().text_color(theme.muted_foreground).child(details);
                // Without room for both the name stays whole.
                details.style().flex_shrink = Some(100.);
                details
            }));
        let compact = cx.global::<Settings>().compact;
        TitleBar::new()
            .window_controls(false)
            .h(BAR)
            .pl(left)
            .pr_2()
            .border_0()
            .bg(theme.background)
            .child(title)
            // The titles of the columns sort a compact list.
            .child(h_flex().flex_none().gap_0p5().children(field).child(self.view_menu(cx)).children((!compact).then(|| self.sort_menu(cx))).child(self.filter_menu(cx)))
    }

    /// How the list looks and where the message stands.
    fn view_menu(&self, cx: &mut Context<MailList>) -> impl IntoElement + use<> {
        let settings = cx.global::<Settings>();
        let (compact, layout, grouped) = (settings.compact, settings.layout, settings.conversations);
        let list = cx.weak_entity();
        ui::icon_button("view", Variant::Ghost, if compact { AppIcon::Table2 } else { AppIcon::LayoutList }, tr!("menu.view")).dropdown_menu_with_anchor(Anchor::TopRight, move |menu, window, cx| {
            let choice =
                |name: SharedString, icon: Icon, on: bool, set: fn(&mut Settings)| PopupMenuItem::new(name).icon(ui::in_menu(icon)).checked(on).on_click(move |_, _, cx| settings::change(cx, set));
            let mut menu = menu
                .check_side(Side::Right)
                .min_w(px(220.))
                .label(tr!("settings.density"))
                .item(choice(tr!("settings.comfortable"), AppIcon::LayoutList.into(), !compact, |settings| settings.compact = false))
                .item(choice(tr!("settings.compact"), AppIcon::Table2.into(), compact, |settings| settings.compact = true))
                .separator()
                .label(tr!("settings.layout"))
                .item(choice(tr!("settings.layout_side"), IconName::PanelRight.into(), layout == Layout::Side, |settings| settings.layout = Layout::Side))
                .item(choice(tr!("settings.layout_below"), IconName::PanelBottom.into(), layout == Layout::Below, |settings| settings.layout = Layout::Below))
                .item(choice(tr!("settings.layout_hidden"), AppIcon::AppWindow.into(), layout == Layout::Hidden, |settings| settings.layout = Layout::Hidden))
                .separator();
            if compact {
                menu = menu.inner(AppIcon::Columns3, tr!("columns.name"), window, cx, |menu, _, cx| choose_columns(menu, cx));
            }
            menu = menu.item(choice(tr!("command.conversations"), AppIcon::MessagesSquare.into(), grouped, |settings| settings.conversations ^= true));
            if grouped {
                for (name, icon, open) in [(tr!("command.unfold_all"), AppIcon::ListChevronsUpDown, true), (tr!("command.fold_all"), AppIcon::ListChevronsDownUp, false)] {
                    let list = list.clone();
                    menu = menu.item(PopupMenuItem::new(name).icon(ui::in_menu(icon)).on_click(move |_, window, cx| {
                        let _ = list.update(cx, |list, cx| list.unfold_all(open, window, cx));
                    }));
                }
            }
            menu
        })
    }

    fn sort_menu(&self, cx: &mut Context<MailList>) -> impl IntoElement + use<> {
        let (list, sort, ascending) = (cx.weak_entity(), self.listing.sort, self.listing.ascending);
        let usual = (sort, ascending) == (Sort::Date, false);
        ui::icon_button("sort", Variant::Ghost, IconName::SortDescending, tr!("sort.name")).icon(AppIcon::ArrowUpDown).selected(!usual).dropdown_menu_with_anchor(
            Anchor::TopRight,
            move |mut menu, _, _| {
                for choice in Sort::ALL {
                    let list = list.clone();
                    menu = menu.item(PopupMenuItem::new(sort_name(choice)).checked(choice == sort).on_click(move |_, window, cx| {
                        let _ = list.update(cx, |list, cx| list.set_sort(choice, if choice == sort { ascending } else { ascends(choice) }, window, cx));
                    }));
                }
                menu = menu.separator();
                for (up, label) in [(true, tr!("sort.up")), (false, tr!("sort.down"))] {
                    let list = list.clone();
                    menu = menu.item(PopupMenuItem::new(label).checked(up == ascending).on_click(move |_, window, cx| {
                        let _ = list.update(cx, |list, cx| list.set_sort(sort, up, window, cx));
                    }));
                }
                menu
            },
        )
    }

    /// Several filters can be on together, so they are check boxes that stay open and not a menu.
    fn filter_menu(&self, cx: &mut Context<MailList>) -> impl IntoElement + use<> {
        let list = cx.entity();
        let on = self.listing.filter.is_on();
        Popover::new("filter").anchor(Anchor::TopRight).trigger(ui::icon_button("filter-button", Variant::Ghost, AppIcon::ListFilter, tr!("list.filter")).selected(on)).content(move |_, _, cx| {
            let this = list.read(cx);
            let filter = this.listing.filter.clone();
            let accounts: Vec<(AccountId, SharedString)> = match this.post.read(cx).accounts.as_slice() {
                [_] | [] => Vec::new(),
                several => several.iter().map(|account| (account.id, SharedString::from(account.title().to_string()))).collect(),
            };
            let muted = cx.theme().muted_foreground;
            let heading = |text: SharedString| div().pt_1().text_xs().font_medium().text_color(muted).child(text);
            let check = |id: &'static str, label: SharedString, on: bool, set: fn(&mut Filter, bool)| {
                let list = list.clone();
                Checkbox::new(id).label(label).checked(on).on_click(move |on, window, cx| {
                    let on = *on;
                    list.update(cx, |list, cx| {
                        let mut filter = list.listing.filter.clone();
                        set(&mut filter, on);
                        list.set_filter(filter, window, cx);
                    });
                })
            };
            v_flex()
                .id("filters")
                .w(px(230.))
                .p_1()
                .gap_2()
                .text_size(ui::TEXT)
                .child(heading(tr!("filter.include")))
                .child(check("filter-unread", tr!("filter.unread"), filter.unread, |filter, on| filter.unread = on))
                .child(check("filter-flagged", tr!("filter.flagged"), filter.flagged, |filter, on| filter.flagged = on))
                .child(heading(tr!("filter.addressed")))
                .child(check("filter-to", tr!("filter.to_me"), filter.to_me, |filter, on| filter.to_me = on))
                .child(check("filter-cc", tr!("filter.cc_me"), filter.cc_me, |filter, on| filter.cc_me = on))
                .child(heading(tr!("filter.only")))
                .child(check("filter-files", tr!("filter.attachments"), filter.attachments, |filter, on| filter.attachments = on))
                .child(check("filter-vip", tr!("filter.vip"), filter.vip, |filter, on| filter.vip = on))
                .child(check("filter-today", tr!("filter.today"), filter.today, |filter, on| filter.today = on))
                .when(!accounts.is_empty(), |this| {
                    this.child(heading(tr!("filter.accounts"))).children(accounts.into_iter().map(|(id, name)| {
                        let list = list.clone();
                        // No account chosen means all of them.
                        Checkbox::new(("filter-account", id as u64)).label(name).checked(filter.accounts.contains(&id)).on_click(move |on, window, cx| {
                            let on = *on;
                            list.update(cx, |list, cx| {
                                let mut filter = list.listing.filter.clone();
                                filter.accounts.retain(|own| *own != id);
                                if on {
                                    filter.accounts.push(id);
                                }
                                list.set_filter(filter, window, cx);
                            });
                        })
                    }))
                })
                .child(ui::button("filter-off", Variant::Secondary, tr!("list.show_all")).mt_1().disabled(!filter.is_on()).on_click({
                    let list = list.clone();
                    move |_, window, cx| list.update(cx, |list, cx| list.set_filter(Filter::default(), window, cx))
                }))
        })
    }

    /// The categories of the inbox; the chosen one says its name, the others only show their icon and what is new.
    fn render_categories(&self, window: &mut Window, cx: &mut Context<MailList>) -> Option<Div> {
        if !self.has_categories(cx) {
            return None;
        }
        let places: Vec<(Option<Category>, f32)> = std::iter::once(None)
            .chain(Category::ALL.into_iter().map(Some))
            .map(|category| (category, ui::motion::folding(("category-opens", category.map_or(0, |category| category as usize + 1)), self.listing.category == category, window, cx)))
            .collect();
        let theme = cx.theme();
        let tabs = places.into_iter().map(|(category, open)| {
            let unread = category.map_or(0, |category| self.unread[category as usize]);
            let name = category_name(category);
            let icon: Icon = match category {
                None => AppIcon::Layers.into(),
                Some(Category::Primary) => IconName::User.into(),
                Some(Category::Transactions) => AppIcon::ShoppingCart.into(),
                Some(Category::Updates) => AppIcon::Newspaper.into(),
                Some(Category::Promotions) => AppIcon::Megaphone.into(),
            };
            let id = category.map_or("category-all", |category| ["category-primary", "category-transactions", "category-updates", "category-promotions"][category as usize]);
            let color = theme.muted_foreground.mix_oklab(theme.foreground, 1. - open);
            let count = (unread > 0).then(|| div().text_xs().child(if unread > 999 { "999+".to_string() } else { unread.to_string() }));
            let spoken = if unread > 0 { format!("{name}, {}", t!("list.unread", count = unread)) } else { name.clone() };
            // The name unfolds beside the icon while the one chosen before closes, and the gap before it with it.
            let label = (open > 0.).then(|| {
                let text = h_flex().h_full().flex_none().opacity(open).whitespace_nowrap().child(name);
                h_flex().flex_none().h_full().ml(px(8.) * (open - 1.)).child(ui::motion::Reveal::new((id, 0_usize), open, text).sideways())
            });
            gpui_kit::component::button::Button::new(id)
                .ghost_tab(open, color, cx)
                .icon(icon)
                .children(label)
                .children(count)
                .accessibility_label(spoken.clone())
                .tooltip(spoken)
                .on_click(cx.listener(move |this, _, window, cx| this.set_category(category, window, cx)))
        });
        Some(h_flex().flex_none().px_3().pb_2().gap_1().children(tabs))
    }

    /// The row under the search field that says what the list leaves out.
    fn render_filter(&self, cx: &mut Context<MailList>) -> Option<Div> {
        let filter = &self.listing.filter;
        if !filter.is_on() || self.listing.only.is_some() {
            return None;
        }
        let post = self.post.read(cx);
        let mut names: Vec<String> = [
            (filter.unread, "filter.unread"),
            (filter.flagged, "filter.flagged"),
            (filter.to_me, "filter.to_me"),
            (filter.cc_me, "filter.cc_me"),
            (filter.attachments, "filter.attachments"),
            (filter.vip, "filter.vip"),
            (filter.today, "filter.today"),
        ]
        .into_iter()
        .filter(|(on, _)| *on)
        .map(|(_, key)| t!(key).to_string())
        .collect();
        names.extend(filter.accounts.iter().filter_map(|id| post.account(*id)).map(|account| account.title().to_string()));
        let line = h_flex().flex_none().h(px(32.)).px_4().gap_2().text_xs().text_color(cx.theme().muted_foreground);
        Some(line.child(Icon::new(AppIcon::ListFilter).size_3p5()).child(div().flex_1().min_w_0().truncate().child(names.join(", "))).child(
            gpui_kit::component::button::Button::new("show-all").xsmall().label(tr!("list.show_all")).on_click(cx.listener(|this, _, window, cx| this.set_filter(Filter::default(), window, cx))),
        ))
    }

    /// The rows, or while they move the way they take. The list stays where it is meanwhile, with the keyboard in it.
    fn render_rows(&mut self, window: &mut Window, cx: &mut Context<MailList>) -> Div {
        let times = cx.theme().motion_tokens();
        let (normal, fast) = (times.duration_normal, times.duration_fast);
        let offset = self.state.read(cx).scroll_handle().base_handle().offset().y;
        self.motion.take_if(|motion| (motion.offset - offset).abs() > px(1.));
        let done = self.motion.as_ref().map_or(1., |motion| ui::motion::come(motion.since, normal, window, cx));
        self.motion.take_if(|_| done >= 1.);
        let solid = self.entered.map_or(1., |entered| ui::motion::come(entered, fast, window, cx));
        self.entered.take_if(|_| solid >= 1.);
        self.place_swipes(window, cx);
        let moving = self.motion.as_ref().map(|motion| {
            let rows = self.state.read(cx).delegate();
            let chosen: HashSet<i64> = self.chosen.iter().copied().collect();
            let beside = |line: &Line, by: isize| {
                let at = rows.find(line.conversation.key())?;
                let line = rows.line(IndexPath::new(at.row.checked_add_signed(by)?).section(at.section))?;
                chosen.get(&line.conversation.key())
            };
            let pieces = motion.at(done).enumerate().map(|(at, (what, part))| {
                let picture = match what {
                    What::Heading(title) => rows::day(title.clone(), cx).into_any_element(),
                    What::Line(line, dated) => {
                        let joined = (beside(line, -1).is_some(), beside(line, 1).is_some());
                        Item::picture(line.clone(), self.columns.clone(), *dated, rows.turned(line, window, cx), rows.swiped(line), chosen.contains(&line.conversation.key()), joined)
                            .into_any_element()
                    }
                };
                div().id(("moving", at)).absolute().left_0().w_full().top(part.top).h(part.height).overflow_hidden().opacity(part.solid).child(picture)
            });
            div().absolute().inset_0().overflow_hidden().children(pieces)
        });
        let list = div().size_full().key_context("Lines").opacity(if moving.is_some() { 0. } else { solid }).child(List::new(&self.state).p_0());
        // The first to hear of what two fingers do: a swipe does not scroll the list.
        let own = cx.weak_entity();
        let fingers = canvas(
            |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |bounds, hitbox, window, _| {
                window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
                    if phase == DispatchPhase::Capture && hitbox.should_handle_scroll(window) && own.update(cx, |this, cx| this.swipe(event, bounds, window, cx)).unwrap_or(false) {
                        cx.stop_propagation();
                    }
                });
            },
        );
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| this.shut_swipes(None, cx)))
            .on_mouse_move(cx.listener(|this, _, _, cx| this.pointer_moved(cx)))
            .child(fingers.absolute().size_full())
            .child(list)
            .children(moving)
    }

    /// What stands in place of the rows when there are none.
    fn render_empty(&self, cx: &App) -> AnyElement {
        // The last line folds away first.
        if self.motion.is_some() {
            return div().into_any_element();
        }
        let post = self.post.read(cx);
        let role = post.role_of(&self.listing.place);
        let coming = post.accounts.iter().any(|account| {
            let inside = post.folders.iter().any(|folder| folder.account == account.id && covers(&self.listing.place, folder) && !folder.complete);
            let started = post.folders.iter().any(|folder| folder.account == account.id);
            (inside || !started) && matches!(post.status(account.id), Status::Connecting | Status::Busy)
        });
        // Without an account that brings mail there is nothing to wait for, only something to do.
        let nobody = post.accounts.is_empty() && self.listing.place == Place::Role(Purpose::Inbox);
        let state = if nobody && post.known.iter().all(Account::is_local) {
            let add = ui::button("first-account", Variant::Secondary, tr!("command.add_account")).icon(IconName::Plus).on_click(|_, _, cx| ui::accounts::add(cx));
            EmptyState::new("no-accounts", AppIcon::AtSign, tr!("list.no_accounts")).description(tr!("list.no_accounts_hint")).child(add)
        } else if nobody {
            let open = ui::button("turn-on", Variant::Secondary, tr!("list.accounts_off_open")).on_click(|_, _, cx| ui::settings::open(ui::settings::Page::Accounts, cx));
            EmptyState::new("accounts-off", AppIcon::Power, tr!("list.accounts_off")).description(tr!("list.accounts_off_hint")).child(open)
        } else if matches!(self.listing.place, Place::Search { .. }) {
            if self.searching > 0 {
                return waiting(tr!("list.searching"), cx);
            }
            EmptyState::new("no-results", IconName::Search, tr!("list.nothing_found")).description(tr!("list.nothing_found_hint"))
        } else if self.listing.filter.is_on() {
            EmptyState::new("nothing-fits", AppIcon::ListFilter, tr!("list.nothing_fits")).description(tr!("list.nothing_fits_hint"))
        } else if coming {
            return ui::patiently("coming", rows::blanks(cx));
        } else {
            match (&self.listing.place, role) {
                _ if self.listing.category.is_some() => EmptyState::new("empty", IconName::Inbox, tr!("list.empty_category")),
                (_, Some(Purpose::Inbox)) => EmptyState::new("empty", IconName::Inbox, tr!("list.empty_inbox")).description(tr!("list.empty_inbox_hint")),
                (_, Some(Purpose::Drafts)) => EmptyState::new("empty", AppIcon::FilePenLine, tr!("list.empty_drafts")).description(tr!("list.empty_drafts_hint")),
                (_, Some(Purpose::Junk)) => EmptyState::new("empty", IconName::CircleCheck, tr!("list.empty_junk")),
                (_, Some(Purpose::Trash)) => EmptyState::new("empty", AppIcon::Trash, tr!("list.empty_trash")),
                (Place::Flagged(_), _) => EmptyState::new("empty", AppIcon::Flag, tr!("list.empty_flagged")).description(tr!("list.empty_flagged_hint")),
                (Place::Vip(_), _) => EmptyState::new("empty", IconName::Star, tr!("list.empty_vips")).description(tr!("list.empty_vips_hint")),
                (Place::Reminders, _) => EmptyState::new("empty", AppIcon::AlarmClock, tr!("list.empty_reminders")).description(tr!("list.empty_reminders_hint")),
                (Place::Smart(_), _) => EmptyState::new("empty", AppIcon::FolderCog, tr!("list.empty_smart")),
                _ => EmptyState::new("empty", IconName::FolderOpen, tr!("list.empty")),
            }
        };
        v_flex().size_full().pt(px(72.)).items_center().child(ui::appear("nothing", div().child(state), cx)).into_any_element()
    }
}

/// The way a sort starts: letters from A, everything else with the most of it first.
fn ascends(sort: Sort) -> bool {
    matches!(sort, Sort::From | Sort::To | Sort::Subject | Sort::Mailbox | Sort::Account)
}

/// The settings that change what the list reads.
#[derive(Clone, PartialEq)]
struct Looks {
    conversations: bool,
    related: bool,
    categories: bool,
    compact: bool,
    language: settings::Language,
}

impl Looks {
    fn of(cx: &App) -> Looks {
        let settings = cx.global::<Settings>();
        Looks { conversations: settings.conversations, related: settings.related, categories: settings.categories, compact: settings.compact, language: settings.language }
    }
}

trait GhostTab {
    /// A pill that is `open` as far as it is chosen.
    fn ghost_tab(self, open: f32, color: Hsla, cx: &App) -> Self;
}

impl GhostTab for gpui_kit::component::button::Button {
    fn ghost_tab(self, open: f32, color: Hsla, cx: &App) -> Self {
        use gpui_kit::component::button::ButtonVariants as _;
        let theme = cx.theme();
        self.ghost()
            .h(px(26.))
            .px_2()
            .rounded_full()
            .text_xs()
            .font_medium()
            .text_color(color)
            .when(open > 0., |this| this.bg(theme.foreground.opacity(if theme.is_dark() { 0.1 } else { 0.07 } * open)))
    }
}

fn waiting(text: SharedString, cx: &App) -> AnyElement {
    v_flex().size_full().pt(px(96.)).items_center().gap_3().text_sm().text_color(cx.theme().muted_foreground).child(Spinner::new()).child(text).into_any_element()
}

fn covers(place: &Place, folder: &betterletter_core::Folder) -> bool {
    match place {
        Place::Role(role) => folder.role == Some(*role),
        Place::Folder(id) => folder.id == *id,
        Place::Several(ids) => ids.contains(&folder.id),
        _ => false,
    }
}

fn until_midnight() -> Duration {
    let now = dates::now();
    let next = now.date().tomorrow().ok().and_then(|date| date.to_zoned_datetime(now.time_zone().clone()).ok());
    let seconds = next.map_or(3600, |next| next.timestamp().as_second() - now.timestamp().as_second());
    // Not longer than an hour: a computer that slept does not count the time.
    Duration::from_secs(seconds.clamp(1, 3600) as u64 + 1)
}

impl Render for MailList {
    fn render(&mut self, window: &mut Window, cx: &mut Context<MailList>) -> impl IntoElement {
        let scope = self.render_scope(cx);
        let filter = self.render_filter(cx);
        let categories = self.render_categories(window, cx);
        let columns = self.render_titles(cx);
        let field = (!self.searches_in_bar(cx)).then(|| div().flex_none().px_3().pb_2().child(self.render_field(CONTROL, window, cx)));
        v_flex()
            .size_full()
            .on_action(cx.listener(|this, _: &keys::SortUp, window, cx| this.set_sort(this.listing.sort, true, window, cx)))
            .on_action(cx.listener(|this, _: &keys::SortDown, window, cx| this.set_sort(this.listing.sort, false, window, cx)))
            .children(field)
            .children(ui::motion::at_times("categories", categories, window, cx))
            .children(ui::motion::at_times("scope", scope, window, cx))
            .children(ui::motion::at_times("filter-line", filter, window, cx))
            .children(columns)
            .child(self.render_rows(window, cx))
    }
}
