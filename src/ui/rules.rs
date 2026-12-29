//! What rules do with the mail that fits them, put together line by line, and the dialog a rule is made in.

use std::path::PathBuf;

use betterletter_core::{Action, Address, Color, Conditions, FolderId, Rule, RuleId, address};
use gpui_kit::component::input::{InputEvent, InputState, TextareaState};
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::errors::explain;
use crate::post::Post;
use crate::spelling::Writing;
use crate::ui::choice::{Pick, choice};
use crate::ui::conditions::{Changed, ConditionList, color_picks, flag_picks, folder_picks, line_buttons};
use crate::ui::dialog::failure;
use crate::ui::{self, TEXT, Variant};
use crate::{files, notify, spelling, tr};

/// The kinds of actions, in the order of the menu.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Move,
    Copy,
    Archive,
    Junk,
    Delete,
    Read,
    Flag,
    Paint,
    Sound,
    Bounce,
    Notify,
    Reply,
    Forward,
    Redirect,
    Script,
    Stop,
}

impl Kind {
    const ALL: [Kind; 16] = [
        Kind::Move,
        Kind::Copy,
        Kind::Archive,
        Kind::Junk,
        Kind::Delete,
        Kind::Read,
        Kind::Flag,
        Kind::Paint,
        Kind::Sound,
        Kind::Bounce,
        Kind::Notify,
        Kind::Reply,
        Kind::Forward,
        Kind::Redirect,
        Kind::Script,
        Kind::Stop,
    ];

    fn of(action: &Action) -> Kind {
        match action {
            Action::Move(_) => Kind::Move,
            Action::Copy(_) => Kind::Copy,
            Action::Archive => Kind::Archive,
            Action::Junk => Kind::Junk,
            Action::Delete => Kind::Delete,
            Action::Read => Kind::Read,
            Action::Flag(_) => Kind::Flag,
            Action::Paint(_) => Kind::Paint,
            Action::Sound(_) => Kind::Sound,
            Action::Bounce => Kind::Bounce,
            Action::Notify => Kind::Notify,
            Action::Reply(_) => Kind::Reply,
            Action::Forward { .. } => Kind::Forward,
            Action::Redirect(_) => Kind::Redirect,
            Action::Script(_) => Kind::Script,
            Action::Stop => Kind::Stop,
        }
    }

    fn name(self) -> SharedString {
        tr!(match self {
            Kind::Move => "rule.move",
            Kind::Copy => "rule.copy",
            Kind::Archive => "rule.archive",
            Kind::Junk => "rule.junk",
            Kind::Delete => "rule.delete",
            Kind::Read => "rule.read",
            Kind::Flag => "rule.flag",
            Kind::Paint => "rule.paint",
            Kind::Sound => "rule.sound",
            Kind::Bounce => crate::here_or("rule.bounce", "rule.bounce_here"),
            Kind::Notify => "rule.notify",
            Kind::Reply => "rule.reply",
            Kind::Forward => "rule.forward",
            Kind::Redirect => "rule.redirect",
            Kind::Script => "rule.script",
            Kind::Stop => "rule.stop",
        })
    }

    /// The action as it starts, before the user says more.
    fn fresh(self, cx: &App) -> Action {
        let folder = || folder_picks(cx).iter().find_map(|pick| if let Pick::With(id, ..) = pick { Some(*id) } else { None }).unwrap_or(0);
        match self {
            Kind::Move => Action::Move(folder()),
            Kind::Copy => Action::Copy(folder()),
            Kind::Archive => Action::Archive,
            Kind::Junk => Action::Junk,
            Kind::Delete => Action::Delete,
            Kind::Read => Action::Read,
            Kind::Flag => Action::Flag(Color::Red),
            Kind::Paint => Action::Paint(Color::Blue),
            Kind::Sound => Action::Sound(crate::notify::RULE.into()),
            Kind::Bounce => Action::Bounce,
            Kind::Notify => Action::Notify,
            Kind::Reply => Action::Reply(String::new()),
            Kind::Forward => Action::Forward { to: Vec::new(), text: String::new() },
            Kind::Redirect => Action::Redirect(Vec::new()),
            Kind::Script => Action::Script(PathBuf::new()),
            Kind::Stop => Action::Stop,
        }
    }
}

