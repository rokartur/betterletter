//! The lines of the list: their texts, made once when they are read, and how they are drawn, as blocks of a few rows or
//! in columns.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::Arc;
use std::time::Instant;

use betterletter_core::{AccountId, Address, Addressed, Conversation, FolderId, Priority, Raise, Seal, ThreadId, compose};
use gpui_kit::component::list::{ListDelegate, ListState};
use gpui_kit::component::menu::ContextMenuExt as _;
use gpui_kit::component::skeleton::Skeleton;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, IndexPath, Selectable, SelectionKey, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use jiff::ZonedDateTime;
use rust_i18n::t;

pub use super::columns::SIDE;
use super::columns::{Columns, DOT, FLAG, MARK, place};
use super::drag::Dragging;
use super::swipe::{self, Swiped};
use super::{MailList, MailListEvent};
use crate::acts::Act;
use crate::dates::{self, Section};
use crate::post::{start_of, subject_of};
use crate::settings::{Column, Discard, Settings};
use crate::tr;
use crate::ui::icons::{AppIcon, filled};
use crate::ui::{self, flag_color};

pub const HEADING: Pixels = px(30.);
/// How far the messages of an unfolded conversation are set in, with a line along them, and in columns, without one.
const INSET: Pixels = px(20.);
const STEP: Pixels = px(16.);
/// How wide a subject in columns has to be for the start of the text after it.
const ROOMY: Pixels = px(340.);
/// How much of a message's text a screen reader says with its line, in characters.
const SPOKEN: usize = 160;

/// One line of the list with its texts ready to draw.
pub struct Line {
    pub conversation: Conversation,
    people: SharedString,
    /// The parts of `people` that wrote something unread.
    bold: Vec<Range<usize>>,
    /// Whose picture stands beside the line: the name and the address.
    face: (SharedString, SharedString),
    subject: SharedString,
    snippet: SharedString,
    /// Under a heading that says the day, and without one.
    date: SharedString,
    day: SharedString,
    full: SharedString,
    size: SharedString,
    count: u32,
    /// Whether its messages stand under it, where there are several.
    pub open: Option<bool>,
    /// The line is one of those messages.
    pub part: bool,
    /// Its account, where there are several.
    label: Option<SharedString>,
    /// The mailbox it is in, and whom it was sent to.
    mailbox: SharedString,
    to: SharedString,
    /// What put the line at the top.
    raised: Option<SharedString>,
}

/// What a line says about where its conversation is.
#[derive(Default)]
pub struct Whereabouts {
    pub accounts: HashMap<AccountId, SharedString>,
    pub mailboxes: HashMap<FolderId, SharedString>,
    /// The title over the names says already that the mail went to them.
    pub to: bool,
}

fn face_of(address: &Address) -> (SharedString, SharedString) {
    (address.display().to_string().into(), address.email.clone().into())
}

/// How many messages a line stands for. `related` are those of the conversation that are in other mailboxes.
pub fn count(conversation: &Conversation, related: bool) -> u32 {
    match conversation.single {
        Some(_) => 1,
        None if related => conversation.count,
        None => conversation.messages.len() as u32,
    }
}

impl Line {
    /// `open` when its messages stand under it.
    pub fn new(conversation: Conversation, whereabouts: &Whereabouts, related: bool, open: bool, now: &ZonedDateTime) -> Line {
        let (people, bold) = people(&conversation, whereabouts.to);
        // The one who wrote last, but not the user, who knows their own face.
        let writer = conversation.people.iter().find(|person| person.address.same(&conversation.writer.email) && !person.me);
        let face = writer.or_else(|| conversation.people.iter().rev().find(|person| !person.me)).or(conversation.people.first()).map(|person| face_of(&person.address)).unwrap_or_default();
        Line {
            people: people.into(),
            bold,
            face,
            subject: subject_of(&conversation.subject, conversation.seal),
            snippet: start_of(&conversation.snippet, conversation.seal),
            date: dates::under_heading(conversation.date, now).into(),
            day: dates::short(conversation.date, now).into(),
            full: dates::full(conversation.date, now.time_zone()).into(),
            size: crate::files::size_text(conversation.size).into(),
            count: count(&conversation, related),
            open: (count(&conversation, related) > 1).then_some(open),
            part: false,
            raised: conversation.raised.map(|(_, why)| match why {
                Raise::Reminder => tr!("list.reminded"),
                Raise::FollowUp => tr!("list.follow_up"),
            }),
            label: whereabouts.accounts.get(&conversation.account).cloned(),
            mailbox: whereabouts.mailboxes.get(&conversation.folder).cloned().unwrap_or_default(),
            to: conversation.to.iter().map(Address::display).collect::<Vec<_>>().join(", ").into(),
            conversation,
        }
    }

    /// One of the messages of a conversation. What it has in common with that is not said again.
    pub fn part(message: Conversation, of: &Conversation, whereabouts: &Whereabouts, now: &ZonedDateTime) -> Line {
        let mut line = Line::new(message, whereabouts, false, false, now);
        let own = &line.conversation;
        if own.outgoing || !own.people.is_empty() && own.people.iter().all(|person| person.me) {
            // Who gets it is said by the ones around it, and who wrote it is the matter here.
            line.people = if own.draft { SharedString::default() } else { tr!("list.me") };
            line.bold = own.unread.then_some(0..line.people.len()).into_iter().collect();
            line.face = face_of(&own.writer);
        }
        if line.snippet.is_empty() || compose::bare(&own.subject) != compose::bare(&of.subject) {
            line.snippet = [line.subject.as_str(), line.snippet.as_str()].into_iter().filter(|text| !text.is_empty()).collect::<Vec<_>>().join(" · ").into();
        }
        // Where it is when that is not where the conversation is.
        line.label = (own.folder != of.folder).then(|| line.mailbox.clone()).filter(|mailbox| !mailbox.is_empty());
        line.part = true;
        line
    }

