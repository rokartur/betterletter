//! A field of addresses: each one a pill, with the people the user knows offered while the next one is typed.

use betterletter_core::{Address, address};
use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::input::{Backspace, Enter, Escape, IndentInline, InputEvent, InputState, MoveDown, MoveUp, OutdentInline};
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::contacts::{Contacts, Group};
use crate::errors::explain;
use crate::post::Post;
use crate::settings::Settings;
use crate::ui::icons::AppIcon;
use crate::ui::{self, TEXT, Variant};
use crate::{contacts, tr};

const OFFERED: usize = 6;
/// The names of the rows of a message's head, keys in the locales.
const LABELS: [&str; 6] = ["compose.from", "compose.to", "compose.cc", "compose.bcc", "reader.reply_to", "compose.subject"];

/// The width of the column those names stand in: the longest one in the language of the app has room.
pub fn label_width(window: &Window, cx: &App) -> Pixels {
    let font = font(cx.theme().font_family.clone());
    let longest = LABELS.into_iter().map(|label| {
        let text = tr!(label);
        let run = TextRun { len: text.len(), font: font.clone(), color: Hsla::default(), background_color: None, underline: None, strikethrough: None };
        window.text_system().layout_line(text, TEXT, &[run], None).width
    });
    longest.fold(px(52.), Pixels::max) + px(12.)
}

pub enum RecipientsEvent {
    Changed,
    /// The people of a group who are not to see each other's addresses.
    Hidden(Vec<Address>),
}

/// What stands under the field while the user types.
#[derive(Clone, PartialEq)]
enum Offer {
    Group(Group),
    /// Someone from the mail can be taken off the list for good; who is in the address book cannot.
    Person {
        address: Address,
        known: bool,
    },
}

impl Offer {
    fn name(&self) -> SharedString {
        match self {
            Offer::Group(group) => group.name.clone().into(),
            Offer::Person { address, .. } => address.display().to_string().into(),
        }
    }

    /// The line under the name: the address, or who is in the group.
    fn note(&self) -> SharedString {
        match self {
            Offer::Group(group) => contacts::members(group).iter().map(Address::display).collect::<Vec<_>>().join(", ").into(),
            Offer::Person { address, .. } if address.name.is_empty() => SharedString::default(),
            Offer::Person { address, .. } => address.email.clone().into(),
        }
    }
}

pub struct Recipients {
    /// Its key in the locales.
    label: &'static str,
    addresses: Vec<Address>,
    field: Entity<InputState>,
    offered: Vec<Offer>,
    /// Under them stands the question whether to look into the address book too.
    asks: bool,
    pointed: usize,
    /// What was typed and left is no address.
    wrong: bool,
    _subscriptions: [Subscription; 2],
}

impl EventEmitter<RecipientsEvent> for Recipients {}

impl Focusable for Recipients {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.field.focus_handle(cx)
    }
}

impl Recipients {
    pub fn new(label: &'static str, addresses: Vec<Address>, window: &mut Window, cx: &mut Context<Recipients>) -> Recipients {
        let field = cx.new(|cx| InputState::new(window, cx));
        let subscription = cx.subscribe_in(&field, window, |this, field, event: &InputEvent, window, cx| match event {
            InputEvent::Change => {
                let typed = field.read(cx).value();
                this.typed(&typed, window, cx);
            }
            event if ui::field::left(field, event, window, cx) => {
                this.offer_nothing();
                this.take_typed(window, cx);
                cx.notify();
            }
            InputEvent::Focus => cx.notify(),
            _ => {}
        });
        // Whom it knows is asked again once there is an address book, for what stands in the field by then.
        let contacts = cx.observe(&Contacts::of(cx), |this, _, cx| {
            if this.asks {
                this.offer(cx);
            }
            cx.notify();
        });
        Recipients { label, addresses, field, offered: Vec::new(), asks: false, pointed: 0, wrong: false, _subscriptions: [subscription, contacts] }
    }

    pub fn addresses(&self) -> &[Address] {
        &self.addresses
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        self.field.update(cx, |field, cx| field.focus(window, cx));
    }

    fn typed(&mut self, typed: &str, window: &mut Window, cx: &mut Context<Recipients>) {
        self.wrong = false;
        // A comma or a semicolon ends an address, unless it is inside a name in quotes.
        let ended = typed.matches('"').count() % 2 == 0 && (typed.contains([',', ';', '\n']) || typed.ends_with(' ') && address::valid(typed.trim()));
        if ended {
            self.take_typed(window, cx);
            return;
        }
        self.offer(cx);
    }

