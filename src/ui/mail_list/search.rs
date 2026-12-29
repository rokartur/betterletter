//! The search field: what is typed runs on this computer at each letter and on the servers once the typing rests, in
//! every mailbox or only in some.

use std::time::Duration;

use betterletter_core::{Listing, Place, Scope};
use gpui_kit::component::button::Button;
use gpui_kit::component::input;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::{MailList, MailListEvent};
use crate::errors::in_short;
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
    /// What takes the place of the typed word.
    term: String,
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

/// What the last word of a query may mean; `people` are those whose names begin with it.
fn hints(query: &str, people: &[betterletter_core::Contact]) -> Vec<Hint> {
    let word = query.rsplit(char::is_whitespace).next().unwrap_or_default();
    if word.chars().count() < 2 || word.contains([':', '"']) || word.starts_with('-') {
        return Vec::new();
    }
    let mut hints: Vec<Hint> = people
        .iter()
        .take(3)
        .map(|contact| Hint { icon: HintIcon::Person, kind: tr!("hint.from"), text: contact.address.display().to_string().into(), term: format!("from:{}", quoted(&contact.address.email)) })
        .collect();
    let folded = betterletter_core::store::fold(word);
    for (name, icon, key, term) in WORDS {
        if name.starts_with(&folded) && !hints.iter().any(|hint| hint.term == term) {
            hints.push(Hint { icon, kind: tr!("hint.only"), text: tr!(key), term: term.to_string() });
        }
    }
    hints.push(Hint { icon: HintIcon::Subject, kind: tr!("hint.subject"), text: word.to_string().into(), term: format!("subject:{}", quoted(word)) });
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
        let people = if word.chars().count() < 2 { Vec::new() } else { self.post.read(cx).engine.store().contacts(word, 3).unwrap_or_default() };
        self.hints = Hints { list: hints(&query, &people), at: None };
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
        let query = format!("{kept}{} ", hint.term);
        self.hints = Hints::default();
        self.field.update(cx, |field, cx| {
            field.set_value(query.clone(), window, cx);
            field.focus(window, cx);
        });
        let scope = self.scope(cx);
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
        if let Some(before) = &self.before {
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
        Some(line.child(div().flex_none().child(tr!("list.search_in"))).child(div().flex_none().child(menu)).child(div().flex_1()).children(offline.or(searching).or(failed)))
    }

    /// What the typed word may mean, in a panel under the field.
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

    use super::hints;

    #[test]
    fn a_word_may_mean_a_person_a_state_or_a_subject() {
        let _language = crate::tests::language("en");
        let jan = Contact { address: Address::new("Jan Kowalski", "jan@example.com"), weight: 40, known: false };
        let terms = |query: &str, people: &[Contact]| hints(query, people).into_iter().map(|hint| hint.term).collect::<Vec<_>>();
        assert_eq!(terms("faktura ja", &[jan]), ["from:jan@example.com", "subject:ja"]);
        assert_eq!(terms("unr", &[]), ["is:unread", "subject:unr"]);
        assert_eq!(terms("załą", &[]), ["has:attachment", "subject:załą"]);
        assert!(terms("from:jan", &[]).is_empty() && terms("x", &[]).is_empty());
    }
}
