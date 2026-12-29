//! The page of the junk filter and of the senders the user blocked.

use betterletter_core::engine::Unwanted;
use betterletter_core::store::Mark;
use betterletter_core::{Action, Address};
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::setting::{SettingField, SettingGroup, SettingItem, SettingPage};
use gpui_kit::*;

use super::SettingsWindow;
use super::fields::{addresses, pick, switch};
use crate::errors::explain;
use crate::post::Post;
use crate::settings::{self, Settings};
use crate::tr;
use crate::ui::choice::{Pick, choice};
use crate::ui::icons::AppIcon;
use crate::ui::rules::ActionList;
use crate::ui::{self, Variant};

/// What happens to junk: one of the two usual things, or what the user put together.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Fate {
    Mark,
    Remove,
    Custom,
}

fn fate(cx: &App) -> Fate {
    let filter = &cx.global::<Settings>().engine.junk;
    match filter.action {
        _ if !filter.custom.is_empty() => Fate::Custom,
        Unwanted::Mark => Fate::Mark,
        Unwanted::Remove => Fate::Remove,
    }
}

fn set_fate(fate: Fate, page: &WeakEntity<SettingsWindow>, window: &mut Window, cx: &mut App) {
    settings::change(cx, |settings| {
        let filter = &mut settings.engine.junk;
        match fate {
            Fate::Mark => (filter.action, filter.custom) = (Unwanted::Mark, Vec::new()),
            Fate::Remove => (filter.action, filter.custom) = (Unwanted::Remove, Vec::new()),
            Fate::Custom if filter.custom.is_empty() => filter.custom = vec![Action::Junk],
            Fate::Custom => {}
        }
    });
    let _ = page.update(cx, |page, cx| page.make_junk_actions(window, cx));
}

fn ask_to_reset(window: &mut Window, cx: &mut App) {
    ui::ask(tr!("settings.junk_reset_title"), tr!("settings.junk_reset_text"), tr!("settings.junk_reset"), true, window, cx, |window, cx| {
        if let Err(error) = Post::of(cx).read(cx).engine.reset_junk() {
            window.push_notification(gpui_kit::component::notification::Notification::error(explain(&error)), cx);
        }
    });
}

pub fn page(actions: Option<&Entity<ActionList>>, page: &WeakEntity<SettingsWindow>, cx: &App) -> SettingPage {
    let off = !cx.global::<Settings>().engine.junk.on;
    let changed = |cx: &App| fate(cx) != Fate::Mark;
    let fates = {
        let (page, reset) = (page.clone(), page.clone());
        SettingField::render(move |_, _, cx| {
            let page = page.clone();
            let picks = vec![Pick::new(Fate::Mark, tr!("settings.junk_mark")), Pick::new(Fate::Remove, tr!("settings.junk_remove")), Pick::new(Fate::Custom, tr!("settings.junk_custom"))];
            choice("junk-fate", tr!("settings.junk_action"), &fate(cx), picks, move |fate, window, cx| set_fate(fate, &page, window, cx))
        })
        .on_reset(changed, move |window, cx| set_fate(Fate::Mark, &reset, window, cx))
    };
    let mut filter = SettingGroup::new()
        .item(switch("junk", tr!("settings.junk_on"), |settings| settings.engine.junk.on, |settings, on| settings.engine.junk.on = on).description(tr!("settings.junk_on_note")))
        .item(SettingItem::new(tr!("settings.junk_action"), fates).id("junk-action").disabled(off));
    if let Some(actions) = actions {
        let actions = actions.clone();
        filter = filter.item(SettingItem::render(move |_, _, _| actions.clone()).disabled(off));
    }
    filter = filter
        .item(switch("junk-trust", tr!("settings.junk_trust"), |settings| settings.engine.junk.trust, |settings, on| settings.engine.junk.trust = on).disabled(off))
        .item(switch("junk-first", tr!("settings.junk_first"), |settings| settings.engine.junk.first, |settings, on| settings.engine.junk.first = on).disabled(off));
    let spared = SettingGroup::new()
        .title(tr!("settings.junk_spare"))
        .item(switch("spare-known", tr!("settings.spare_known"), |settings| settings.engine.junk.spare_known, |settings, on| settings.engine.junk.spare_known = on).disabled(off))
        .item(switch("spare-met", tr!("settings.spare_met"), |settings| settings.engine.junk.spare_met, |settings, on| settings.engine.junk.spare_met = on).disabled(off))
        .item(switch("spare-named", tr!("settings.spare_named"), |settings| settings.engine.junk.spare_named, |settings, on| settings.engine.junk.spare_named = on).disabled(off));
    let reset = SettingItem::new(
        tr!("settings.junk_learnt"),
        SettingField::render(|_, _, _| ui::button("junk-reset", Variant::Secondary, tr!("settings.junk_reset_ask")).h(px(28.)).on_click(|_, window, cx| ask_to_reset(window, cx))),
    )
    .description(tr!("settings.junk_learnt_note"));
    let blocked =
        vec![Pick::new(None, tr!("settings.blocked_nothing")), Pick::new(Some(Unwanted::Mark), tr!("settings.blocked_mark")), Pick::new(Some(Unwanted::Remove), tr!("settings.blocked_remove"))];
    let list = SettingItem::render(|_, window, cx| {
        let list = Post::of(cx).read(cx).senders.iter().filter(|sender| sender.blocked).map(|sender| sender.address.clone()).collect();
        let mark = |address: &Address, on: bool, cx: &mut App| {
            if let Err(error) = Post::of(cx).read(cx).engine.mark_sender(address, Mark::Blocked(on)) {
                eprintln!("betterletter: {error}");
            }
        };
        addresses("blocked-senders", tr!("settings.blocked"), tr!("settings.blocked_none"), list, move |address, cx| mark(&address, true, cx), move |address, cx| mark(address, false, cx), window, cx)
    });
    SettingPage::new(tr!("settings.junk")).icon(AppIcon::OctagonAlert).group(filter).group(spared).group(SettingGroup::new().item(reset)).group(
        SettingGroup::new()
            .title(tr!("settings.blocked"))
            .item(pick("blocked", tr!("settings.blocked_action"), blocked, |settings| settings.engine.blocked, |settings, action| settings.engine.blocked = action))
            .item(list.id("blocked-list").keywords([tr!("settings.blocked")])),
    )
}
