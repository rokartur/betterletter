//! A recorder for the shortcut of each command.

use gpui_kit::component::IconName;
use gpui_kit::component::h_flex;
use gpui_kit::component::setting::{SettingField, SettingGroup, SettingItem, SettingPage};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::SettingsWindow;
use crate::keys::{self, COMMANDS, Command, Group, Overrides};
use crate::tr;
use crate::ui::icons::AppIcon;
use crate::ui::{self, Variant};

fn item(command: &'static Command, overrides: &Overrides, recording: Option<&'static str>, page: &WeakEntity<SettingsWindow>, cx: &App) -> SettingItem {
    let id = command.id();
    let now = keys::keys(command, overrides);
    let shown = |keys: &[&str]| if keys.is_empty() { tr!("settings.no_shortcut").to_string() } else { keys.iter().map(|key| keys::shown(key, cx)).collect::<Vec<_>>().join("  ") };
    let (changed, has, records) = (overrides.contains_key(id), !now.is_empty(), recording == Some(id));
    let label: SharedString = if records { tr!("settings.press_keys") } else { shown(&now).into() };
    let usual = keys::keys(command, &Overrides::new()).iter().map(|key| key.to_string()).collect::<Vec<_>>();
    let field = SettingField::render({
        let page = page.clone();
        move |_, _, _| {
            let (record, remove) = (page.clone(), page.clone());
            let variant = if records { Variant::Primary } else { Variant::Secondary };
            h_flex()
                .gap_1()
                .child(ui::button(SharedString::from(format!("record-{id}")), variant, label.clone()).h(px(28.)).on_click(move |_, _, cx| drop(record.update(cx, |page, cx| page.record(id, cx)))))
                .when(has && !records, |row| {
                    row.child(ui::icon_button(SharedString::from(format!("unassign-{id}")), Variant::Ghost, IconName::Close, tr!("settings.shortcut_remove")).on_click(move |_, window, cx| {
                        let _ = remove.update(cx, |page, cx| page.bind(id, None, window, cx));
                    }))
                })
        }
    });
    let first = usual.first().cloned();
    let page = page.clone();
    let field = field.on_reset(move |_| changed, move |window, cx| drop(page.update(cx, |page, cx| page.bind(id, first.as_deref(), window, cx))));
    let item = SettingItem::new(command.name(), field).id(SharedString::from(format!("shortcut-{id}"))).keywords([shown(&now)]);
    if changed { item.description(tr!("settings.shortcut_usual", keys = shown(&usual.iter().map(String::as_str).collect::<Vec<_>>()))) } else { item }
}

pub fn page(overrides: &Overrides, recording: Option<&'static str>, page: &WeakEntity<SettingsWindow>, cx: &App) -> SettingPage {
    let groups = Group::ALL.map(|group| {
        let items = COMMANDS.iter().filter(|command| command.group == group).map(|command| item(command, overrides, recording, page, cx));
        SettingGroup::new().title(group.name()).items(items.collect::<Vec<_>>())
    });
    SettingPage::new(tr!("settings.shortcuts")).icon(AppIcon::Keyboard).description(tr!("settings.shortcuts_note")).groups(groups)
}