    fn unread(&self) -> bool {
        self.conversation.unread
    }

    /// The lock of a line that is not for everyone to read.
    fn lock(&self) -> Option<Icon> {
        (self.conversation.seal == Seal::Encrypted).then(|| Icon::new(AppIcon::Lock).size_3().flex_none())
    }

    /// The line as a screen reader says it.
    fn spoken(&self) -> SharedString {
        let mut said = Vec::new();
        if self.part {
            said.push(t!("list.part").to_string());
        }
        if self.conversation.unread {
            said.push(t!("list.unread_one").to_string());
        }
        if self.conversation.seal == Seal::Encrypted && !self.conversation.snippet.trim().is_empty() {
            said.push(t!("seal.encrypted").to_string());
        }
        said.extend(self.raised.iter().map(|raised| raised.to_string()));
        // Nobody wants to hear five lines of each message on the way through the list.
        let start: String = self.snippet.chars().take(SPOKEN).collect();
        said.push(format!("{}. {}. {}. {start}", self.people, self.subject, self.day));
        if self.count > 1 {
            said.push(t!("list.messages", count = self.count).to_string());
        }
        said.join(". ").into()
    }
}

/// `Jan, Anna, Me`: a person alone by the whole name, several by their first names. Back come also the parts with
/// something unread from that person. `To:` stands before those the user wrote to, unless that is `known`.
fn people(conversation: &Conversation, known: bool) -> (String, Vec<Range<usize>>) {
    let mut text = if conversation.outgoing && !known && !conversation.people.is_empty() { format!("{} ", t!("list.to")) } else { String::new() };
    let mut bold = Vec::new();
    let alone = conversation.people.len() == 1;
    for (at, person) in conversation.people.iter().enumerate() {
        if at > 0 {
            text += ", ";
        }
        let start = text.len();
        if person.me && !(alone && !conversation.outgoing) {
            let me = t!("list.me");
            text += &if at > 0 { me.to_lowercase() } else { me.to_string() };
        } else {
            text += if alone { person.address.display() } else { person.address.short() };
        }
        if person.unread {
            bold.push(start..text.len());
        }
    }
    if conversation.people.is_empty() {
        text += &if conversation.outgoing || conversation.draft { t!("list.no_recipients") } else { t!("list.no_sender") };
    }
    (text, bold)
}

/// The lines under their headings; lines that are not sorted by date have one part without a heading.
pub type Sections = Vec<(Option<SharedString>, Vec<Arc<Line>>)>;

/// Each line comes with those that stand under it, whatever day they are of.
pub fn sections(lines: impl Iterator<Item = (Line, Vec<Line>)>, dated: bool, now: &ZonedDateTime) -> Sections {
    let whole = |(line, parts): (Line, Vec<Line>)| std::iter::once(line).chain(parts).map(Arc::new);
    if !dated {
        let lines: Vec<_> = lines.flat_map(whole).collect();
        return if lines.is_empty() { Vec::new() } else { vec![(None, lines)] };
    }
    let mut sections: Vec<(Section, Vec<Arc<Line>>)> = Vec::new();
    for line in lines {
        // What came back to the top is listed by the day it did.
        let section = Section::of(line.0.conversation.raised.map_or(line.0.conversation.date, |(at, _)| at), now);
        match sections.last_mut() {
            Some((last, lines)) if *last == section => lines.extend(whole(line)),
            _ => sections.push((section, whole(line).collect())),
        }
    }
    sections.into_iter().map(|(section, lines)| (Some(section.title(now).into()), lines)).collect()
}

/// The kit list's rows.
pub struct Rows {
    pub list: WeakEntity<MailList>,
    pub sections: Sections,
    pub loaded: bool,
    /// The rows on their way are the same place laid out in another way, so the chosen one may be out of view.
    pub relaid: bool,
    /// The columns of the compact list.
    pub columns: Columns,
    /// The conversations unfolded or folded last, and since when their arrows turn.
    turning: Option<(HashSet<ThreadId>, Instant)>,
    /// The lines that are pulled aside.
    pub swiped: Vec<Swiped>,
    /// The line a menu is open for.
    pub pointed: Option<i64>,
}

impl Rows {
    pub fn new(list: WeakEntity<MailList>) -> Rows {
        Rows { list, sections: Vec::new(), loaded: false, relaid: false, columns: Columns::default(), turning: None, swiped: Vec::new(), pointed: None }
    }

    pub fn len(&self) -> usize {
        self.sections.iter().map(|(_, lines)| lines.len()).sum()
    }

    pub fn lines(&self) -> impl Iterator<Item = &Arc<Line>> {
        self.sections.iter().flat_map(|(_, lines)| lines)
    }

    pub fn line(&self, ix: IndexPath) -> Option<&Arc<Line>> {
        self.sections.get(ix.section)?.1.get(ix.row)
    }

