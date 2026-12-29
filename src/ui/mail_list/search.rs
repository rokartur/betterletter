//! The search field: what is typed runs on this computer at each letter and on the servers once the typing rests, in
//! every mailbox or only in some.

use std::time::Duration;

use betterletter_core::store::fold;
use betterletter_core::{Condition, Conditions, Listing, Place, Role as Purpose, Scope, Smart, Test, What};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::{MailList, MailListEvent};
use crate::errors::in_short;
use crate::post::{Post, account_name, folder_name, role_name};
use crate::settings::Settings;
use crate::tr;
use crate::ui;
use crate::ui::icons::AppIcon;

/// How long the search waits for the next letter before it asks the servers too.
const TYPING: Duration = Duration::from_millis(900);

/// Something the last typed word may mean.
#[derive(Clone, Debug, PartialEq)]
pub struct Hint {
    icon: HintIcon,
    /// What kind of thing it is, such as From.
    kind: SharedString,
    text: SharedString,
    means: Means,
}

/// What takes the place of the typed word.
#[derive(Clone, Debug, PartialEq)]
enum Means {
    Term(String),
    /// The rest is looked for in this mailbox alone; without a rest it is shown.
    Mailbox(Place),
}

/// The hints under the search field and the one the arrow keys are on.
#[derive(Default)]
pub(super) struct Hints {
    list: Vec<Hint>,
    at: Option<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum HintIcon {
    Person,
    Subject,
    File,
    Flag,
    Unread,
    Date,
    Mailbox,
}

/// Quoted when a search would take it for several words.
fn quoted(text: &str) -> String {
    if text.contains(char::is_whitespace) { format!("\"{}\"", text.replace('"', "")) } else { text.to_string() }
}

/// The words that stand for more than themselves, in both languages, and the term each of them is.
const WORDS: [(&str, HintIcon, &str, &str); 11] = [
    ("unread", HintIcon::Unread, "hint.unread", "is:unread"),
    ("nieprzeczytane", HintIcon::Unread, "hint.unread", "is:unread"),
    ("flagged", HintIcon::Flag, "hint.flagged", "is:flagged"),
    ("oflagowane", HintIcon::Flag, "hint.flagged", "is:flagged"),
    ("attachments", HintIcon::File, "hint.attachments", "has:attachment"),
    ("zalaczniki", HintIcon::File, "hint.attachments", "has:attachment"),
    ("today", HintIcon::Date, "hint.today", "date:today"),
    ("dzisiaj", HintIcon::Date, "hint.today", "date:today"),
    ("yesterday", HintIcon::Date, "hint.yesterday", "date:yesterday"),
    ("wczoraj", HintIcon::Date, "hint.yesterday", "date:yesterday"),
    ("vip", HintIcon::Person, "hint.vip", "is:vip"),
];

/// Mailboxes whose names begin with the word, those of every account first.
fn mailboxes(word: &str, post: &Post) -> Vec<Hint> {
    let word = fold(word);
    let mut hints: Vec<Hint> = Vec::new();
    for folder in post.folders.iter().filter(|folder| folder.selectable && folder.role != Some(Purpose::View)) {
        let place = folder.role.map_or(Place::Folder(folder.id), Place::Role);
        let name = match folder.role {
            Some(role) => role_name(role),
            None => folder_name(folder),
        };
        let means = Means::Mailbox(place);
        if !fold(&name).starts_with(&word) || hints.iter().any(|hint| hint.means == means) {
            continue;
        }
        // Folders of the user's own may have the same name in two accounts.
        let account = post.account(folder.account).filter(|_| folder.role.is_none() && post.accounts.len() > 1);
        let text = account.map_or(name.clone(), |account| format!("{name} ({})", account_name(account)));
        hints.push(Hint { icon: HintIcon::Mailbox, kind: tr!("hint.mailbox"), text: text.into(), means });
    }
    hints.truncate(3);
    hints
}

/// What the last word of a query may mean; `people` and `mailboxes` are those whose names begin with it.
fn hints(query: &str, people: &[betterletter_core::Contact], mailboxes: Vec<Hint>) -> Vec<Hint> {
    let word = query.rsplit(char::is_whitespace).next().unwrap_or_default();
    if word.chars().count() < 2 || word.contains([':', '"']) || word.starts_with('-') {
        return Vec::new();
    }
    let mut hints: Vec<Hint> = people
        .iter()
        .take(3)
        .map(|contact| Hint {
            icon: HintIcon::Person,
            kind: tr!("hint.from"),
            text: contact.address.display().to_string().into(),
            means: Means::Term(format!("from:{}", quoted(&contact.address.email))),
        })
        .collect();
    let folded = fold(word);
    for (name, icon, key, term) in WORDS {
        let means = Means::Term(term.to_string());
        if name.starts_with(&folded) && !hints.iter().any(|hint| hint.means == means) {
            hints.push(Hint { icon, kind: tr!("hint.only"), text: tr!(key), means });
        }
    }
    hints.extend(mailboxes);
    hints.push(Hint { icon: HintIcon::Subject, kind: tr!("hint.subject"), text: word.to_string().into(), means: Means::Term(format!("subject:{}", quoted(word))) });
    hints
}

impl MailList {
    pub fn focus_search(&self, window: &mut Window, cx: &mut App) {
        self.field.update(cx, |field, cx| {
            field.focus(window, cx);
            field.select_all(window, cx);
        });
    }