struct Line {
    id: usize,
    action: Action,
    /// The addresses of a forward or a redirect, as typed.
    to: Entity<InputState>,
    /// The text of an answer, or over a forwarded message.
    text: Entity<TextareaState>,
    _typing: [Subscription; 2],
}

/// The actions in their order.
pub struct ActionList {
    lines: Vec<Line>,
    next: usize,
    strict: bool,
}

impl EventEmitter<Changed> for ActionList {}

fn written(addresses: &[Address]) -> String {
    addresses.iter().map(|address| address.email.as_str()).collect::<Vec<_>>().join(", ")
}

impl ActionList {
    pub fn new(actions: &[Action], window: &mut Window, cx: &mut Context<ActionList>) -> ActionList {
        let mut list = ActionList { lines: Vec::new(), next: 0, strict: false };
        for action in actions {
            list.add(list.lines.len(), action.clone(), window, cx);
        }
        if list.lines.is_empty() {
            list.add(0, Kind::Move.fresh(cx), window, cx);
        }
        list
    }

    fn add(&mut self, at: usize, action: Action, window: &mut Window, cx: &mut Context<ActionList>) {
        let id = self.next;
        self.next += 1;
        let (addresses, words) = match &action {
            Action::Forward { to, text } => (written(to), text.clone()),
            Action::Redirect(to) => (written(to), String::new()),
            Action::Reply(text) => (String::new(), text.clone()),
            _ => Default::default(),
        };
        let to = cx.new(|cx| InputState::new(window, cx).default_value(addresses).placeholder(tr!("rule.to_hint")));
        let text = cx.new(|cx| spelling::checked(TextareaState::new(window, cx).auto_grow(2, 6).default_value(words).placeholder(tr!("rule.text_hint")), &Writing::default(), cx));
        let typing = [
            cx.subscribe(&to, move |this, field, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    let (typed, _) = address::parse_list(&field.read(cx).value());
                    this.change(id, cx, |action| {
                        if let Action::Forward { to, .. } | Action::Redirect(to) = action {
                            *to = typed;
                        }
                    });
                }
            }),
            cx.subscribe(&text, move |this, field, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    let typed = field.read(cx).value().to_string();
                    this.change(id, cx, |action| {
                        if let Action::Forward { text, .. } | Action::Reply(text) = action {
                            *text = typed;
                        }
                    });
                }
            }),
        ];
        self.lines.insert(at.min(self.lines.len()), Line { id, action, to, text, _typing: typing });
        cx.notify();
    }

    fn change(&mut self, id: usize, cx: &mut Context<ActionList>, change: impl FnOnce(&mut Action)) {
        if let Some(line) = self.lines.iter_mut().find(|line| line.id == id) {
            change(&mut line.action);
            cx.emit(Changed);
            cx.notify();
        }
    }

    /// The actions, or None while one of them lacks something, which its line then says.
    pub fn read(&mut self, cx: &mut Context<ActionList>) -> Option<Vec<Action>> {
        self.strict = true;
        cx.notify();
        let actions: Vec<Action> = self.lines.iter().map(|line| line.action.clone()).collect();
        actions.iter().all(Action::is_complete).then_some(actions)
    }

    fn pick_script(&mut self, id: usize, cx: &mut Context<ActionList>) {
        let picked = files::pick(files::Wanted::File, tr!("rule.choose_script"), cx);
        cx.spawn(async move |this, cx| {
            let Some(path) = picked.await.into_iter().next() else { return };
            let _ = this.update(cx, |this, cx| this.change(id, cx, |action| *action = Action::Script(path)));
        })
        .detach();
    }

    /// What else the action has to know.
    fn render_value(&self, line: &Line, cx: &mut Context<ActionList>) -> Option<AnyElement> {
        let (id, list) = (line.id, cx.weak_entity());
        let set = move |action: Action, cx: &mut App| drop(list.update(cx, |list, cx| list.change(id, cx, |own| *own = action)));
        let missing = self.strict && !line.action.is_complete();
        let danger = cx.theme().danger;
        let to = || ui::input(&line.to).h(px(28.)).aria_label(tr!("rule.to")).when(missing, |this| this.border_color(danger));
        let text = || ui::textarea(&line.text).look(|text| text.aria_label(tr!("rule.text"))).when(missing, |this| this.border_color(danger));
        let kind = Kind::of(&line.action);
        Some(match &line.action {
            Action::Move(folder) | Action::Copy(folder) => {
                choice(("folder", id), kind.name(), folder, folder_picks(cx), move |folder: FolderId, _, cx| set(if kind == Kind::Move { Action::Move(folder) } else { Action::Copy(folder) }, cx))
            }
            Action::Flag(color) => choice(("color", id), kind.name(), color, flag_picks(cx), move |color: Color, _, cx| set(Action::Flag(color), cx)),
            Action::Paint(color) => choice(("color", id), kind.name(), color, color_picks(cx), move |color: Color, _, cx| set(Action::Paint(color), cx)),
            Action::Sound(name) => {
                let picks = notify::sounds().into_iter().map(|name| Pick::new(name.clone(), name)).collect();
                choice(("sound", id), kind.name(), name, picks, move |name: String, _, cx| {
                    notify::play(&name);
                    set(Action::Sound(name), cx);
                })
                .into_any_element()
            }
            Action::Reply(_) => text().into_any_element(),
            Action::Forward { .. } => v_flex().flex_1().min_w_0().gap_1p5().child(to()).child(text()).into_any_element(),
            Action::Redirect(_) => to().into_any_element(),
            Action::Script(path) => {
                let name = path.file_name().map_or_else(|| tr!("rule.no_script"), |name| name.to_string_lossy().into_owned().into());
                h_flex()
                    .gap_2()
                    .child(div().min_w_0().truncate().when(missing, |this| this.text_color(danger)).child(name))
                    .child(ui::button(("script", id), Variant::Secondary, tr!("rule.choose_script")).h(px(28.)).on_click(cx.listener(move |this, _, _, cx| this.pick_script(id, cx))))
                    .into_any_element()
            }
            Action::Archive | Action::Junk | Action::Delete | Action::Read | Action::Bounce | Action::Notify | Action::Stop => return None,
        })
    }

    fn render_line(&self, at: usize, line: &Line, cx: &mut Context<ActionList>) -> impl IntoElement + use<> {
        let id = line.id;
        let value = self.render_value(line, cx);
        let list = cx.weak_entity();
        let picks = Kind::ALL.into_iter().map(|kind| Pick::Of(kind, kind.name())).collect();
        let kind = choice(("action", id), tr!("rule.action"), &Kind::of(&line.action), picks, move |kind: Kind, _, cx| {
            let fresh = kind.fresh(cx);
            let _ = list.update(cx, |list, cx| {
                list.change(id, cx, |action| {
                    if Kind::of(action) != kind {
                        *action = fresh;
                    }
                })
            });
        });
        h_flex().id(("rule-action", id)).items_start().gap_2().child(div().flex_none().child(kind)).child(h_flex().flex_1().min_w_0().children(value)).child(line_buttons(
            id,
            self.lines.len() < 2,
            cx.listener(move |this, _, window, cx| {
                this.add(at + 1, Action::Read, window, cx);
                cx.emit(Changed);
            }),
            cx.listener(move |this, _, _, cx| {
                this.lines.retain(|line| line.id != id);
                cx.emit(Changed);
                cx.notify();
            }),
        ))
    }
}