    pub fn find(&self, key: i64) -> Option<IndexPath> {
        self.sections.iter().enumerate().find_map(|(section, (_, lines))| lines.iter().position(|line| line.conversation.key() == key).map(|row| IndexPath::new(row).section(section)))
    }

    pub fn order(&self, key: i64) -> Option<usize> {
        self.lines().position(|line| line.conversation.key() == key)
    }

    pub fn nth(&self, at: usize) -> Option<i64> {
        self.lines().nth(at).map(|line| line.conversation.key())
    }

    /// What is chosen after the line that stood at `at` has gone: the one that took its place, or the last one. After a
    /// message of the conversation `of` it is another line of that, as long as there is one.
    pub fn follower(&self, at: usize, of: Option<ThreadId>) -> Option<i64> {
        let next = self.lines().nth(at).or_else(|| self.lines().last());
        let own = |line: &&Arc<Line>| of == Some(line.conversation.thread);
        next.filter(|line| of.is_none() || own(line)).or_else(|| self.lines().filter(own).last()).or(next).map(|line| line.conversation.key())
    }

    /// Notes which conversations were folded in the `old` rows and are not now, or the other way round.
    pub fn turn(&mut self, old: &Sections, now: Instant) {
        let before: HashMap<ThreadId, bool> = old.iter().flat_map(|(_, lines)| lines).filter_map(|line| Some((line.conversation.thread, line.open?))).collect();
        let turned: HashSet<ThreadId> = self.lines().filter(|line| line.open.is_some_and(|open| before.get(&line.conversation.thread) == Some(&!open))).map(|line| line.conversation.thread).collect();
        if !turned.is_empty() {
            self.turning = Some((turned, now));
        }
    }

    pub fn swiped(&self, line: &Line) -> Option<Swiped> {
        self.swiped.iter().find(|swiped| swiped.key == line.conversation.key()).copied()
    }

    /// How far the arrow of a line is turned down, from 0 to 1.
    pub fn turned(&self, line: &Line, window: &mut Window, cx: &App) -> f32 {
        let done = match &self.turning {
            Some((threads, since)) if threads.contains(&line.conversation.thread) => ui::motion::come(*since, cx.theme().motion_tokens().duration_normal, window, cx),
            _ => 1.,
        };
        if line.open == Some(true) { done } else { 1. - done }
    }

    /// How high all the rows are together.
    pub fn whole(&self, row: Pixels) -> Pixels {
        self.sections.iter().fold(px(0.), |whole, (title, lines)| whole + heading(title) + row * lines.len() as f32)
    }

    /// Where the row of `key` starts, from the top of all rows, each `row` high.
    pub fn top(&self, key: i64, row: Pixels) -> Option<Pixels> {
        let mut top = px(0.);
        for (title, lines) in &self.sections {
            top += heading(title);
            if let Some(at) = lines.iter().position(|line| line.conversation.key() == key) {
                return Some(top + row * at as f32);
            }
            top += row * lines.len() as f32;
        }
        None
    }

    /// The row at `y`, and how far inside it `y` is.
    pub fn at(&self, y: Pixels, row: Pixels) -> Option<(i64, Pixels)> {
        let mut top = px(0.);
        for (title, lines) in &self.sections {
            top += heading(title);
            let end = top + row * lines.len() as f32;
            if y < end {
                let at = ((y - top).max(px(0.)) / row) as usize;
                return lines.get(at).map(|line| (line.conversation.key(), y - top - row * at as f32));
            }
            top = end;
        }
        None
    }
}

fn heading(title: &Option<SharedString>) -> Pixels {
    if title.is_some() { HEADING } else { px(0.) }
}

/// What stands where the first lines will be, fainter from one to the next.
pub fn blanks(cx: &App) -> Div {
    let flat = cx.global::<Settings>().compact;
    let row = height(cx);
    let lines = (0..7).map(|at| {
        // The names and subjects under each other are not of one length.
        let (name, title) = ([0.42, 0.3, 0.5, 0.36][at % 4], [0.8, 0.62, 0.72, 0.9][at % 4]);
        let bar = |share: f32| Skeleton::new().h(px(9.)).w(relative(share)).rounded_sm();
        let line = if flat {
            h_flex().h(row).px_5().gap_4().child(bar(name * 0.4)).child(bar(title * 0.6))
        } else {
            v_flex().h(row).justify_center().gap_2().pl(px(26.)).pr_4().child(bar(name)).child(bar(title)).child(bar(0.96))
        };
        line.w_full().opacity(1. - at as f32 * 0.14)
    });
    v_flex().size_full().overflow_hidden().pt_2().child(v_flex().id("blanks").w_full().aria_label(tr!("list.coming")).children(lines))
}

/// The heading over the lines of a day.
pub fn day(title: SharedString, cx: &App) -> Div {
    h_flex().h(HEADING).px_4().pt_2().text_xs().font_medium().text_color(cx.theme().muted_foreground).child(title)
}

impl ListDelegate for Rows {
    type Item = Item;

    fn sections_count(&self, _: &App) -> usize {
        self.sections.len()
    }

    fn items_count(&self, section: usize, _: &App) -> usize {
        self.sections.get(section).map_or(0, |(_, lines)| lines.len())
    }

    fn item_key(&self, ix: IndexPath, _: &App) -> Option<SelectionKey> {
        // An index past the end still has to answer with a key, or the list would fall back to positions.
        Some(SelectionKey::from(self.line(ix).map_or(u64::MAX, |line| line.conversation.key() as u64)))
    }