    /// Looks for something that was not typed here: a person of the reader, a word from the palette.
    pub fn search_for(&mut self, query: &str, window: &mut Window, cx: &mut Context<MailList>) {
        self.post.read(cx).engine.stop_search();
        self.hints = Hints::default();
        self.field.update(cx, |field, cx| field.set_value(query.to_string(), window, cx));
        let scope = Scope { account: None, inside: None, ..self.scope(cx) };
        self.search(query.trim().to_string(), scope, window, cx);
        self.ask_servers(cx);
        self.focus(window, cx);
    }

    fn scope(&self, cx: &App) -> Scope {
        match &self.listing.place {
            Place::Search { scope, .. } => scope.clone(),
            _ => {
                let settings = cx.global::<Settings>();
                Scope { junk: settings.search_junk, trash: settings.search_trash, ..Scope::default() }
            }
        }
    }

    pub(super) fn type_search(&mut self, query: String, window: &mut Window, cx: &mut Context<MailList>) {
        self.post.read(cx).engine.stop_search();
        self.asking = Task::ready(());
        if query.is_empty() {
            self.hints = Hints::default();
            if let Some(before) = self.before.take() {
                self.go(before, window, cx);
            }
            return;
        }
        let scope = self.scope(cx);
        let word = query.rsplit(char::is_whitespace).next().unwrap_or_default();
        let post = self.post.read(cx);
        let (people, mailboxes) = if word.chars().count() < 2 { Default::default() } else { (post.engine.store().contacts(word, 3).unwrap_or_default(), mailboxes(word, post)) };
        self.hints = Hints { list: hints(&query, &people, mailboxes), at: None };
        self.search(query, scope, window, cx);
    }

    /// The arrow keys in the field walk the hints, and past the last one go on to what was found.
    pub(super) fn step_hint(&mut self, down: bool, window: &mut Window, cx: &mut Context<MailList>) {
        let next = match self.hints.at {
            None if down => 0,
            Some(at) if down => at + 1,
            Some(at) if at > 0 => at - 1,
            _ => usize::MAX,
        };
        if next < self.hints.list.len() {
            self.hints.at = Some(next);
        } else if down {
            self.hints = Hints::default();
            self.focus(window, cx);
            if self.chosen.is_empty() {
                self.step(1, window, cx);
            }
        } else {
            self.hints.at = None;
        }
        cx.notify();
    }

    /// Enter takes the hint the arrow keys are on, or else asks the servers at once and goes to what was found.
    pub(super) fn finish_search(&mut self, window: &mut Window, cx: &mut Context<MailList>) {
        let hint = self.hints.at.and_then(|at| self.hints.list.get(at)).cloned();
        self.hints = Hints::default();
        if let Some(hint) = hint {
            self.take_hint(&hint, window, cx);
        } else {
            self.ask_servers(cx);
            self.focus(window, cx);
        }
    }

