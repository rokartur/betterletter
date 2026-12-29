//! Conditions put together line by line, for smart mailboxes and rules, and the dialog a smart mailbox is made in.

use betterletter_core::{Category, Color, Condition, Conditions, FolderId, Place, Priority, Role as Purpose, Smart, SmartId, Test, Value, What};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, IconName, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::contacts::Contacts;
use crate::errors::explain;
use crate::post::{Post, account_name, category_name, folder_name};
use crate::settings::Settings;
use crate::ui::choice::{Pick, choice};
use crate::ui::dialog::failure;
use crate::ui::icons::{AppIcon, filled};
use crate::ui::{self, TEXT, Variant, flag_color};
use crate::{tr, windows};

struct Line {
    id: usize,
    condition: Condition,
    field: Entity<InputState>,
    _typing: Subscription,
}

/// The lines, and whether all of them have to hold or one is enough.
pub struct ConditionList {
    all: bool,
    lines: Vec<Line>,
    next: usize,
    /// The user wanted to go on while something was missing: the lines say what.
    strict: bool,
}

/// Something in the lines is different now.
pub struct Changed;

impl EventEmitter<Changed> for ConditionList {}

fn what_name(what: What) -> SharedString {
    tr!(match what {
        What::From => "what.from",
        What::To => "what.to",
        What::Cc => "what.cc",
        What::Recipient => "what.recipient",
        What::Subject => "what.subject",
        What::Content => "what.content",
        What::Message => "what.message",
        What::Header => "what.header",
        What::List => "what.list",
        What::Date => "what.date",
        What::Viewed => "what.viewed",
        What::Account => "what.account",
        What::Folder => "what.folder",
        What::Attachments => "what.attachments",
        What::FileName => "what.file_name",
        What::FileKind => "what.file_kind",
        What::Size => "what.size",
        What::Priority => "what.priority",
        What::Flag => "what.flag",
        What::Unread => "what.unread",
        What::Answered => "what.answered",
        What::Forwarded => "what.forwarded",
        What::Junk => "what.junk",
        What::Signed => "what.signed",
        What::Encrypted => "what.encrypted",
        What::Category => "what.category",
        What::Vip => "what.vip",
        What::Known => "what.known",
        What::Group => "what.group",
        What::Met => "what.met",
        What::FullName => "what.full_name",
        What::Every => "what.every",
    })
}

fn test_name(test: Test) -> SharedString {
    tr!(match test {
        Test::Contains => "test.contains",
        Test::Lacks => "test.lacks",
        Test::Begins => "test.begins",
        Test::Ends => "test.ends",
        Test::Is => "test.is",
        Test::IsNot => "test.is_not",
        Test::Within => "test.within",
        Test::Beyond => "test.beyond",
        Test::Above => "test.above",
        Test::Below => "test.below",
        Test::Yes => "test.yes",
        Test::No => "test.no",
    })
}

pub fn priority_name(priority: Priority) -> SharedString {
    tr!(match priority {
        Priority::High => "priority.high",
        Priority::Normal => "priority.normal",
        Priority::Low => "priority.low",
    })
}

/// How a priority and a category are kept in a condition: as they are stored elsewhere.
fn key<T: serde::Serialize>(value: T) -> String {
    serde_json::to_value(value).ok().and_then(|value| value.as_str().map(str::to_string)).unwrap_or_default()
}

/// The folders mail can be put in, each account's under its name.
pub fn folder_picks(cx: &App) -> Vec<Pick<FolderId>> {
    let post = Post::of(cx).read(cx);
    let mut picks = Vec::new();
    for account in post.known.iter().filter(|account| !account.off) {
        let folders: Vec<_> = post.folders.iter().filter(|folder| folder.account == account.id && folder.selectable && !matches!(folder.role, Some(Purpose::Drafts | Purpose::View))).collect();
        if folders.is_empty() {
            continue;
        }
        if post.known.len() > 1 {
            picks.push(Pick::Heading(account_name(account).into()));
        }
        picks.extend(folders.into_iter().map(|folder| {
            let name = [post.around(folder), vec![folder_name(folder)]].concat().join(" / ");
            Pick::With(folder.id, name.into(), ui::sidebar::icon_of(folder.role))
        }));
    }
    picks
}

pub fn color_picks(cx: &App) -> Vec<Pick<Color>> {
    Color::ALL.into_iter().map(|color| Pick::With(color, ui::color_name(color), filled(AppIcon::Circle).text_color(flag_color(color, cx)))).collect()
}

