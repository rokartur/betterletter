//! The compact list: one line for each conversation, in columns that the user chooses, moves and pulls wider. What does
//! not fit gives way to the subject.

use std::collections::BTreeMap;
use std::ops::Range;
use std::rc::Rc;
use std::time::Duration;

use betterletter_core::{Place, Role as Purpose, Sort};
use gpui_kit::base::{InteractiveElementExt as _, ResizeHandleRenderer, ResizeHandleState, resize_handle};
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::MailList;
use crate::menus::sort_name;
use crate::settings::{self, Column, Settings};
use crate::tr;
use crate::ui::icons::AppIcon;
use crate::ui::{Ghost, reordered};

/// How high the titles are.
const TITLES: Pixels = px(28.);
/// What is left free at both ends of a line, for its rounded block.
pub const SIDE: Pixels = px(6.);
/// Before the columns stand the dot of what was not read and the flag.
pub const DOT: Pixels = px(20.);
pub const FLAG: Pixels = px(23.);
/// How far into their places these two marks are.
pub const MARK: Pixels = px(5.);
/// How far before the next column the line between two titles stands.
const GAP: Pixels = px(5.);
/// What a subject needs to say something, and with how little it still makes do.
const SUBJECT: f32 = 190.;
const TIGHT: f32 = 110.;
/// The columns that go for it, the first one first.
const GIVE_WAY: [Column; 5] = [Column::Size, Column::To, Column::Account, Column::Mailbox, Column::Files];

/// How far a column can be pulled.
fn range(column: Column) -> Range<f32> {
    match column {
        Column::Files => 26.0..60.0,
        Column::Size | Column::Date => 56.0..220.0,
        _ => 72.0..480.0,
    }
}

/// What a click on the title sorts by.
fn sort_of(column: Column, outgoing: bool) -> Sort {
    match column {
        Column::People if outgoing => Sort::To,
        Column::People => Sort::From,
        Column::To => Sort::To,
        Column::Subject => Sort::Subject,
        Column::Files => Sort::Attachments,
        Column::Mailbox => Sort::Mailbox,
        Column::Account => Sort::Account,
        Column::Size => Sort::Size,
        Column::Date => Sort::Date,
    }
}

/// The columns as they stand in a list of some width, from the left.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Columns(Rc<[(Column, Pixels)]>);

impl Columns {
    /// `scale` is the size of the texts, `useful` tells which columns say anything about the lines there are.
    pub fn fit(columns: &[Column], widths: &BTreeMap<Column, f32>, scale: f32, useful: impl Fn(Column) -> bool, wide: Pixels) -> Columns {
        let mut shown: Vec<(Column, f32)> =
            columns.iter().filter(|column| **column != Column::Subject && useful(**column)).map(|column| (*column, (widths.get(column).copied().unwrap_or(column.usual()) * scale).round())).collect();
        let wide = f32::from(wide - SIDE * 2. - DOT - FLAG);
        let room = |shown: &[(Column, f32)]| wide - shown.iter().map(|(_, width)| width).sum::<f32>();
        let least = SUBJECT * scale;
        for column in GIVE_WAY {
            if room(&shown) >= least {
                break;
            }
            shown.retain(|(own, _)| *own != column);
        }
        let lacking = least - room(&shown);
        if lacking > 0.
            && let Some((_, width)) = shown.iter_mut().find(|(column, _)| *column == Column::People)
        {
            *width = width.min((*width - lacking).max(96. * scale));
        }
        if room(&shown) < TIGHT * scale {
            shown.retain(|(column, _)| *column != Column::Date);
        }
        let subject = room(&shown).max(40.);
        let before = |column: &Column| columns.iter().take_while(|own| **own != Column::Subject).any(|own| own == column);
        let at = shown.iter().filter(|(column, _)| before(column)).count();
        shown.insert(at, (Column::Subject, subject));
        Columns(shown.into_iter().map(|(column, width)| (column, px(width))).collect())
    }

    pub fn iter(&self) -> impl Iterator<Item = (Column, Pixels)> {
        self.0.iter().copied()
    }

    pub fn has(&self, column: Column) -> bool {
        self.iter().any(|(own, _)| own == column)
    }

    pub fn width(&self, column: Column) -> Pixels {
        self.iter().find(|(own, _)| *own == column).map_or(px(0.), |(_, width)| width)
    }

    /// Whether what is in the column stands at its end, as numbers do. Before a column that starts at the left it would
    /// run into it, so only the last ones do.
    pub fn ends(&self, column: Column) -> bool {
        self.iter().skip_while(|(own, _)| *own != column).all(|(own, _)| matches!(own, Column::Size | Column::Date))
    }

