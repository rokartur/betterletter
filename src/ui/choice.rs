//! A field with a few answers: a button shows the chosen one, a menu under it the others.

use std::rc::Rc;

use gpui_kit::component::button::Button;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{Icon, Side, Sizable as _, h_flex};
use gpui_kit::*;

use super::{TEXT, in_menu};

/// One line of the menu.
#[derive(Clone)]
pub enum Pick<T> {
    Of(T, SharedString),
    /// The same with an icon before it.
    With(T, SharedString, Icon),
    /// Something inside the last one that was not, and how far in it stands.
    Under(T, SharedString, Icon, usize),
    /// Over the ones that follow.
    Heading(SharedString),
    Line,
}

impl<T> Pick<T> {
    pub fn new(value: T, name: impl Into<SharedString>) -> Pick<T> {
        Pick::Of(value, name.into())
    }

    fn value(&self) -> Option<(&T, &SharedString, Option<&Icon>)> {
        match self {
            Pick::Of(value, name) => Some((value, name, None)),
            Pick::With(value, name, icon) | Pick::Under(value, name, icon, _) => Some((value, name, Some(icon))),
            Pick::Heading(_) | Pick::Line => None,
        }
    }
}

/// What the button says: the chosen line, and what it stands under, as two accounts may both have an "Inbox".
fn shown<T: PartialEq>(picks: &[Pick<T>], chosen: &T) -> (SharedString, Option<Icon>) {
    let (mut heading, mut holder): (Option<&SharedString>, Option<&SharedString>) = (None, None);
    for pick in picks {
        match pick {
            Pick::Heading(text) => heading = Some(text),
            Pick::With(_, name, _) => holder = Some(name),
            _ => {}
        }
        if let Some((value, name, icon)) = pick.value()
            && value == chosen
        {
            let over = heading.or(holder.filter(|_| matches!(pick, Pick::Under(..))));
            return (over.map_or_else(|| name.clone(), |over| format!("{name} – {over}").into()), icon.cloned());
        }
    }
    Default::default()
}

/// `name` is what the field is about, for a screen reader.
pub fn choice<T: Clone + PartialEq + 'static>(
    id: impl Into<ElementId>,
    name: impl Into<SharedString>,
    chosen: &T,
    picks: Vec<Pick<T>>,
    choose: impl Fn(T, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let (label, icon) = shown(&picks, chosen);
    let name: SharedString = format!("{}: {label}", name.into()).into();
    let mut button = Button::new(id).small().outline().h(px(28.)).text_size(TEXT).label(label).dropdown_caret(true).accessibility_label(name);
    if let Some(icon) = icon {
        button = button.icon(icon);
    }
    let (picks, choose, chosen) = (Rc::new(picks), Rc::new(choose), chosen.clone());
    button
        .dropdown_menu(move |menu, window, _| {
            let mut menu = menu.min_w(px(160.));
            if picks.iter().any(|pick| matches!(pick, Pick::With(..) | Pick::Under(..))) {
                menu = menu.check_side(Side::Right);
            }
            if picks.len() > 14 {
                menu = menu.max_h((window.viewport_size().height * 0.7).min(px(640.))).scrollable(true);
            }
            for pick in picks.iter() {
                menu = match pick {
                    Pick::Heading(text) => menu.label(text.clone()),
                    Pick::Line => menu.separator(),
                    Pick::Of(value, name) | Pick::With(value, name, _) => {
                        let (own, choose) = (value.clone(), choose.clone());
                        let mut item = PopupMenuItem::new(name.clone()).checked(*value == chosen).on_click(move |_, window, cx| choose(own.clone(), window, cx));
                        if let Pick::With(_, _, icon) = pick {
                            item = item.icon(in_menu(icon.clone()));
                        }
                        menu.item(item)
                    }
                    Pick::Under(value, name, icon, depth) => {
                        let (own, choose) = (value.clone(), choose.clone());
                        let (text, icon, inset) = (name.clone(), icon.clone(), px(18.) * *depth as f32);
                        let line = move |_: &mut Window, _: &mut App| {
                            h_flex().flex_1().min_w_0().pl(inset).gap_2().child(icon.clone().size_3p5().flex_none()).child(div().min_w_0().truncate().child(text.clone()))
                        };
                        menu.item(PopupMenuItem::element(line).accessibility_label(name.clone()).checked(*value == chosen).on_click(move |_, window, cx| choose(own.clone(), window, cx)))
                    }
                };
            }
            menu
        })
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use gpui_kit::component::Icon;

    use super::{Pick, shown};

    #[test]
    fn the_button_names_what_a_line_stands_under() {
        let icon = || Icon::empty();
        let picks = [Pick::With(0, "iCloud".into(), icon()), Pick::Under(1, "Dom".into(), icon(), 0), Pick::Line, Pick::With(2, "Gmail".into(), icon()), Pick::Under(3, "Dom".into(), icon(), 0)];
        assert_eq!([0, 1, 2, 3].map(|chosen| shown(&picks, &chosen).0), ["iCloud", "Dom – iCloud", "Gmail", "Dom – Gmail"]);
    }

    #[test]
    fn the_button_names_the_group_of_what_is_chosen() {
        let picks = [Pick::new(0, "Any"), Pick::Heading("iCloud".into()), Pick::new(1, "Inbox"), Pick::Heading("Gmail".into()), Pick::new(2, "Inbox")];
        assert_eq!(shown(&picks, &0).0, "Any");
        assert_eq!(shown(&picks, &2).0, "Inbox – Gmail");
        assert_eq!(shown(&picks, &7).0, "", "something that is no more");
    }
}