    /// Whether there were hints to close.
    pub(super) fn close_hints(&mut self, cx: &mut Context<MailList>) -> bool {
        cx.notify();
        !std::mem::take(&mut self.hints).list.is_empty()
    }

    /// Puts what the user meant in place of the word they typed.
    fn take_hint(&mut self, hint: &Hint, window: &mut Window, cx: &mut Context<MailList>) {
        let typed = self.field.read(cx).value().trim().to_string();
        let kept = typed.rfind(char::is_whitespace).map_or("", |at| &typed[..=at]);
        let mut scope = self.scope(cx);
        let query = match &hint.means {
            Means::Term(term) => format!("{kept}{term} "),
            Means::Mailbox(place) if kept.trim().is_empty() => {
                self.show(place.clone(), window, cx);
                self.focus(window, cx);
                return;
            }
            Means::Mailbox(place) => {
                (scope.account, scope.inside) = (None, Some(Box::new(place.clone())));
                kept.to_string()
            }
        };
        self.hints = Hints::default();
        self.field.update(cx, |field, cx| {
            field.set_value(query.clone(), window, cx);
            field.focus(window, cx);
        });
        self.search(query.trim().to_string(), scope, window, cx);
    }

    fn search(&mut self, query: String, scope: Scope, window: &mut Window, cx: &mut Context<MailList>) {
        if self.before.is_none() {
            self.before = Some(self.listing.place.clone());
        }
        // The rows of the last query stay until the new ones are here: a list that empties at each letter flickers.
        self.listing = Listing { filter: self.listing.filter.clone(), single: !cx.global::<Settings>().conversations, ..Listing::of(Place::Search { query: query.clone(), scope }) };
        self.found.clear();
        self.failures.clear();
        self.searching = 0;
        self.typed = true;
        self.start_over(window, cx);
        cx.emit(MailListEvent::Place);
        // Servers search whole words in whole mailboxes, so they are asked once the typing rests.
        if query.chars().count() >= 3 {
            self.asking = cx.spawn(async move |this, cx| {
                cx.background_executor().timer(TYPING).await;
                let _ = this.update(cx, |this, cx| this.ask_servers(cx));
            });
        }
    }

    pub(super) fn ask_servers(&mut self, cx: &mut Context<MailList>) {
        self.asking = Task::ready(());
        if let Place::Search { query, scope } = &self.listing.place {
            self.searching = self.post.read(cx).engine.search(query, scope).unwrap_or(0);
            cx.notify();
        }
    }