    fn item_accessibility_label(&self, ix: IndexPath, _: &App) -> Option<SharedString> {
        self.line(ix).map(|line| line.spoken())
    }

    fn render_item(&mut self, ix: IndexPath, window: &mut Window, cx: &mut Context<ListState<Rows>>) -> Option<Item> {
        let dated = self.sections.get(ix.section)?.0.is_some();
        let line = self.line(ix)?.clone();
        let (turned, swiped, pointed) = (self.turned(&line, window, cx), self.swiped(&line), self.pointed == Some(line.conversation.key()));
        Some(Item { line, list: self.list.clone(), columns: self.columns.clone(), dated, turned, swiped, selected: false, joined: (false, false), pointed, still: false })
    }

    fn render_section_header(&mut self, section: usize, _: &mut Window, cx: &mut Context<ListState<Rows>>) -> Option<impl IntoElement> {
        Some(day(self.sections.get(section)?.0.clone()?, cx))
    }

    fn render_empty(&mut self, _: &mut Window, cx: &mut Context<ListState<Rows>>) -> impl IntoElement {
        if !self.loaded {
            return div().into_any_element();
        }
        match self.list.upgrade() {
            Some(list) => list.read(cx).render_empty(cx),
            None => div().into_any_element(),
        }
    }

    fn set_selected_index(&mut self, _: Option<IndexPath>, _: &mut Window, _: &mut Context<ListState<Rows>>) {}

    fn has_more(&self, _: &App) -> bool {
        self.loaded
    }

    fn load_more(&mut self, window: &mut Window, cx: &mut Context<ListState<Rows>>) {
        let list = self.list.clone();
        // The list asks while it draws, so the answer waits until it is done.
        cx.defer_in(window, move |_, window, cx| {
            let _ = list.update(cx, |list, cx| list.load_more(window, cx));
        });
    }
}

/// The heights of the three kinds of text in a line, at the size the user reads the list in.
fn leading(cx: &App) -> [Pixels; 3] {
    let scale = cx.global::<Settings>().list_text;
    [20., 18., 17.].map(|height: f32| px((height * scale).round()))
}

/// How high a line is with the settings of now.
pub fn height(cx: &App) -> Pixels {
    let settings = cx.global::<Settings>();
    if settings.compact {
        return px((28. * settings.list_text).round());
    }
    let [first, second, preview] = leading(cx);
    // Two pixels between the texts, eight above and below them, and one around the block.
    first + second + px(2.) + (preview + px(1.)) * f32::from(settings.preview) + px(19.)
}

/// A line as an element: who, the subject, how it starts.
#[derive(IntoElement)]
pub struct Item {
    line: Arc<Line>,
    list: WeakEntity<MailList>,
    columns: Columns,
    /// A heading over the line says its day.
    dated: bool,
    /// How far the arrow to its messages is turned down.
    turned: f32,
    /// Two fingers pulled it aside.
    swiped: Option<Swiped>,
    selected: bool,
    /// Whether the lines before and after are selected too: a run of them draws as one block.
    joined: (bool, bool),
    /// Its menu is open.
    pointed: bool,
    /// Only the picture of the line, for while the lines move.
    still: bool,
}

impl Item {
    pub fn picture(line: Arc<Line>, columns: Columns, dated: bool, turned: f32, swiped: Option<Swiped>, selected: bool, joined: (bool, bool)) -> Item {
        Item { line, list: WeakEntity::new_invalid(), columns, dated, turned, swiped, selected, joined, pointed: false, still: true }
    }
}

impl Selectable for Item {
    fn selected(mut self, selected: bool) -> Item {
        self.selected = selected;
        self
    }

    fn is_selected(&self) -> bool {
        self.selected
    }

    fn selected_neighbors(mut self, previous: bool, next: bool) -> Item {
        self.joined = (previous, next);
        self
    }
}

/// The marks a line can have, each an icon as high as its text.
struct Marks {
    vip: Option<AnyElement>,
    priority: Option<Icon>,
    blocked: Option<AnyElement>,
    muted: Option<AnyElement>,
    reply: Option<Icon>,
    forward: Option<Icon>,
    files: Option<Icon>,
    flag: Option<AnyElement>,
    remind: Option<AnyElement>,
}

impl Item {
    fn marks(&self, window: &mut Window, cx: &mut App) -> Marks {
        let conversation = &self.line.conversation;
        let (gray, warning, danger) = (cx.theme().muted_foreground, cx.theme().warning, cx.theme().danger);
        let of = |icon: Icon, color: Hsla| icon.size_3p5().flex_none().text_color(color);
        let quiet = |icon: AppIcon| of(icon.into(), gray);
        let flag = conversation.color.map(|color| of(filled(AppIcon::Flag), flag_color(color, cx)));
        // Those the user sets grow into their place; the picture of a line on its way has them as they are.
        let key = conversation.key() as u64;
        let mut set = |name: &'static str, icon: Option<Icon>| if self.still { icon.map(IntoElement::into_any_element) } else { ui::mark((name, key), icon, window, cx) };
        Marks {
            vip: set("vip", conversation.vip.then(|| of(filled(IconName::Star), warning))),
            priority: match conversation.priority {
                Priority::High => Some(of(IconName::CircleAlert.into(), danger)),
                Priority::Low => Some(of(IconName::ArrowDown.into(), gray)),
                Priority::Normal => None,
            },
            blocked: set("blocked", conversation.blocked.then(|| of(IconName::Ban.into(), danger))),
            muted: set("muted", conversation.muted.then(|| quiet(AppIcon::BellOff))),
            reply: conversation.answered.then(|| quiet(AppIcon::Reply)),
            forward: conversation.forwarded.then(|| quiet(AppIcon::Forward)),
            files: conversation.attachments.then(|| quiet(AppIcon::Paperclip)),
            flag: set("flag", flag),
            remind: set("remind", conversation.remind.map(|_| quiet(AppIcon::AlarmClock))),
        }
    }