/// The colours of flags by the names the user gave them.
pub fn flag_picks(cx: &App) -> Vec<Pick<Color>> {
    let settings = cx.global::<Settings>();
    Color::ALL.into_iter().map(|color| Pick::With(color, settings.flag_name(color).into(), filled(AppIcon::Flag).text_color(flag_color(color, cx)))).collect()
}

/// The line's two buttons: one line more under this one, or this one away.
pub(super) fn line_buttons(id: usize, last: bool, add: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static, remove: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Div {
    h_flex()
        .flex_none()
        .gap_0p5()
        .child(ui::icon_button(("remove-line", id), Variant::Ghost, IconName::Minus, tr!("conditions.remove")).disabled(last).on_click(remove))
        .child(ui::icon_button(("add-line", id), Variant::Ghost, IconName::Plus, tr!("conditions.add")).on_click(add))
}

impl ConditionList {
    pub fn new(conditions: &Conditions, window: &mut Window, cx: &mut Context<ConditionList>) -> ConditionList {
        let mut list = ConditionList { all: conditions.all, lines: Vec::new(), next: 0, strict: false };
        for condition in &conditions.list {
            list.add(list.lines.len(), condition.clone(), window, cx);
        }
        if list.lines.is_empty() {
            list.add(0, Condition::default(), window, cx);
        }
        list
    }

    fn add(&mut self, at: usize, condition: Condition, window: &mut Window, cx: &mut Context<ConditionList>) {
        let id = self.next;
        self.next += 1;
        let field = cx.new(|cx| InputState::new(window, cx).default_value(condition.value.clone()));
        let typing = cx.subscribe(&field, move |this, field, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                let value = field.read(cx).value().to_string();
                this.change(id, cx, |condition| condition.value = value);
            }
        });
        self.lines.insert(at.min(self.lines.len()), Line { id, condition, field, _typing: typing });
        cx.notify();
    }

    fn change(&mut self, id: usize, cx: &mut Context<ConditionList>, change: impl FnOnce(&mut Condition)) {
        if let Some(line) = self.lines.iter_mut().find(|line| line.id == id) {
            change(&mut line.condition);
            cx.emit(Changed);
            cx.notify();
        }
    }

    /// Another trait asks other questions and wants another kind of answer.
    fn set_what(&mut self, id: usize, what: What, window: &mut Window, cx: &mut Context<ConditionList>) {
        let Some(line) = self.lines.iter().find(|line| line.id == id) else { return };
        let (old, field) = (line.condition.clone(), line.field.clone());
        if old.what == what {
            return;
        }
        let same = old.what.value() == what.value() && what != What::Header && old.what != What::Header;
        let value = if same { old.value } else { self.first_value(what, cx) };
        field.update(cx, |field, cx| field.set_value(value.clone(), window, cx));
        let test = if what.tests().contains(&old.test) { old.test } else { what.tests()[0] };
        self.change(id, cx, |condition| *condition = Condition { what, test, value });
    }

    /// The answer a line starts with, where the usual one is no secret.
    fn first_value(&self, what: What, cx: &App) -> String {
        let post = Post::of(cx).read(cx);
        match what.value() {
            Value::Days => if what == What::Viewed { "1" } else { "7" }.to_string(),
            Value::Megabytes => "5".to_string(),
            Value::Account => post.accounts.first().map(|account| account.id.to_string()).unwrap_or_default(),
            Value::Folder => folder_picks(cx).iter().find_map(|pick| if let Pick::With(id, ..) = pick { Some(id.to_string()) } else { None }).unwrap_or_default(),
            Value::Priority => key(Priority::High),
            Value::Category => key(Category::Primary),
            Value::Group => Contacts::of(cx).read(cx).groups.first().map(|group| group.name.clone()).unwrap_or_default(),
            Value::Nothing | Value::Text | Value::Color => String::new(),
        }
    }

    /// The conditions, or None while one of them lacks something, which its line then says.
    pub fn read(&mut self, cx: &mut Context<ConditionList>) -> Option<Conditions> {
        self.strict = true;
        cx.notify();
        let list: Vec<Condition> = self.lines.iter().map(|line| line.condition.clone()).collect();
        list.iter().all(Condition::is_complete).then_some(Conditions { all: self.all, list })
    }

    /// What the condition compares with.
    fn render_value(&self, line: &Line, cx: &mut Context<ConditionList>) -> Option<AnyElement> {
        let (id, condition, list) = (line.id, &line.condition, cx.weak_entity());
        let set = move |value: String, cx: &mut App| drop(list.update(cx, |list, cx| list.change(id, cx, |condition| condition.value = value)));
        let missing = self.strict && !condition.is_complete();
        let name = what_name(condition.what);
        let field = |placeholder: SharedString| {
            ui::input(&line.field).h(px(28.)).aria_label(if placeholder.is_empty() { name.clone() } else { placeholder }).when(missing, |this| this.border_color(cx.theme().danger))
        };
        Some(match condition.what.value() {
            Value::Nothing => return None,
            Value::Text => field(if condition.what == What::Header { tr!("conditions.header") } else { SharedString::default() }).into_any_element(),
            Value::Days | Value::Megabytes => {
                let unit = if condition.what.value() == Value::Days { tr!("conditions.days") } else { tr!("conditions.megabytes") };
                h_flex().gap_2().child(div().w(px(72.)).child(field(unit.clone()))).child(div().flex_none().text_color(cx.theme().muted_foreground).child(unit)).into_any_element()
            }
            Value::Account => {
                let picks = Post::of(cx).read(cx).accounts.iter().map(|account| Pick::new(account.id.to_string(), account.title().to_string())).collect();
                choice(("value", id), name, &condition.value, picks, move |value, _, cx| set(value, cx))
            }
            Value::Folder => choice(("value", id), name, &condition.value.parse().unwrap_or(0), folder_picks(cx), move |value: FolderId, _, cx| set(value.to_string(), cx)),
            Value::Priority => {
                let picks = [Priority::High, Priority::Normal, Priority::Low].into_iter().map(|priority| Pick::new(key(priority), priority_name(priority))).collect();
                choice(("value", id), name, &condition.value, picks, move |value, _, cx| set(value, cx))
            }
            Value::Color => {
                let chosen = Color::named(&condition.value);
                let mut picks = vec![Pick::Of(None, tr!("conditions.any_flag")), Pick::Line];
                picks.extend(flag_picks(cx).into_iter().filter_map(|pick| if let Pick::With(color, name, icon) = pick { Some(Pick::With(Some(color), name, icon)) } else { None }));
                choice(("value", id), name, &chosen, picks, move |value: Option<Color>, _, cx| set(value.map_or(String::new(), |color| color.name().to_string()), cx))
            }
            Value::Group => {
                let mut names: Vec<String> = Contacts::of(cx).read(cx).groups.iter().map(|group| group.name.clone()).collect();
                // A group that is gone since, or an address book that is closed now, does not change what was chosen.
                if !condition.value.is_empty() && !names.contains(&condition.value) {
                    names.push(condition.value.clone());
                }
                if names.is_empty() {
                    return Some(div().truncate().text_color(cx.theme().muted_foreground).child(tr!("contacts.no_groups")).into_any_element());
                }
                let picks = names.into_iter().map(|name| Pick::new(name.clone(), name)).collect();
                choice(("value", id), name, &condition.value, picks, move |value, _, cx| set(value, cx))
            }
            Value::Category => {
                let picks = Category::ALL.into_iter().map(|category| Pick::new(key(category), category_name(Some(category)))).collect();
                choice(("value", id), name, &condition.value, picks, move |value, _, cx| set(value, cx))
            }
        })
    }

    fn render_line(&self, at: usize, line: &Line, cx: &mut Context<ConditionList>) -> impl IntoElement + use<> {
        let (id, condition) = (line.id, &line.condition);
        let value = self.render_value(line, cx);
        let list = cx.weak_entity();
        let whats = What::ALL.into_iter().map(|what| Pick::new(what, what_name(what))).collect();
        let what = choice(("what", id), tr!("conditions.what"), &condition.what, whats, move |what, window, cx| drop(list.update(cx, |list, cx| list.set_what(id, what, window, cx))));
        let list = cx.weak_entity();
        let tests = condition.what.tests();
        let picks = tests.iter().map(|test| Pick::new(*test, test_name(*test))).collect();
        let test = (tests.len() > 1)
            .then(|| choice(("test", id), tr!("conditions.test"), &condition.test, picks, move |test, _, cx| drop(list.update(cx, |list, cx| list.change(id, cx, |condition| condition.test = test)))));
        h_flex().id(("condition", id)).gap_2().child(div().flex_none().child(what)).children(test.map(|test| div().flex_none().child(test))).child(h_flex().flex_1().min_w_0().children(value)).child(
            line_buttons(
                id,
                self.lines.len() < 2,
                cx.listener(move |this, _, window, cx| {
                    this.add(at + 1, Condition::default(), window, cx);
                    cx.emit(Changed);
                }),
                cx.listener(move |this, _, _, cx| {
                    this.lines.retain(|line| line.id != id);
                    cx.emit(Changed);
                    cx.notify();
                }),
            ),
        )
    }
}