    /// Offers the groups and the people the typed text may mean.
    fn offer(&mut self, cx: &mut Context<Recipients>) {
        let typed = self.field.read(cx).value();
        let query = typed.trim();
        self.offer_nothing();
        if !query.is_empty() {
            let people = Post::of(cx).read(cx).engine.store().contacts(query, OFFERED + self.addresses.len()).unwrap_or_default();
            let people = people.into_iter().filter(|contact| !self.addresses.iter().any(|address| address.same(&contact.address.email)));
            let groups = Contacts::of(cx).read(cx).groups_like(query);
            self.offered = groups.into_iter().map(Offer::Group).chain(people.map(|contact| Offer::Person { address: contact.address, known: contact.known })).take(OFFERED).collect();
            self.asks = Contacts::is_open_question(cx);
        }
        cx.notify();
    }

    fn offer_nothing(&mut self) {
        self.offered.clear();
        (self.pointed, self.asks) = (0, false);
    }

    /// Takes someone off the list for good, as an address once written wrong.
    fn forget(&mut self, address: &Address, window: &mut Window, cx: &mut Context<Recipients>) {
        if let Err(error) = Post::of(cx).read(cx).engine.store().forget_contact(&address.email) {
            window.push_notification(Notification::error(explain(&error)), cx);
        }
        self.offer(cx);
        self.focus(window, cx);
    }

    /// Makes pills of what is typed. What is no address stays in the field; false says so.
    pub fn take_typed(&mut self, window: &mut Window, cx: &mut Context<Recipients>) -> bool {
        let typed = self.field.read(cx).value();
        if typed.trim().is_empty() {
            return true;
        }
        let (addresses, rest) = address::parse_list(&typed);
        self.wrong = !rest.is_empty();
        // With no address in it the text stays as it is, or the comma would be gone from under the user's hands.
        if addresses.is_empty() {
            cx.notify();
            return false;
        }
        let rest = rest.join(", ");
        self.field.update(cx, |field, cx| field.set_value(rest, window, cx));
        self.add(addresses, cx);
        !self.wrong
    }

    pub fn add(&mut self, addresses: Vec<Address>, cx: &mut Context<Recipients>) {
        let before = self.addresses.len();
        for address in addresses {
            if !self.addresses.iter().any(|own| own.same(&address.email)) {
                self.addresses.push(address);
            }
        }
        self.offer_nothing();
        if self.addresses.len() != before {
            cx.emit(RecipientsEvent::Changed);
        }
        cx.notify();
    }

    fn accept(&mut self, at: usize, window: &mut Window, cx: &mut Context<Recipients>) -> bool {
        let Some(offer) = self.offered.get(at).cloned() else { return false };
        self.field.update(cx, |field, cx| field.set_value("", window, cx));
        match offer {
            Offer::Person { address, .. } => self.add(vec![address], cx),
            Offer::Group(group) if cx.global::<Settings>().open_groups => self.add(contacts::members(&group), cx),
            Offer::Group(group) => {
                self.offer_nothing();
                cx.emit(RecipientsEvent::Hidden(contacts::members(&group)));
                cx.notify();
            }
        }
        self.focus(window, cx);
        true
    }

    fn remove(&mut self, at: usize, window: &mut Window, cx: &mut Context<Recipients>) {
        if at < self.addresses.len() {
            self.addresses.remove(at);
            cx.emit(RecipientsEvent::Changed);
        }
        self.focus(window, cx);
        cx.notify();
    }

    /// Puts an address back into the field, to be corrected.
    fn edit(&mut self, at: usize, window: &mut Window, cx: &mut Context<Recipients>) {
        self.take_typed(window, cx);
        if at >= self.addresses.len() {
            return;
        }
        let address = self.addresses.remove(at);
        let text = if address.name.is_empty() { address.email } else { format!("{} <{}>", address.name, address.email) };
        self.field.update(cx, |field, cx| field.set_value(text, window, cx));
        self.focus(window, cx);
        cx.emit(RecipientsEvent::Changed);
        cx.notify();
    }

