//! One line of the settings for one thing of `Settings`, with the way back to how it came, and the fields such lines
//! are made of.

use std::rc::Rc;

use betterletter_core::{Address, address};
use gpui_kit::component::input::{Input, InputEvent, InputMode, InputState};
use gpui_kit::component::searchable_list::SearchableVec;
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::component::setting::{SettingField, SettingItem};
use gpui_kit::component::{ActiveTheme as _, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::settings::{self, Settings};
use crate::tr;
use crate::ui::choice::{Pick, choice};
use crate::ui::field::Field;
use crate::ui::{self, TEXT, Variant};

type Get<T> = fn(&Settings) -> T;
type Set<T> = fn(&mut Settings, T);

/// Whether a thing is another than at the start, and what brings it back.
fn back<T: PartialEq + 'static>(get: Get<T>, set: Set<T>) -> (impl Fn(&App) -> bool + 'static, impl Fn(&mut Window, &mut App) + 'static) {
    let changed = move |cx: &App| get(cx.global::<Settings>()) != get(&Settings::default());
    let reset = move |_: &mut Window, cx: &mut App| settings::change(cx, |settings| set(settings, get(&Settings::default())));
    (changed, reset)
}

pub fn switch(id: &'static str, title: SharedString, get: Get<bool>, set: Set<bool>) -> SettingItem {
    let (changed, reset) = back(get, set);
    let name = title.clone();
    let field = SettingField::render(move |options, _, cx| {
        ui::switch(id, name.clone(), get(cx.global::<Settings>()), move |on, _, cx| settings::change(cx, |settings| set(settings, on))).disabled(options.is_disabled())
    });
    SettingItem::new(title, field.on_reset(changed, reset)).id(id)
}

pub fn pick<T: Clone + PartialEq + 'static>(id: &'static str, title: SharedString, picks: Vec<Pick<T>>, get: Get<T>, set: Set<T>) -> SettingItem {
    let (changed, reset) = back(get, set);
    let name = title.clone();
    let field = SettingField::render(move |_, _, cx| choice(id, name.clone(), &get(cx.global::<Settings>()), picks.clone(), move |value, _, cx| settings::change(cx, |settings| set(settings, value))));
    SettingItem::new(title, field.on_reset(changed, reset)).id(id)
}

/// A text in the settings, kept once the user is done with it.
pub fn words(id: &'static str, title: SharedString, hint: SharedString, get: Get<String>, set: Set<String>) -> SettingItem {
    let (changed, reset) = back(get, set);
    let name = title.clone();
    let field = SettingField::render(move |_, window, cx| {
        let text = get(cx.global::<Settings>());
        typed(id, hint.clone(), text, false, move |text, cx| settings::change(cx, |settings| set(settings, text)), window, cx).w(px(260.)).aria_label(name.clone())
    });
    SettingItem::new(title, field.on_reset(changed, reset)).id(id)
}

/// A family of fonts, found by typing; an empty name is the app's own.
pub fn font(id: &'static str, title: SharedString, get: Get<String>, set: Set<String>) -> SettingItem {
    let (changed, reset) = back(get, set);
    let name = title.clone();
    let field = SettingField::render(move |_, window, cx| {
        let chosen = get(cx.global::<Settings>());
        let own = tr!("settings.own_font");
        let state = window.use_keyed_state(id, cx, |window, cx| {
            // The system's hidden families start with a dot.
            let mut names: Vec<SharedString> = vec![own.clone()];
            names.extend(cx.text_system().all_font_names().into_iter().filter(|name| !name.starts_with('.')).map(SharedString::from));
            let select = cx.new(|cx| SelectState::new(SearchableVec::new(names), None, window, cx).searchable(true));
            let picking = cx.subscribe(&select, move |_, _, event: &SelectEvent<SearchableVec<SharedString>>, cx| {
                let SelectEvent::Confirm(name) = event;
                let family = name.clone().filter(|name| *name != tr!("settings.own_font")).unwrap_or_default().to_string();
                settings::change(cx, |settings| set(settings, family));
            });
            Fonts { select, _picking: picking }
        });
        let select = state.read(cx).select.clone();
        let wanted: SharedString = if chosen.is_empty() { own } else { chosen.into() };
        if select.read(cx).selected_value() != Some(&wanted) {
            select.update(cx, |select, cx| select.set_selected_value(&wanted, window, cx));
        }
        div().w(px(220.)).child(Select::new(&select).small().menu_max_h(px(320.)).search_placeholder(tr!("settings.search_font")).accessibility_label(name.clone()))
    });
    SettingItem::new(title, field.on_reset(changed, reset)).id(id)
}

struct Fonts {
    select: Entity<SelectState<SearchableVec<SharedString>>>,
    _picking: Subscription,
}

/// What becomes of something the user gave.
type Take<T> = Rc<dyn Fn(T, &mut App)>;

/// A text that is kept once the user is done with it: on Enter, when the focus goes elsewhere, when the window closes.
struct Typed {
    input: Entity<InputState>,
    kept: String,
    save: Take<String>,
    _typing: Subscription,
}