    /// Where the columns start, from the left of the list, and where the last one ends.
    fn starts(&self) -> Vec<Pixels> {
        let mut at = SIDE + DOT + FLAG;
        let mut starts = vec![at];
        for (_, width) in self.iter() {
            at += width;
            starts.push(at);
        }
        starts
    }

    /// The edges between the columns: where each is, whether that is after the subject, and the column that gets wider
    /// or narrower with it. The subject fills what is left, so before it a column is pulled at its end and after it at
    /// its start.
    fn edges(&self) -> Vec<(Pixels, bool, Column)> {
        let subject = self.iter().position(|(column, _)| column == Column::Subject).unwrap_or(0);
        let starts = self.starts();
        (1..self.0.len()).map(|at| (starts[at], at > subject, self.0[if at <= subject { at - 1 } else { at }].0)).collect()
    }

    /// How wide `column` is with its edge at `x`, as long as the subject keeps what it needs.
    fn pulled(&self, column: Column, x: Pixels, scale: f32) -> Option<f32> {
        let at = self.iter().position(|(own, _)| own == column)?;
        let subject = self.iter().position(|(own, _)| own == Column::Subject)?;
        let starts = self.starts();
        let to = if at < subject { x - starts[at] } else { starts[at + 1] - x };
        let spare = f32::from(self.width(Column::Subject)) - SUBJECT * scale;
        let most = f32::from(self.width(column)) + spare.max(0.);
        let Range { start, end } = range(column);
        Some((f32::from(to).min(most) / scale).clamp(start, end).round())
    }
}

/// The edge of a column on the pointer; the edge itself follows it.
#[derive(Clone, Copy)]
struct Edge(Column);

impl Render for Edge {
    fn render(&mut self, _: &mut Window, _: &mut Context<Edge>) -> impl IntoElement {
        Empty
    }
}

/// The title of a column on its way to another place.
struct Title(Column);

/// The columns to choose from, those on marked.
pub fn choose_columns(mut menu: PopupMenu, cx: &App) -> PopupMenu {
    let settings = cx.global::<Settings>();
    for column in Column::ALL {
        let on = settings.columns.contains(&column);
        let item = PopupMenuItem::new(column_name(column)).checked(on).disabled(column == Column::Subject);
        menu = menu.item(item.on_click(move |_, _, cx| settings::change(cx, |settings| settings.toggle_column(column))));
    }
    let changed = settings.columns != Settings::default().columns || !settings.column_widths.is_empty();
    menu.separator().item(PopupMenuItem::new(tr!("columns.usual")).disabled(!changed).on_click(|_, _, cx| usual_columns(cx)))
}

/// The columns as they were before the user touched them.
pub fn usual_columns(cx: &mut App) {
    settings::change(cx, |settings| {
        let usual = Settings::default();
        (settings.columns, settings.column_widths) = (usual.columns, usual.column_widths);
    });
}

pub fn column_name(column: Column) -> SharedString {
    sort_name(sort_of(column, false))
}

impl MailList {
    /// Takes the width the list has now. The columns that do not fit into it are left out.
    pub fn fit(&mut self, wide: Pixels, cx: &mut Context<MailList>) {
        self.wide = wide;
        let settings = cx.global::<Settings>();
        let columns = if settings.compact {
            let widths = self.pulled.as_ref().map_or(&settings.column_widths, |(widths, _)| widths);
            Columns::fit(&settings.columns, widths, settings.list_text, |column| self.tells(column, cx), wide)
        } else {
            Columns::default()
        };
        if self.columns != columns {
            self.columns = columns.clone();
            self.state.update(cx, |state, cx| {
                state.delegate_mut().columns = columns;
                cx.notify();
            });
            cx.notify();
        }
    }

    /// Whether a column differs from line to line in this place.
    fn tells(&self, column: Column, cx: &App) -> bool {
        let post = self.post.read(cx);
        let place = &self.listing.place;
        match column {
            Column::To => !self.is_outgoing(cx),
            Column::Mailbox => !matches!(place, Place::Role(_) | Place::Folder(_) | Place::Vip(_)),
            Column::Account => post.accounts.len() > 1 && !matches!(place, Place::Folder(_)),
            _ => true,
        }
    }

    pub(super) fn is_outgoing(&self, cx: &App) -> bool {
        matches!(self.post.read(cx).role_of(&self.listing.place), Some(Purpose::Sent | Purpose::Drafts))
    }