    /// What the right button offers on the address at `at`.
    fn menu(menu: PopupMenu, at: usize, address: &Address, field: &WeakEntity<Recipients>) -> PopupMenu {
        let item = |label: SharedString, icon: Icon, run: fn(&mut Recipients, usize, &mut Window, &mut Context<Recipients>)| {
            let field = field.clone();
            PopupMenuItem::new(label).icon(ui::in_menu(icon)).on_click(move |_, window, cx| drop(field.update(cx, |this, cx| run(this, at, window, cx))))
        };
        let (copied, known) = (address.email.clone(), address.clone());
        menu.min_w(px(200.))
            .label(address.email.clone())
            .item(item(tr!("person.edit"), AppIcon::Pencil.into(), Recipients::edit))
            .item(PopupMenuItem::new(tr!("person.copy")).icon(ui::in_menu(IconName::Copy)).on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()))))
            .item(PopupMenuItem::new(tr!("person.contact")).icon(ui::in_menu(AppIcon::UserPlus)).on_click(move |_, window, cx| {
                if let Err(error) = contacts::add(&known, cx) {
                    window.push_notification(Notification::error(explain(&error)), cx);
                }
            }))
            .separator()
            .item(item(tr!("person.remove"), IconName::Close.into(), Recipients::remove))
    }

    fn step(&mut self, by: isize, cx: &mut Context<Recipients>) {
        if self.offered.is_empty() {
            return;
        }
        self.pointed = (self.pointed as isize + by).rem_euclid(self.offered.len() as isize) as usize;
        cx.stop_propagation();
        cx.notify();
    }

    fn render_offer(&self, at: usize, offer: &Offer, cx: &mut Context<Recipients>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let (name, note) = (offer.name(), offer.note());
        let face = match offer {
            Offer::Person { address, .. } => ui::face(name.clone(), &address.email, px(24.), cx).into_any_element(),
            Offer::Group(_) => {
                h_flex().flex_none().size(px(24.)).justify_center().rounded_full().bg(theme.muted).text_color(theme.muted_foreground).child(Icon::new(AppIcon::Users).size_3p5()).into_any_element()
            }
        };
        let label = match offer {
            Offer::Person { address, .. } => address.email.clone().into(),
            Offer::Group(_) => name.clone(),
        };
        let forget = match offer {
            Offer::Person { address, known: false } => {
                let address = address.clone();
                let button = ui::icon_button(("forget", at), Variant::Ghost, IconName::Close, tr!("compose.forget")).size(px(20.)).xsmall();
                Some(div().flex_none().when(at != self.pointed, |this| this.invisible().group_hover("offer", |this| this.visible())).child(button.on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.forget(&address, window, cx);
                }))))
            }
            _ => None,
        };
        h_flex()
            .id(("offered", at))
            .test_support()
            .group("offer")
            .role(gpui_kit::Role::ListBoxOption)
            .aria_label(label)
            .aria_selected(at == self.pointed)
            .h(px(40.))
            .px_2()
            .gap_2()
            .rounded(theme.radius)
            .when(at == self.pointed, |this| this.bg(theme.secondary_active))
            .hover(|this| this.bg(theme.secondary_hover))
            .child(face)
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(div().truncate().text_size(TEXT).child(name))
                    .when(!note.is_empty(), |this| this.child(div().truncate().text_xs().text_color(theme.muted_foreground).child(note))),
            )
            .children(forget)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.accept(at, window, cx);
            }))
    }

    /// The question whether to look into the address book, which is asked where its answer would help.
    fn render_question(&self, cx: &mut Context<Recipients>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        h_flex()
            .id("ask-contacts")
            .test_support()
            .role(gpui_kit::Role::Button)
            .aria_label(tr!("contacts.use"))
            .h(px(32.))
            .px_2()
            .gap_2()
            .rounded(theme.radius)
            .hover(|this| this.bg(theme.secondary_hover))
            .child(h_flex().flex_none().w(px(24.)).justify_center().text_color(theme.muted_foreground).child(Icon::new(AppIcon::ContactRound).size_4()))
            .child(div().flex_1().min_w_0().truncate().text_size(TEXT).child(tr!("contacts.use")))
            .child(ui::icon_button("no-contacts", Variant::Ghost, IconName::Close, tr!("contacts.no")).size(px(20.)).xsmall().on_click(cx.listener(|this, _, window, cx| {
                cx.stop_propagation();
                Contacts::turn(false, cx);
                this.offer(cx);
                this.focus(window, cx);
            })))
            .on_click(cx.listener(|this, _, window, cx| {
                Contacts::turn(true, cx);
                this.focus(window, cx);
            }))
    }

    fn render_offered(&self, window: &Window, cx: &mut Context<Recipients>) -> Option<impl IntoElement + use<>> {
        if self.offered.is_empty() && !self.asks {
            return None;
        }
        let rows: Vec<_> = self.offered.iter().enumerate().map(|(at, offer)| self.render_offer(at, offer, cx).into_any_element()).collect();
        let question = self.asks.then(|| self.render_question(cx).into_any_element());
        let theme = cx.theme();
        let line = (question.is_some() && !rows.is_empty()).then(|| div().h_px().mx_2().my_1().bg(theme.border));
        let list = v_flex()
            .id("offered")
            .role(gpui_kit::Role::ListBox)
            .w(px(340.))
            .p_1()
            .rounded(theme.radius_lg)
            .border_1()
            .border_color(theme.border)
            .bg(theme.popover)
            .shadow(ui::floating_shadow(cx))
            .occlude()
            // The press would take the focus from the field, and the list would be gone before the click.
            .on_mouse_down(MouseButton::Left, |_, window, cx| {
                window.prevent_default();
                cx.stop_propagation();
            })
            .children(rows)
            .children(line)
            .children(question);
        Some(deferred(div().absolute().top_full().left(label_width(window, cx)).pt_1().child(list)).with_priority(2))
    }
}