impl Render for ActionList {
    fn render(&mut self, _: &mut Window, cx: &mut Context<ActionList>) -> impl IntoElement {
        let missing = self.strict && self.lines.iter().any(|line| !line.action.is_complete());
        let lines: Vec<AnyElement> = self.lines.iter().enumerate().map(|(at, line)| self.render_line(at, line, cx).into_any_element()).collect();
        v_flex().gap_2().text_size(TEXT).children(lines).when(missing, |this| this.child(div().text_xs().text_color(cx.theme().danger).child(tr!("rule.missing"))))
    }
}

struct RuleEditor {
    rule: Rule,
    name: Entity<InputState>,
    conditions: Entity<ConditionList>,
    actions: Entity<ActionList>,
    failure: Option<SharedString>,
}

impl RuleEditor {
    fn save(&mut self, cx: &mut Context<RuleEditor>) -> bool {
        let conditions = self.conditions.update(cx, |conditions, cx| conditions.read(cx));
        let actions = self.actions.update(cx, |actions, cx| actions.read(cx));
        let (Some(conditions), Some(actions)) = (conditions, actions) else { return false };
        let typed = self.name.read(cx).value().trim().to_string();
        let name = if typed.is_empty() { tr!("rule.unnamed").to_string() } else { typed };
        let mut rule = Rule { name, conditions, actions, ..self.rule.clone() };
        match Post::of(cx).read(cx).engine.save_rule(&mut rule) {
            Ok(()) => true,
            Err(error) => {
                self.failure = Some(explain(&error).into());
                cx.notify();
                false
            }
        }
    }
}