    /// The row under the search field that says where the search looks.
    pub(super) fn render_scope(&self, cx: &mut Context<MailList>) -> Option<Div> {
        let Place::Search { query, scope } = &self.listing.place else { return None };
        let theme = cx.theme();
        let post = self.post.read(cx);
        let line = h_flex().flex_none().h(px(32.)).px_4().gap_2().text_xs().text_color(theme.muted_foreground);
        // How it goes, in what the menu leaves of the line.
        let note = |icon: AnyElement, text: SharedString| h_flex().id("search-note").min_w_0().gap_1p5().child(icon).child(div().min_w_0().truncate().child(text));
        let searching = (self.searching > 0).then(|| note(Spinner::new().xsmall().into_any_element(), tr!("list.searching")));
        let failed = (!self.failures.is_empty()).then(|| {
            let why: Vec<String> = self.failures.iter().filter_map(|(id, error)| Some(format!("{}: {}", post.account(*id)?.title(), in_short(error)))).collect();
            let why = SharedString::from(why.join("\n"));
            let note = note(Icon::new(IconName::TriangleAlert).size_3p5().flex_none().text_color(theme.warning).into_any_element(), tr!("list.search_partial"));
            note.tooltip(move |window, cx| Tooltip::new(why.clone()).build(window, cx))
        });
        let offline = post.is_offline().then(|| {
            let note = note(Icon::new(AppIcon::WifiOff).size_3p5().flex_none().into_any_element(), tr!("list.offline"));
            note.tooltip(|window, cx| Tooltip::new(tr!("list.search_offline")).build(window, cx))
        });
        let (list, chosen, query) = (cx.weak_entity(), scope.clone(), query.clone());
        let mut choices: Vec<(SharedString, Scope)> = vec![(tr!("list.all_mailboxes"), Scope { account: None, inside: None, ..chosen.clone() })];
        let chosen_place = chosen.inside.as_deref().filter(|place| self.before.as_ref() != Some(*place));
        for before in self.before.iter().chain(chosen_place) {
            choices.push((post.name(before, cx).into(), Scope { account: None, inside: Some(Box::new(before.clone())), ..chosen.clone() }));
        }
        if post.accounts.len() > 1 {
            choices.extend(post.accounts.iter().map(|account| (SharedString::from(account.title().to_string()), Scope { account: Some(account.id), inside: None, ..chosen.clone() })));
        }
        let label = choices.iter().find(|(_, scope)| *scope == chosen).map(|(label, _)| label.clone()).unwrap_or_default();
        let menu = Button::new("search-scope").xsmall().outline().label(label).dropdown_menu(move |mut menu, _, _| {
            let item = |label: SharedString, scope: Scope, checked: bool| {
                let (list, query) = (list.clone(), query.clone());
                PopupMenuItem::new(label).checked(checked).on_click(move |_, window, cx| {
                    let _ = list.update(cx, |list, cx| {
                        list.post.read(cx).engine.stop_search();
                        list.search(query.clone(), scope.clone(), window, cx);
                    });
                })
            };
            for (at, (label, scope)) in choices.iter().enumerate() {
                if at == 1 {
                    menu = menu.separator();
                }
                menu = menu.item(item(label.clone(), scope.clone(), *scope == chosen));
            }
            if chosen.inside.is_none() {
                menu = menu.separator().item(item(tr!("list.also_junk"), Scope { junk: !chosen.junk, ..chosen.clone() }, chosen.junk)).item(item(
                    tr!("list.also_trash"),
                    Scope { trash: !chosen.trash, ..chosen.clone() },
                    chosen.trash,
                ));
            }
            menu
        });
        let keep =
            Button::new("keep-search").xsmall().ghost().label(tr!("list.keep_search")).tooltip(tr!("list.keep_search_note")).on_click(cx.listener(|this, _, window, cx| this.keep_search(window, cx)));
        Some(
            line.child(div().flex_none().child(tr!("list.search_in")))
                .child(div().flex_none().child(menu))
                .child(div().flex_1())
                .children(offline.or(searching).or(failed))
                .child(div().flex_none().child(keep)),
        )
    }

    /// Makes a smart mailbox of the search, for the user to name.
    fn keep_search(&mut self, window: &mut Window, cx: &mut Context<MailList>) {
        let Place::Search { query, scope } = &self.listing.place else { return };
        let mut list = vec![Condition::new(What::Message, Test::Contains, query.clone())];
        list.extend(scope.account.map(|id| Condition::new(What::Account, Test::Is, id.to_string())));
        // A mailbox of several accounts is no condition: the dialog shows what is left to choose.
        let inside = scope.inside.as_deref().map(|place| self.post.read(cx).folders_in(place)).unwrap_or_default();
        if let [folder] = inside[..] {
            list.push(Condition::new(What::Folder, Test::Is, folder.id.to_string()));
        }
        // A search looks into the sent mail, and so does what is made of it.
        let smart = Smart { name: query.clone(), conditions: Conditions { all: true, list }, trash: scope.trash || scope.junk || !inside.is_empty(), sent: true, ..Smart::default() };
        ui::conditions::ask_smart(smart, window, cx);
    }