    fn date(&self, cx: &App) -> Stateful<Div> {
        let (theme, full) = (cx.theme(), self.line.full.clone());
        // The heading is for the conversation, and its messages may be older.
        let date = if self.dated && !self.line.part { &self.line.date } else { &self.line.day };
        div()
            .id("date")
            .flex_none()
            .text_xs()
            .text_color(if self.line.unread() { theme.info } else { theme.muted_foreground })
            .child(date.clone())
            .tooltip(move |window, cx| Tooltip::new(full.clone()).build(window, cx))
    }

    /// The dot before what was not read, or as much of it as is left while it goes.
    fn dot(&self, unread: f32, cx: &App) -> Div {
        let size = px(8.) * (0.4 + 0.6 * unread);
        h_flex().flex_none().size_2().justify_center().when(unread > 0., |this| this.child(div().size(size).rounded_full().bg(cx.theme().info.opacity(unread))))
    }

    /// Three rows one under the other: who and when, the subject, how the text starts.
    fn block(&self, dot: Div, marks: Marks, cx: &App) -> Div {
        let (theme, settings, line, conversation) = (cx.theme(), cx.global::<Settings>(), &self.line, &self.line.conversation);
        let (unread, muted) = (conversation.unread, theme.muted_foreground);
        let [first, second, preview] = leading(cx);
        let text = |size: f32| px(size * settings.list_text);
        let heavy = settings.bold_unread;
        let bold: Vec<(Range<usize>, HighlightStyle)> = if heavy { line.bold.iter().map(|range| (range.clone(), FontWeight::SEMIBOLD.into())).collect() } else { Vec::new() };
        let draft = conversation.draft.then(|| div().flex_none().text_color(theme.danger).child(tr!("list.draft")));
        let tag = |text: SharedString| div().flex_none().max_w(px(110.)).truncate().px_1p5().rounded_sm().bg(theme.muted).text_size(px(11.)).line_height(px(15.)).text_color(muted).child(text);
        let addressed = settings.addressed.then_some(conversation.addressed).and_then(|addressed| match addressed {
            Addressed::To => Some(tag(tr!("list.addressed_to"))),
            Addressed::Cc => Some(tag(tr!("list.addressed_cc"))),
            Addressed::Else => None,
        });
        let people = h_flex()
            .h(first)
            .gap_1p5()
            .text_size(text(14.))
            .text_color(theme.foreground)
            .children(marks.vip)
            .children(draft)
            .child(div().min_w_0().truncate().child(StyledText::new(line.people.clone()).with_highlights(bold)))
            .children(self.unfolder(cx))
            .child(div().flex_1())
            .child(
                h_flex()
                    .flex_none()
                    .gap_1p5()
                    .children(marks.reply)
                    .children(marks.forward)
                    .children(marks.files)
                    .children(marks.remind)
                    .child(self.date(cx))
                    // The buttons that come up under the pointer take their place.
                    .group_hover("line", |this| this.invisible()),
            );
        let face = settings.avatars.then(|| div().flex_none().pt_px().child(ui::face(line.face.0.clone(), &line.face.1, px(if line.part { 24. } else { 32. }), cx)));
        let frame = |rows: Div| h_flex().size_full().items_start().gap_2().pl_2().pr_3().py_2().child(div().flex_none().w_2().pt((first - px(8.)) / 2.).child(dot)).children(face).child(rows);
        let rows = v_flex().flex_1().min_w_0().child(people);
        let lines = usize::from(settings.preview);
        let label = line.label.clone().map(tag);
        let start = |lines: usize| {
            div()
                .flex_1()
                .min_w_0()
                .max_h(preview * lines as f32)
                .line_height(preview)
                .overflow_hidden()
                .map(|this| if lines == 1 { this.truncate() } else { this.line_clamp(lines).text_ellipsis() })
                .child(line.snippet.clone())
        };
        if line.part {
            // The conversation over it has the subject, so there is room for one more line of the text.
            let lock = line.lock();
            let marked = lock.is_some() || conversation.priority != Priority::Normal || conversation.blocked || conversation.muted;
            let set = h_flex().h(preview).flex_none().gap_1p5().children(marks.priority).children(marks.blocked).children(marks.muted).children(lock);
            let size = settings.sizes.then(|| div().flex_none().text_xs().text_color(muted).child(line.size.clone()));
            return frame(
                rows.child(
                    h_flex()
                        .items_start()
                        .h(second + px(2.) + (preview + px(1.)) * lines as f32)
                        .pt(px(3.))
                        .gap_1p5()
                        .text_size(text(12.))
                        .line_height(preview)
                        .text_color(muted)
                        .when(marked, |this| this.child(set))
                        .child(start(lines + 1))
                        .children(size)
                        .children(label)
                        .children(marks.flag),
                ),
            );
        }
        let title = h_flex()
            .h(second)
            .gap_1p5()
            .text_size(text(13.))
            .children(marks.priority)
            .children(marks.blocked)
            .children(marks.muted)
            .children(line.lock().filter(|_| lines == 0).map(|lock| lock.text_color(muted)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .when(unread && heavy, |this| this.font_medium())
                    .text_color(if unread { theme.foreground } else { theme.secondary_foreground })
                    .child(line.subject.clone()),
            )
            .children(settings.sizes.then(|| div().flex_none().text_xs().text_color(muted).child(line.size.clone())))
            .children(marks.flag);
        let raised = line.raised.clone().map(|text| h_flex().flex_none().gap_1().text_color(theme.warning).child(Icon::new(AppIcon::BellRing).size_3()).child(text));
        // The account stands where it takes the least room: beside a preview of one line, else beside the subject, for all
        // of several lines would give way to it.
        let (mut title, mut raised, mut tags) = (title, raised, [addressed, label]);
        if lines != 1 {
            title = title.children(raised.take()).children(std::mem::take(&mut tags).into_iter().flatten());
        }
        let below = (lines > 0).then(|| {
            let words = h_flex().flex_1().min_w_0().items_start().gap_1().children(line.lock().map(|lock| h_flex().flex_none().h(preview).child(lock))).child(start(lines));
            h_flex()
                .items_start()
                .h((preview + px(1.)) * lines as f32)
                .pt_px()
                .gap_2()
                .text_size(text(12.))
                .line_height(preview)
                .text_color(muted)
                .children(raised)
                .child(words)
                .children(tags.into_iter().flatten())
        });
        frame(rows.child(title.mt(px(2.))).children(below))
    }

    /// How many messages the conversation has, with the arrow that opens their lines under it.
    fn unfolder(&self, cx: &App) -> Option<impl IntoElement + use<>> {
        use gpui_kit::component::button::{Button, ButtonVariants as _};
        let open = self.line.open?;
        let (list, thread, muted) = (self.list.clone(), self.line.conversation.thread, cx.theme().muted_foreground);
        let name = if open { tr!("list.fold") } else { tr!("list.unfold") };
        let content = h_flex().gap_0p5().text_xs().text_color(muted).child(self.line.count.to_string()).child(Icon::new(IconName::ChevronRight).size_3().rotate(percentage(0.25 * self.turned)));
        Some(
            Button::new("unfold")
                .ghost()
                .xsmall()
                .flex_none()
                .h(px(18.))
                .px_1()
                .child(content)
                .accessibility_label(format!("{name}, {}", t!("list.messages", count = self.line.count)))
                .tooltip(name)
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    let _ = list.update(cx, |list, cx| list.unfold(&[thread], !open, window, cx));
                }),
        )
    }

    /// One row in columns, each with what it says about the conversation.
    fn row(&self, dot: Div, marks: Marks, cx: &App) -> Div {
        let (theme, settings, line) = (cx.theme(), cx.global::<Settings>(), &self.line);
        let muted = theme.muted_foreground;
        let text = |size: f32| px(size * settings.list_text);
        let heavy = settings.bold_unread && line.unread();
        let bold: Vec<(Range<usize>, HighlightStyle)> = if heavy { line.bold.iter().map(|range| (range.clone(), FontWeight::SEMIBOLD.into())).collect() } else { Vec::new() };
        let quiet = |words: &SharedString| div().min_w_0().truncate().text_size(text(12.)).text_color(muted).child(words.clone());
        let Marks { vip, priority, blocked, muted: silent, reply, forward, files, flag, remind } = marks;
        // Without a column of its own the clip stands before the subject.
        let (clip, files) = if self.columns.has(Column::Files) { (None, files) } else { (files, None) };
        let roomy = settings.preview > 0 && self.columns.width(Column::Subject) > ROOMY * settings.list_text;
        let draft = line.conversation.draft.then(|| div().flex_none().text_color(theme.danger).child(tr!("list.draft")));
        let raised = line.raised.clone().map(|words| h_flex().flex_none().gap_1().text_size(text(12.)).text_color(theme.warning).child(Icon::new(AppIcon::BellRing).size_3()).child(words));
        // Its messages stand further in than the conversation, in the first column that has words.
        let (named, step) = (self.columns.has(Column::People), if line.part { STEP } else { px(0.) });
        let (unfolder, there) = if named { (self.unfolder(cx).map(IntoElement::into_any_element), None) } else { (None, self.unfolder(cx).map(IntoElement::into_any_element)) };
        let mut who = Some(h_flex().min_w_0().gap_1p5().pl(step).children(vip).child(div().min_w_0().truncate().child(StyledText::new(line.people.clone()).with_highlights(bold))).children(unfolder));
        let mut what = Some(
            h_flex()
                .flex_1()
                .min_w_0()
                .gap_1p5()
                .when(!named, |this| this.pl(step))
                .children(there)
                .children(priority)
                .children(blocked)
                .children(silent)
                .children(reply)
                .children(forward)
                .children(remind)
                .children(clip)
                .children(line.lock().map(|lock| lock.text_color(muted)))
                .children(raised)
                .children(draft)
                .map(|this| match line.part {
                    // The subject is that of the conversation.
                    true => this.child(quiet(&line.snippet).flex_1()),
                    false => this
                        .child(div().min_w_0().truncate().when(heavy, |this| this.font_medium()).when(roomy, |this| this.flex_none().max_w(relative(0.7))).child(line.subject.clone()))
                        .when(roomy, |this| this.child(quiet(&line.snippet).flex_1())),
                }),
        );
        let mut files = files;
        let cells = self.columns.iter().map(|(column, width)| {
            let cell = place(h_flex(), column, width).h_full().pr_2().overflow_hidden().when(self.columns.ends(column), |cell| cell.justify_end());
            match column {
                Column::People => cell.children(who.take()),
                Column::To => cell.child(quiet(&line.to)),
                Column::Subject => cell.children(what.take()),
                Column::Files => cell.children(files.take()),
                Column::Mailbox => cell.child(quiet(&line.mailbox)),
                Column::Account => cell.children(line.label.as_ref().map(quiet)),
                Column::Size => cell.child(quiet(&line.size)),
                Column::Date => cell.child(self.date(cx).text_size(text(12.))),
            }
        });
        let mark = |width: Pixels| h_flex().flex_none().h_full().w(width);
        h_flex().size_full().text_size(text(13.)).child(mark(DOT).pl(MARK).child(dot)).child(mark(FLAG).children(flag)).children(cells.collect::<Vec<_>>())
    }

    /// The things most done to a line, over its date while the pointer is on it. In columns they lie on `ground`, so that
    /// nothing shows through.
    fn quick(&self, ground: Hsla, cx: &App) -> Div {
        let (key, conversation) = (self.line.conversation.key(), &self.line.conversation);
        let button = |id: &'static str, icon: Icon, name: SharedString, act: Act| {
            let list = self.list.clone();
            gpui_kit::component::button::Button::new(id).xsmall().icon(icon).tooltip(name).on_click(move |_, _, cx| {
                cx.stop_propagation();
                let _ = list.update(cx, |list, cx| {
                    let targets = list.targets(key, cx);
                    cx.emit(MailListEvent::Act(act, targets));
                });
            })
        };
        let settings = cx.global::<Settings>();
        let (flag, name, act) = match conversation.color {
            Some(_) => (AppIcon::FlagOff, tr!("list.unflag"), Act::Flag(None)),
            None => (AppIcon::Flag, tr!("list.flag"), Act::Flag(Some(settings.flag))),
        };
        let archive = button("quick-archive", AppIcon::Archive.into(), tr!("command.archive"), Act::Archive);
        let trash = button("quick-trash", AppIcon::Trash.into(), tr!("command.trash"), Act::Trash);
        let buttons = h_flex().gap_1().child(button("quick-flag", flag.into(), name, act)).map(|this| match settings.discard {
            Discard::Trash => this.child(archive).child(trash),
            Discard::Archive => this.child(trash).child(archive),
        });
        let over = h_flex().absolute().invisible().group_hover("line", |this| this.visible());
        if settings.compact {
            let fade = div().h_full().w(px(28.)).bg(linear_gradient(90., linear_color_stop(ground.opacity(0.), 0.), linear_color_stop(ground, 1.)));
            return over.top_0().bottom_0().right_0().child(fade).child(buttons.h_full().pr(px(6.)).rounded_r(px(6.)).bg(ground));
        }
        over.top(px(5.)).right(px(6.)).child(buttons)
    }
}