    /// The titles of the columns: a click sorts by one, dragging moves it, and its edge pulls it wider.
    pub(super) fn render_titles(&self, cx: &mut Context<MailList>) -> Option<impl IntoElement + use<>> {
        if !cx.global::<Settings>().compact {
            return None;
        }
        let theme = cx.theme();
        let (border, ink, over) = (theme.border, theme.foreground, theme.foreground.opacity(0.06));
        let (sort, ascending) = (self.listing.sort, self.listing.ascending);
        let outgoing = self.is_outgoing(cx);
        let mark = |id: &'static str, by: Sort, icon: AnyElement, width: Pixels| {
            let name = sort_name(by);
            h_flex()
                .id(id)
                .role(Role::Button)
                .aria_label(name.clone())
                .flex_none()
                .h_full()
                .w(width)
                .pl(MARK)
                .cursor_pointer()
                .when(sort == by, |this| this.text_color(ink))
                .hover(|this| this.text_color(ink))
                .tooltip(move |window, cx| Tooltip::new(name.clone()).build(window, cx))
                .on_click(cx.listener(move |this, _, window, cx| this.sort_by(by, window, cx)))
                .child(icon)
        };
        let dot = div().size(px(6.)).rounded_full().bg(if sort == Sort::Unread { ink } else { theme.muted_foreground }).into_any_element();
        let marks = [mark("by-unread", Sort::Unread, dot, DOT), mark("by-flag", Sort::Flag, Icon::new(AppIcon::Flag).size_3().into_any_element(), FLAG)];
        let titles: Vec<_> = self
            .columns
            .iter()
            .map(|(column, width)| {
                let by = sort_of(column, outgoing);
                let name = sort_name(by);
                let arrow = (sort == by && column != Column::Files).then(|| Icon::new(if ascending { IconName::ChevronUp } else { IconName::ChevronDown }).size_3().flex_none());
                let label = match column {
                    Column::Files => Icon::new(AppIcon::Paperclip).size_3().into_any_element(),
                    _ => div().min_w_0().truncate().child(name.clone()).into_any_element(),
                };
                let dragged = name.clone();
                h_flex()
                    .id(("column", column as usize))
                    .role(Role::ColumnHeader)
                    .aria_label(name.clone())
                    .map(|this| place(this, column, width))
                    .h_full()
                    .pr_2()
                    .gap_1()
                    .overflow_hidden()
                    .cursor_pointer()
                    .when(self.columns.ends(column), |this| this.justify_end())
                    .when(sort == by, |this| this.text_color(ink))
                    .hover(|this| this.text_color(ink))
                    .child(label)
                    .children(arrow)
                    .when(column == Column::Files, |this| this.tooltip(move |window, cx| Tooltip::new(name.clone()).build(window, cx)))
                    .on_click(cx.listener(move |this, _, window, cx| this.sort_by(by, window, cx)))
                    .on_drag(Title(column), move |_, grip, _, cx| Ghost::new(None, dragged.clone(), grip, cx))
                    .drag_over::<Title>(move |style, title, _, _| if title.0 == column { style } else { style.bg(over) })
                    .on_drop(move |title: &Title, _, cx| {
                        let moved = title.0;
                        settings::change(cx, move |settings| settings.columns = reordered(std::mem::take(&mut settings.columns), moved, Some(column)));
                    })
            })
            .collect();
        let end = self.columns.starts().last().copied().unwrap_or_default() + SIDE;
        let edges: Vec<_> = self
            .columns
            .edges()
            .into_iter()
            .map(|(x, after, column)| {
                let handle = resize_handle(("column-edge", column as usize), Axis::Horizontal)
                    .with_appearance(grip())
                    .on_drag(Edge(column), |edge: &Edge, _, _, cx| cx.new(|_| *edge))
                    .on_double_click(cx.listener(move |this, _, _, cx| this.pull(column, None, cx)));
                // What is after the subject keeps to the right side, also while the list slides.
                let line = div().absolute().top_0().bottom_0().w(px(1.)).child(handle);
                if after { line.right(end - x + GAP - px(1.)) } else { line.left(x - GAP) }
            })
            .collect();
        Some(
            h_flex()
                .id("titles")
                .relative()
                .flex_none()
                .h(TITLES)
                .px(SIDE)
                .border_b_1()
                .border_color(border)
                .text_xs()
                .text_color(theme.muted_foreground)
                .on_drag_move(cx.listener(|this, event: &DragMoveEvent<Edge>, _, cx| {
                    let (column, x) = (event.drag(cx).0, event.event.position.x - event.bounds.left() + GAP);
                    let scale = cx.global::<Settings>().list_text;
                    if let Some(width) = this.columns.pulled(column, x, scale) {
                        this.pull(column, Some(width), cx);
                    }
                }))
                .children(marks)
                .children(titles)
                .children(edges)
                .context_menu(|menu, _, cx| choose_columns(menu, cx)),
        )
    }

    /// Gives a column another width, or its usual one, and remembers it once the pointer rests.
    fn pull(&mut self, column: Column, width: Option<f32>, cx: &mut Context<MailList>) {
        let mut widths = self.pulled.take().map_or_else(|| cx.global::<Settings>().column_widths.clone(), |(widths, _)| widths);
        match width {
            Some(width) => widths.insert(column, width),
            None => widths.remove(&column),
        };
        let saving = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(400)).await;
            let _ = this.update(cx, |this, cx| {
                if let Some((widths, _)) = this.pulled.take() {
                    settings::change(cx, |settings| settings.column_widths = widths);
                }
            });
        });
        self.pulled = Some((widths, saving));
        self.fit(self.wide, cx);
    }
}

