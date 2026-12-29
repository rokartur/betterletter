//! Asks where words lead to.

use betterletter_core::marks::{self, Dress};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{Sizable as _, StyledExt as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::*;

use super::Rich;
use crate::tr;
use crate::ui::{self, CONTROL, TEXT, dialog};

struct Linking {
    rich: WeakEntity<Rich>,
    place: std::ops::Range<usize>,
    address: Entity<InputState>,
    /// The words of the link, when there are none in the text yet.
    words: Option<Entity<InputState>>,
    /// The words lead somewhere already, and not because they are an address themselves.
    is_link: bool,
    failure: Option<SharedString>,
    _typed: Subscription,
}

impl Linking {
    fn save(&mut self, window: &mut Window, cx: &mut Context<Linking>) -> bool {
        let typed = self.address.read(cx).value();
        let Some(target) = marks::web(&typed) else {
            self.failure = Some(tr!("compose.link_wrong"));
            cx.notify();
            return false;
        };
        let place = self.place.clone();
        let words = self.words.as_ref().map(|words| words.read(cx).value().trim().to_string());
        let _ = self.rich.update(cx, |rich, cx| match words {
            Some(words) => {
                let words = if words.is_empty() { typed.trim().to_string() } else { words };
                let look = rich.look(cx);
                rich.choose(place, cx);
                rich.insert(&marks::dressed(&words, Dress { look, link: Some(target) }), window, cx);
            }
            None => {
                let (new, select) = marks::link(&rich.raw(), place, Some(&target));
                rich.put(&new, select.end..select.end, window, cx);
            }
        });
        true
    }

    fn remove(&mut self, window: &mut Window, cx: &mut Context<Linking>) {
        let place = self.place.clone();
        let _ = self.rich.update(cx, |rich, cx| {
            let (new, select) = marks::link(&rich.raw(), place, None);
            rich.put(&new, select, window, cx);
        });
        window.close_dialog(cx);
    }
}

impl Render for Linking {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Linking>) -> impl IntoElement {
        let row =
            |name: SharedString, field: &Entity<InputState>| v_flex().gap_1p5().child(div().text_size(TEXT).font_medium().child(name.clone())).child(ui::input(field).h(CONTROL).aria_label(name));
        v_flex()
            .gap_3()
            .children(self.words.as_ref().map(|words| row(tr!("compose.link_words"), words)))
            .child(row(tr!("compose.link_address"), &self.address))
            .children(
                self.is_link.then(|| h_flex().child(Button::new("remove-link").small().ghost().label(tr!("compose.link_remove")).on_click(cx.listener(|this, _, window, cx| this.remove(window, cx))))),
            )
            .children(dialog::failure(self.failure.clone(), window, cx))
    }
}

impl Rich {
    /// Asks for the address the chosen words lead to, or that of the link the caret is in.
    pub fn ask_link(&mut self, window: &mut Window, cx: &mut Context<Rich>) {
        if self.is_plain() || self.frame(cx).code {
            return;
        }
        let (raw, chosen) = (self.raw(), self.selected(cx));
        let there = marks::link_at(&raw, chosen.clone());
        let is_link = there.as_ref().is_some_and(|(place, _)| {
            let read = &self.sheet.borrow().read;
            read.first_in(place.clone()).is_some_and(|run| run.dress.link.is_some())
        });
        let place = there.as_ref().filter(|_| chosen.is_empty()).map_or(chosen, |(place, _)| place.clone());
        // An address that was copied is most likely the one the link is for.
        let copied = || cx.read_from_clipboard().and_then(|item| item.text()).map(|text| text.trim().to_string()).filter(|text| text.starts_with("http") && marks::web(text).is_some());
        let address = there.map(|(_, target)| target).or_else(copied).unwrap_or_default();
        let words = place.is_empty();
        let rich = cx.weak_entity();
        let linking = cx.new(|cx| {
            let address = cx.new(|cx| InputState::new(window, cx).default_value(address).placeholder("https://"));
            // A copied address that is not the one goes with the first letter typed.
            address.update(cx, |field, cx| field.select_all(window, cx));
            let words = words.then(|| cx.new(|cx| InputState::new(window, cx)));
            let typed = cx.subscribe(&address, |this: &mut Linking, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) && this.failure.take().is_some() {
                    cx.notify();
                }
            });
            Linking { rich, place, address, words, is_link, failure: None, _typed: typed }
        });
        let first = linking.read(cx).words.clone().unwrap_or_else(|| linking.read(cx).address.clone());
        let own = linking.clone();
        dialog::form(
            if is_link { tr!("compose.link_change") } else { tr!("compose.link_new") },
            tr!("dialog.done"),
            px(420.),
            linking,
            move |window, cx| {
                first.update(cx, |field, cx| {
                    field.focus(window, cx);
                    field.select_all(window, cx);
                })
            },
            move |window, cx| own.update(cx, |linking, cx| linking.save(window, cx)),
            window,
            cx,
        );
    }
}