impl RenderOnce for Item {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let flat = cx.global::<Settings>().compact;
        let font = Some(cx.global::<Settings>().list_font.clone()).filter(|font| !font.is_empty());
        let inset = if self.line.part && !flat { SIDE + INSET } else { SIDE };
        let beside = self.swiped.and_then(|swiped| swipe::button(&self.line, swiped, inset, &self.list, window, cx));
        let unread = self.line.unread();
        let unread = if self.still { f32::from(u8::from(unread)) } else { ui::motion::folding(("unread", self.line.conversation.key() as u64), unread, window, cx) };
        let dot = self.dot(unread, cx);
        let marks = self.marks(window, cx);
        let content = if flat { self.row(dot, marks, cx) } else { self.block(dot, marks, cx) }.when_some(font, |this, font| this.font_family(font));
        let row = height(cx);
        let theme = cx.theme();
        let (dark, key) = (theme.is_dark(), self.line.conversation.key());
        let radius = if flat { px(6.) } else { theme.radius };
        // A rule can paint a line; the choice shows over its colour.
        let paint = self.line.conversation.paint.map(|color| flag_color(color, cx).opacity(if dark { 0.18 } else { 0.14 }));
        let (current, hover) = (theme.foreground.opacity(if dark { 0.1 } else { 0.07 }), theme.foreground.opacity(if dark { 0.05 } else { 0.035 }));
        let (current, hover) = match paint {
            Some(paint) => (paint.blend(current), paint.blend(hover)),
            None => (current, hover),
        };
        // The picture of a line has them too: the one under the pointer keeps its look while the lines move.
        let quick = self.swiped.is_none().then(|| self.quick(theme.background.blend(if self.selected { current } else { hover }), cx));
        let (list, still) = (self.list.clone(), self.still);
        let block = div()
            .id("line")
            .relative()
            .size_full()
            .when_some(self.swiped, |this, swiped| this.left(px(swiped.by)))
            .rounded(radius)
            .when(self.selected && self.joined.0, |this| this.rounded_t_none())
            .when(self.selected && self.joined.1, |this| this.rounded_b_none())
            .when_some(paint, |this, paint| this.bg(paint))
            .when(self.selected, |this| this.bg(current))
            .border_1()
            .border_color(if self.pointed && !self.selected { theme.ring } else { transparent_black() })
            .group("line")
            .when(!self.selected, |this| this.hover(|this| this.bg(hover)))
            .child(content)
            .children(quick);
        let rail = (self.line.part && !flat).then(|| div().absolute().top_0().bottom_0().left(SIDE + px(12.)).w_px().bg(theme.border));
        let frame = div().relative().w_full().h(row).pl(inset).pr(SIDE).when(!self.joined.0, |this| this.pt_px()).when(!self.joined.1, |this| this.pb_px()).children(rail).children(beside);
        if still {
            return frame.child(block);
        }
        let block =
            block.on_drag(Dragging::new(self.list.clone(), key), |dragging, grip, _, cx| dragging.begin(grip, cx)).external_drag_payload(Dragging::files).context_menu(move |menu, window, cx| {
                match list.upgrade() {
                    Some(list) => MailList::menu(&list, menu, key, window, cx),
                    None => menu,
                }
            });
        frame.child(block)
    }
}