/// A cell as wide as its column. The subject takes the room there is, so that all stays in line while the list slides.
pub fn place<E: Styled>(cell: E, column: Column, width: Pixels) -> E {
    if column == Column::Subject { cell.flex_1().min_w_0() } else { cell.flex_none().w(width) }
}

/// The edge between two titles: a short line, stronger under the pointer.
fn grip() -> ResizeHandleRenderer {
    Rc::new(|handle, _, cx| {
        let strength = match handle.state() {
            ResizeHandleState::Idle => 0.,
            _ => 0.6,
        };
        let line = div().flex_none().w(px(1.)).h(px(12.)).bg(cx.theme().border);
        let line = if strength > 0. { line.bg(cx.theme().muted_foreground.opacity(strength)) } else { line };
        Some(div().h_full().w(px(1.)).flex().items_center().child(line).into_any_element())
    })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use gpui_kit::px;

    use super::{Columns, DOT, FLAG, SIDE};
    use crate::settings::{Column, Settings};

    fn fit(wide: f32, useful: impl Fn(Column) -> bool) -> Columns {
        let settings = Settings::default();
        Columns::fit(&settings.columns, &settings.column_widths, 1., useful, px(wide))
    }

    fn names(columns: &Columns) -> Vec<Column> {
        columns.iter().map(|(column, _)| column).collect()
    }

    #[test]
    fn the_columns_fill_the_list_and_give_way_to_the_subject() {
        use Column::*;
        for wide in [280., 320., 360., 420., 520., 700., 900., 1400.] {
            let columns = fit(wide, |_| true);
            let whole = columns.iter().fold(SIDE * 2. + DOT + FLAG, |whole, (_, width)| whole + width);
            assert_eq!(whole, px(wide), "{columns:?}");
            assert!(columns.width(Subject) >= px(if wide < 500. { 110. } else { 190. }), "{wide}: {columns:?}");
        }
        assert_eq!(names(&fit(1400., |_| true)), [People, Subject, Files, Mailbox, Account, Size, Date]);
        assert_eq!(names(&fit(520., |_| true)), [People, Subject, Files, Date]);
        assert_eq!(names(&fit(280., |_| true)), [People, Subject]);
        assert_eq!(names(&fit(1400., |column| !matches!(column, Mailbox | Account))), [People, Subject, Files, Size, Date]);
    }

    #[test]
    fn an_edge_pulls_the_column_that_is_not_the_subject() {
        use Column::*;
        let columns = fit(1400., |_| true);
        assert_eq!(
            columns.edges().iter().map(|(_, after, column)| (*after, *column)).collect::<Vec<_>>(),
            [(false, People), (true, Files), (true, Mailbox), (true, Account), (true, Size), (true, Date)]
        );
        for (x, _, column) in columns.edges() {
            assert_eq!(columns.pulled(column, x, 1.), Some(column.usual()), "an edge that was not moved changes nothing");
        }
        let (people, date) = (columns.edges()[0].0, columns.edges()[5].0);
        assert_eq!(columns.pulled(People, people + px(20.), 1.), Some(180.));
        assert_eq!(columns.pulled(Date, date - px(20.), 1.), Some(104.));
        assert_eq!(columns.pulled(People, px(0.), 1.), Some(72.), "no narrower than it can be");
        let tight = fit(520., |_| true);
        let spare = tight.width(Subject) - px(190.);
        assert_eq!(tight.pulled(People, px(500.), 1.).map(px), Some(px(160.) + spare), "the subject keeps what it needs");
    }

    #[test]
    fn the_subject_stands_where_the_user_put_it() {
        use Column::*;
        let columns = Columns::fit(&[Date, Subject, People], &BTreeMap::from([(People, 200.)]), 1., |_| true, px(900.));
        assert_eq!(names(&columns), [Date, Subject, People]);
        assert!(!columns.ends(Date), "the date does not run into the subject");
        assert_eq!(columns.width(People), px(200.));
        let columns = Columns::fit(&[Subject, Size, Date], &BTreeMap::new(), 1.5, |_| true, px(900.));
        assert_eq!((names(&columns), columns.width(Date)), (vec![Subject, Size, Date], px(126.)));
        assert!(columns.ends(Size) && columns.ends(Date) && !columns.ends(Subject));
    }
}