impl Render for Recipients {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Recipients>) -> impl IntoElement {
        let offered = self.render_offered(window, cx);
        let label = label_width(window, cx);
        let theme = cx.theme();
        let own = &cx.global::<Settings>().own_domains;
        let field = cx.weak_entity();
        let pills = self.addresses.iter().enumerate().map(|(at, address)| {
            let (field, menu_of) = (field.clone(), address.clone());
            let valid = address::valid(&address.email);
            // An address from outside the user's work stands out, where the settings say what is inside.
            let foreign = !own.is_empty() && !is_own(&address.email, own) && !Post::of(cx).read(cx).is_me(address);
            let (name, email) = (SharedString::from(address.display().to_string()), SharedString::from(address.email.clone()));
            h_flex()
                .id(("recipient", at))
                .test_support()
                .h(px(24.))
                .max_w(px(260.))
                .pl_2()
                .gap_0p5()
                .rounded_full()
                .border_1()
                .border_color(if valid { theme.border } else { theme.danger })
                .bg(theme.muted)
                .text_xs()
                .when(foreign, |this| this.text_color(theme.danger).border_color(theme.danger.opacity(0.5)))
                .child(div().min_w_0().truncate().child(name.clone()))
                .tooltip(move |window, cx| gpui_kit::component::tooltip::Tooltip::new(email.clone()).build(window, cx))
                .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                    if event.click_count() == 2 {
                        this.edit(at, window, cx);
                    }
                }))
                .child(ui::icon_button(("remove-recipient", at), Variant::Ghost, IconName::Close, tr!("compose.remove", name = name)).size(px(20.)).xsmall().rounded_full().on_click(cx.listener(
                    move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.remove(at, window, cx);
                    },
                )))
                .context_menu(move |menu, _, _| Recipients::menu(menu, at, &menu_of, &field))
        });
        let field = self.field.clone();
        h_flex()
            .relative()
            .flex_1()
            .min_w_0()
            .items_start()
            .capture_action(cx.listener(|this, _: &MoveUp, _, cx| this.step(-1, cx)))
            .capture_action(cx.listener(|this, _: &MoveDown, _, cx| this.step(1, cx)))
            .capture_action(cx.listener(|this, action: &Enter, window, cx| {
                if !action.secondary {
                    if !this.accept(this.pointed, window, cx) {
                        this.take_typed(window, cx);
                    }
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|this, _: &IndentInline, window, cx| {
                if this.accept(this.pointed, window, cx) {
                    cx.stop_propagation();
                } else {
                    this.take_typed(window, cx);
                }
            }))
            .capture_action(cx.listener(|this, _: &OutdentInline, window, cx| {
                this.take_typed(window, cx);
            }))
            .capture_action(cx.listener(|this, _: &Escape, _, cx| {
                if !this.offered.is_empty() || this.asks {
                    this.offer_nothing();
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .capture_action(cx.listener(|this, _: &Backspace, window, cx| {
                if this.field.read(cx).value().is_empty() && !this.addresses.is_empty() {
                    let last = this.addresses.len() - 1;
                    this.remove(last, window, cx);
                    cx.stop_propagation();
                }
            }))
            .child(div().flex_none().w(label).h(px(24.)).flex().items_center().text_size(TEXT).text_color(theme.muted_foreground).child(tr!(self.label)))
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .flex_wrap()
                    .gap_1()
                    .cursor_text()
                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                        field.update(cx, |field, cx| field.focus(window, cx));
                    })
                    .children(pills)
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(140.))
                            .h(px(24.))
                            .flex()
                            .items_center()
                            .child(ui::input(&self.field).bare().small().px_1().aria_label(tr!(self.label)).when(self.wrong, |this| this.text_color(theme.danger))),
                    ),
            )
            .children(offered)
    }
}

/// Whether an address ends the way one of the user's work does: `example.com`, `@example.com`, or a part of it.
fn is_own(email: &str, endings: &[String]) -> bool {
    let domain = email.rsplit('@').next().unwrap_or_default().to_lowercase();
    endings.iter().map(|ending| ending.trim().trim_start_matches('@').to_lowercase()).any(|ending| !ending.is_empty() && (domain == ending || domain.ends_with(&format!(".{ending}"))))
}

#[cfg(test)]
mod tests {
    use super::is_own;

    #[test]
    fn colleagues_are_told_from_everyone_else() {
        let own = ["@example.com".to_string(), " example.org ".to_string()];
        assert_eq!(["a@example.com", "a@Sales.example.org", "a@badexample.com", "a@example.net"].map(|email| is_own(email, &own)), [true, true, false, false]);
    }
}