    /// The search field with what the typed words may mean under it.
    pub(super) fn render_field(&self, height: Pixels, window: &Window, cx: &mut Context<MailList>) -> Div {
        let hints = self.render_hints(height, window, cx);
        let field = ui::input(&self.field)
            .h(height)
            .cleanable(matches!(self.listing.place, Place::Search { .. }))
            .aria_label(tr!("command.search"))
            .prefix(Icon::new(IconName::Search).size_4().text_color(cx.theme().muted_foreground));
        div()
            .relative()
            .capture_action(cx.listener(|this, _: &input::MoveDown, window, cx| {
                this.step_hint(true, window, cx);
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(|this, _: &input::MoveUp, window, cx| {
                this.step_hint(false, window, cx);
                cx.stop_propagation();
            }))
            // The first Escape only closes the panel; the next one ends the search.
            .capture_action(cx.listener(|this, _: &input::Escape, _, cx| {
                if this.close_hints(cx) {
                    cx.stop_propagation();
                }
            }))
            .child(field)
            .children(hints)
    }

    /// What the typed word may mean, in a panel under the field.
    fn render_hints(&self, below: Pixels, window: &Window, cx: &mut Context<MailList>) -> Option<AnyElement> {
        if self.hints.list.is_empty() || !self.field.focus_handle(cx).is_focused(window) {
            return None;
        }
        let theme = cx.theme();
        let rows = self.hints.list.iter().enumerate().map(|(at, hint)| {
            let icon: Icon = match hint.icon {
                HintIcon::Person => IconName::User.into(),
                HintIcon::Subject => AppIcon::TextQuote.into(),
                HintIcon::File => AppIcon::Paperclip.into(),
                HintIcon::Flag => AppIcon::Flag.into(),
                HintIcon::Unread => AppIcon::Mail.into(),
                HintIcon::Date => IconName::Calendar.into(),
                HintIcon::Mailbox => match &hint.means {
                    Means::Mailbox(Place::Role(role)) => ui::sidebar::icon_of(Some(*role)),
                    _ => ui::sidebar::icon_of(None),
                },
            };
            let taken = hint.clone();
            h_flex()
                .id(("hint", at))
                .role(gpui_kit::Role::ListBoxOption)
                .aria_label(format!("{} {}", hint.kind, hint.text))
                .aria_selected(self.hints.at == Some(at))
                .h(px(28.))
                .px_2()
                .gap_2()
                .rounded(theme.radius - px(2.))
                .when(self.hints.at == Some(at), |this| this.bg(theme.secondary_active))
                .hover(|this| this.bg(theme.secondary_hover))
                .child(icon.size_3p5().flex_none().text_color(theme.muted_foreground))
                .child(div().flex_none().text_color(theme.muted_foreground).child(hint.kind.clone()))
                .child(div().min_w_0().truncate().child(hint.text.clone()))
                // The field must not lose the focus to the panel, or the panel would close before the click.
                .on_mouse_down(MouseButton::Left, |_, window, cx| {
                    window.prevent_default();
                    cx.stop_propagation();
                })
                .on_click(cx.listener(move |this, _, window, cx| this.take_hint(&taken, window, cx)))
        });
        let panel = v_flex()
            .id("hints")
            .role(gpui_kit::Role::ListBox)
            .aria_label(tr!("command.search"))
            .occlude()
            .w_full()
            .p_1()
            .rounded(theme.radius)
            .border_1()
            .border_color(theme.border)
            .bg(theme.popover)
            .shadow(ui::floating_shadow(cx))
            .text_size(ui::TEXT)
            .children(rows);
        Some(deferred(div().absolute().top(below + px(4.)).left_0().right_0().child(ui::appear("hints-panel", panel, cx))).with_priority(1).into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use betterletter_core::{Address, Contact};

    use super::{Means, hints};

    #[test]
    fn a_word_may_mean_a_person_a_state_or_a_subject() {
        let _language = crate::tests::language("en");
        let jan = Contact { address: Address::new("Jan Kowalski", "jan@example.com"), weight: 40, known: false };
        let terms =
            |query: &str, people: &[Contact]| hints(query, people, Vec::new()).into_iter().map(|hint| if let Means::Term(term) = hint.means { term } else { String::new() }).collect::<Vec<_>>();
        assert_eq!(terms("faktura ja", &[jan]), ["from:jan@example.com", "subject:ja"]);
        assert_eq!(terms("unr", &[]), ["is:unread", "subject:unr"]);
        assert_eq!(terms("załą", &[]), ["has:attachment", "subject:załą"]);
        assert!(terms("from:jan", &[]).is_empty() && terms("x", &[]).is_empty());
    }
}