impl Render for ConditionList {
    fn render(&mut self, _: &mut Window, cx: &mut Context<ConditionList>) -> impl IntoElement {
        let list = cx.weak_entity();
        let all = choice("all-or-any", tr!("conditions.how_many"), &self.all, vec![Pick::Of(true, tr!("conditions.all")), Pick::Of(false, tr!("conditions.any"))], move |all, _, cx| {
            let _ = list.update(cx, |list, cx| {
                list.all = all;
                cx.emit(Changed);
                cx.notify();
            });
        });
        let missing = self.strict && self.lines.iter().any(|line| !line.condition.is_complete());
        let lines: Vec<AnyElement> = self.lines.iter().enumerate().map(|(at, line)| self.render_line(at, line, cx).into_any_element()).collect();
        v_flex()
            .gap_2()
            .text_size(TEXT)
            .child(h_flex().gap_2().child(tr!("conditions.if")).child(all).child(tr!("conditions.hold")))
            .children(lines)
            .when(missing, |this| this.child(div().text_xs().text_color(cx.theme().danger).child(tr!("conditions.missing"))))
    }
}

/// A smart mailbox in a dialog: its name, what it shows, and where it does not look by itself.
struct SmartEditor {
    smart: Smart,
    name: Entity<InputState>,
    conditions: Entity<ConditionList>,
    failure: Option<SharedString>,
}