impl Typed {
    fn keep(&mut self, cx: &mut App) {
        let typed = self.input.read(cx).value().trim().to_string();
        if typed != self.kept {
            self.kept = typed.clone();
            (self.save)(typed, cx);
        }
    }
}

/// The field for such a text. `value` is what is kept now, and takes the place of what was typed when it changes elsewhere.
pub fn typed(id: impl Into<ElementId>, hint: SharedString, value: String, masked: bool, save: impl Fn(String, &mut App) + 'static, window: &mut Window, cx: &mut App) -> Field<Input, InputMode> {
    let save: Take<String> = Rc::new(save);
    let state = window.use_keyed_state(id, cx, |window, cx| {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(hint).default_value(value.clone()).masked(masked));
        let typing = cx.subscribe(&input, |this: &mut Typed, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Blur | InputEvent::PressEnter { .. }) {
                this.keep(cx);
            }
        });
        cx.on_release(|this: &mut Typed, cx| this.keep(cx)).detach();
        Typed { input, kept: value.clone(), save: save.clone(), _typing: typing }
    });
    state.update(cx, |state, cx| {
        state.save = save;
        if state.kept != value {
            state.kept = value.clone();
            state.input.update(cx, |input, cx| input.set_value(value, window, cx));
        }
    });
    let input = state.read(cx).input.clone();
    ui::input(&input).h(px(30.)).when(masked, |this| this.mask_toggle())
}

struct Adding {
    input: Entity<InputState>,
    /// What was typed is no address.
    wrong: bool,
    add: Take<Address>,
    _typing: Subscription,
}

impl Adding {
    fn add(&mut self, window: &mut Window, cx: &mut Context<Adding>) {
        let (addresses, rest) = address::parse_list(&self.input.read(cx).value());
        self.wrong = !rest.is_empty();
        for address in addresses {
            (self.add)(address, cx);
        }
        self.input.update(cx, |input, cx| input.set_value(rest.join(", "), window, cx));
        cx.notify();
    }
}

/// Addresses under each other, each with a button that takes it away, and a field for more.
#[allow(clippy::too_many_arguments)]
pub fn addresses(
    id: impl Into<SharedString>,
    name: SharedString,
    none: SharedString,
    list: Vec<Address>,
    add: impl Fn(Address, &mut App) + 'static,
    remove: impl Fn(&Address, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let id = id.into();
    let add: Take<Address> = Rc::new(add);
    let state = window.use_keyed_state(id.clone(), cx, |window, cx| {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(tr!("settings.address_hint")));
        let typing = cx.subscribe_in(&input, window, |this: &mut Adding, _, event: &InputEvent, window, cx| match event {
            InputEvent::PressEnter { .. } => this.add(window, cx),
            InputEvent::Change if this.wrong => {
                this.wrong = false;
                cx.notify();
            }
            _ => {}
        });
        Adding { input, wrong: false, add: add.clone(), _typing: typing }
    });
    state.update(cx, |state, _| state.add = add);
    let (input, wrong) = (state.read(cx).input.clone(), state.read(cx).wrong);
    let (muted, danger, border) = (cx.theme().muted_foreground, cx.theme().danger, cx.theme().border);
    let remove = Rc::new(remove);
    let rows = list.iter().enumerate().map(|(at, address)| {
        let (address, remove) = (address.clone(), remove.clone());
        let email = SharedString::from(address.email.clone());
        let title = if address.name.is_empty() { email.clone() } else { address.name.clone().into() };
        h_flex()
            .id((id.clone(), at))
            .min_h(px(36.))
            .gap_2()
            .border_b_1()
            .border_color(border)
            .child(div().flex_none().max_w(relative(0.5)).truncate().child(title))
            .child(div().flex_1().min_w_0().truncate().text_color(muted).when(!address.name.is_empty(), |this| this.child(email.clone())))
            .child(ui::icon_button((id.clone(), at + 10_000), Variant::Ghost, IconName::Close, tr!("settings.remove", name = email)).on_click(move |_, _, cx| remove(&address, cx)))
    });
    let own = state.clone();
    v_flex()
        .w_full()
        .gap_3()
        .text_size(TEXT)
        .children((!list.is_empty()).then(|| div().id(SharedString::from(format!("{id}-list"))).max_h(px(260.)).overflow_y_scroll().child(v_flex().children(rows))))
        .children(list.is_empty().then(|| div().text_color(muted).child(none)))
        .child(h_flex().gap_2().child(div().flex_1().child(ui::input(&input).h(px(30.)).aria_label(name).when(wrong, |this| this.border_color(danger)))).child(
            ui::button(SharedString::from(format!("{id}-add")), Variant::Secondary, tr!("settings.add")).h(px(30.)).on_click(move |_, window, cx| own.update(cx, |own, cx| own.add(window, cx))),
        ))
        .children(wrong.then(|| div().text_xs().text_color(danger).child(tr!("account.not_an_address"))))
        .into_any_element()
}