#[cfg(test)]
#[allow(clippy::single_range_in_vec_init, reason = "one part in bold is what these mean")]
mod tests {
    use betterletter_core::{Address, Conversation, Person};
    use gpui_kit::px;

    use super::{Line, Rows, Whereabouts, people, sections};
    use crate::dates;

    fn person(name: &str, me: bool, unread: bool) -> Person {
        Person { address: Address::new(name, format!("{}@example.com", name.to_lowercase())), me, unread }
    }

    #[test]
    fn people_are_named_as_in_a_letter() {
        let _language = crate::tests::language("en");
        let of = |people: Vec<Person>, outgoing| Conversation { people, outgoing, ..Conversation::default() };
        assert_eq!(people(&of(vec![person("Jan Kowalski", false, true)], false), false), ("Jan Kowalski".into(), vec![0..12]));
        let (text, bold) = people(&of(vec![person("Jan Kowalski", false, false), person("Anna Nowak", true, false), person("Ola Lis", false, true)], false), false);
        assert_eq!((text.as_str(), &text[bold[0].clone()]), ("Jan, me, Ola", "Ola"));
        let sent = of(vec![person("Jan Kowalski", false, false)], true);
        assert_eq!((people(&sent, false).0.as_str(), people(&sent, true).0.as_str()), ("To: Jan Kowalski", "Jan Kowalski"));
    }