impl Render for RuleEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<RuleEditor>) -> impl IntoElement {
        let form = v_flex()
            .gap_4()
            .text_size(TEXT)
            .child(h_flex().gap_2().child(div().flex_none().child(tr!("rule.name"))).child(ui::input(&self.name).h(px(30.)).aria_label(tr!("rule.name"))))
            .child(self.conditions.clone())
            .child(div().child(tr!("rule.do")))
            .child(self.actions.clone());
        v_flex().child(form).children(failure(self.failure.clone(), window, cx))
    }
}

/// Opens the dialog for a rule, or for a new one.
pub fn edit(id: Option<RuleId>, window: &mut Window, cx: &mut App) {
    let rules = Post::of(cx).read(cx).engine.store().rules().unwrap_or_default();
    let rule = match id {
        Some(id) => match rules.into_iter().find(|rule| rule.id == id) {
            Some(rule) => rule,
            None => return,
        },
        None => Rule { conditions: Conditions { all: false, list: Vec::new() }, ..Rule::default() },
    };
    let title = if id.is_some() { tr!("rule.edit_title") } else { tr!("rule.new_title") };
    let editor = cx.new(|cx| RuleEditor {
        name: cx.new(|cx| InputState::new(window, cx).default_value(rule.name.clone()).placeholder(tr!("rule.name_hint"))),
        conditions: cx.new(|cx| ConditionList::new(&rule.conditions, window, cx)),
        actions: cx.new(|cx| ActionList::new(&rule.actions, window, cx)),
        rule,
        failure: None,
    });
    let (own, name) = (editor.clone(), editor.read(cx).name.clone());
    ui::form(title, tr!("dialog.save"), px(680.), editor, move |window, cx| name.update(cx, |name, cx| name.focus(window, cx)), move |_, cx| own.update(cx, |editor, cx| editor.save(cx)), window, cx);
}

/// What a rule does, in a line of its list; `place` names a mailbox that is still there.
pub fn summary(rule: &Rule, place: impl Fn(FolderId) -> Option<String>) -> String {
    let said = |action: &Action| {
        let name = Kind::of(action).name();
        let mailbox = if let Action::Move(folder) | Action::Copy(folder) = action { place(*folder) } else { None };
        mailbox.map_or_else(|| name.to_string(), |mailbox| format!("{name} {mailbox}"))
    };
    rule.actions.iter().map(said).collect::<Vec<_>>().join(", ")
}

#[cfg(test)]
mod tests {
    use betterletter_core::{Action, Color, Rule};

    use super::summary;

    #[test]
    fn a_rule_says_what_it_does() {
        let _language = crate::tests::language("en");
        let rule = Rule { actions: vec![Action::Move(7), Action::Flag(Color::Green), Action::Read, Action::Stop], ..Rule::default() };
        assert_eq!(summary(&rule, |_| Some("Work – iCloud".into())), "Move to Work – iCloud, Set the flag, Mark as read, Stop evaluating rules");
        assert_eq!(summary(&rule, |_| None), "Move to, Set the flag, Mark as read, Stop evaluating rules", "the mailbox is gone");
    }
}