impl SmartEditor {
    /// Keeps it; false while something is missing.
    fn save(&mut self, cx: &mut Context<SmartEditor>) -> Option<SmartId> {
        let name = self.name.read(cx).value().trim().to_string();
        let conditions = self.conditions.update(cx, |conditions, cx| conditions.read(cx))?;
        if name.is_empty() {
            self.failure = Some(tr!("smart.no_name"));
            cx.notify();
            return None;
        }
        let mut smart = Smart { name, conditions, ..self.smart.clone() };
        match Post::of(cx).read(cx).engine.save_smart(&mut smart) {
            Ok(()) => Some(smart.id),
            Err(error) => {
                self.failure = Some(explain(&error).into());
                cx.notify();
                None
            }
        }
    }
}

impl Render for SmartEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<SmartEditor>) -> impl IntoElement {
        let form = v_flex()
            .gap_4()
            .text_size(TEXT)
            .child(h_flex().gap_2().child(div().flex_none().child(tr!("smart.name"))).child(ui::input(&self.name).h(px(30.)).aria_label(tr!("smart.name"))))
            .child(self.conditions.clone())
            .child(
                v_flex()
                    .gap_2()
                    .child(Checkbox::new("smart-trash").label(tr!("smart.trash")).checked(self.smart.trash).on_click(cx.listener(|this, on: &bool, _, cx| {
                        this.smart.trash = *on;
                        cx.notify();
                    })))
                    .child(Checkbox::new("smart-sent").label(tr!("smart.sent")).checked(self.smart.sent).on_click(cx.listener(|this, on: &bool, _, cx| {
                        this.smart.sent = *on;
                        cx.notify();
                    }))),
            );
        v_flex().child(form).children(failure(self.failure.clone(), window, cx))
    }
}

/// Opens the dialog for a smart mailbox, or for a new one. A new one opens in the list once it is made.
pub fn edit_smart(id: Option<SmartId>, window: &mut Window, cx: &mut App) {
    let smart = match id {
        Some(id) => match Post::of(cx).read(cx).smart(id) {
            Some(smart) => smart.clone(),
            None => return,
        },
        None => Smart { conditions: Conditions { all: true, list: Vec::new() }, ..Smart::default() },
    };
    ask_smart(smart, window, cx);
}

/// The same with some of it filled in: one without an id is new.
pub fn ask_smart(smart: Smart, window: &mut Window, cx: &mut App) {
    let new = smart.id == 0;
    let editor = cx.new(|cx| SmartEditor {
        name: cx.new(|cx| InputState::new(window, cx).default_value(smart.name.clone()).placeholder(tr!("smart.name_hint"))),
        conditions: cx.new(|cx| ConditionList::new(&smart.conditions, window, cx)),
        smart,
        failure: None,
    });
    let title = if new { tr!("smart.new_title") } else { tr!("smart.edit_title") };
    let save = {
        let editor = editor.clone();
        move |_: &mut Window, cx: &mut App| {
            let Some(saved) = editor.update(cx, |editor, cx| editor.save(cx)) else { return false };
            if new {
                windows::with_main(cx, move |betterletter, window, cx| betterletter.go(Place::Smart(saved), window, cx));
            }
            true
        }
    };
    let name = editor.read(cx).name.clone();
    ui::form(title, tr!("dialog.save"), px(640.), editor, move |window, cx| name.update(cx, |name, cx| name.focus(window, cx)), save, window, cx);
}