    #[test]
    fn messages_stand_under_their_conversation_whatever_their_day() {
        let _language = crate::tests::language("en");
        let now = dates::now();
        let at = now.timestamp().as_second();
        let whole = |thread: i64, parts: &[i64]| {
            let of = Conversation { thread, count: parts.len() as u32, date: at, subject: "Re: Plan".into(), folder: 1, ..Conversation::default() };
            let part = |id: &i64| {
                let days = id % 10;
                let own = Conversation {
                    thread,
                    single: Some(*id),
                    date: at - days * 86400,
                    subject: "Plan".into(),
                    snippet: "Tak".into(),
                    folder: 1 + i64::from(days == 2),
                    outgoing: days == 2,
                    ..Conversation::default()
                };
                Line::part(own, &of, &Whereabouts { mailboxes: [(2, "Sent".into())].into(), ..Whereabouts::default() }, &now)
            };
            let own = parts.iter().map(part).collect();
            (Line::new(of, &Whereabouts::default(), true, !parts.is_empty(), &now), own)
        };
        let mut rows = Rows::new(gpui_kit::WeakEntity::new_invalid());
        rows.sections = sections([whole(1, &[]), whole(2, &[20, 21, 22]), whole(3, &[])].into_iter(), true, &now);
        assert_eq!(rows.sections.len(), 1);
        assert_eq!(rows.lines().map(|line| (line.conversation.key(), line.part)).collect::<Vec<_>>(), [(1, false), (2, false), (-20, true), (-21, true), (-22, true), (3, false)]);
        let sent = rows.line(rows.find(-22).unwrap()).unwrap();
        assert_eq!((sent.people.as_str(), sent.label.as_deref(), sent.snippet.as_str(), sent.open), ("Me", Some("Sent"), "Tak", None));
        // Once a message goes, another one of the same conversation is chosen, not the conversation after it.
        rows.sections = sections([whole(1, &[]), whole(2, &[20, 21]), whole(3, &[])].into_iter(), true, &now);
        assert_eq!([2, 3, 4].map(|at| rows.follower(at, Some(2))), [Some(-20), Some(-21), Some(-21)]);
        assert_eq!([1, 4, 9].map(|at| rows.follower(at, None)), [Some(2), Some(3), Some(3)]);
        assert_eq!(rows.follower(2, Some(7)), Some(-20));
    }

    #[test]
    fn a_row_is_found_where_it_is_drawn() {
        let _language = crate::tests::language("en");
        let now = dates::now();
        let at = now.timestamp().as_second();
        let lines = (0..10).map(|n| {
            let conversation = Conversation { thread: n + 1, date: at - n * 40 * 86400, ..Conversation::default() };
            (Line::new(conversation, &Whereabouts::default(), true, false, &now), Vec::new())
        });
        let mut rows = Rows::new(gpui_kit::WeakEntity::new_invalid());
        rows.sections = sections(lines, true, &now);
        assert!(rows.sections.len() > 2 && rows.len() == 10);
        for key in 1..=10 {
            let top = rows.top(key, px(80.)).unwrap();
            assert_eq!(rows.at(top + px(5.), px(80.)), Some((key, px(5.))));
        }
        assert_eq!(rows.at(px(1e6), px(80.)), None);
    }
}
