//! One page for all accounts, and one for each of them.

use betterletter_core::engine::Status;
use betterletter_core::{Account, AccountId, FilesAhead, Folder, Protocol, Role as Purpose, oauth};
use gpui_kit::component::setting::{SettingField, SettingGroup, SettingItem, SettingPage};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, IconName, StyledExt as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::*;

use super::fields::{addresses, typed};
use super::{Page, SettingsWindow};
use crate::errors::explain;
use crate::post::{Post, account_name, check_mail, role_name};
use crate::settings::{self, Settings};
use crate::tr;
use crate::ui::accounts::{self, server_text};
use crate::ui::activity::{render_status, status_text};
use crate::ui::choice::{Pick, choice};
use crate::ui::icons::AppIcon;
use crate::ui::sidebar::icon_of;
use crate::ui::{self, Badge, TEXT, Tone, Variant};

/// Changes an account and keeps it; the engine starts it anew where that matters.
pub fn change(id: AccountId, cx: &mut App, change: impl FnOnce(&mut Account)) {
    let post = Post::of(cx);
    let Some(mut account) = post.read(cx).account(id).cloned() else { return };
    let before = account.clone();
    change(&mut account);
    if account == before {
        return;
    }
    if let Err(error) = post.read(cx).engine.update_account(&account, None) {
        eprintln!("betterletter: {error}");
    }
    post.update(cx, |post, cx| {
        post.reload(cx);
        cx.notify();
    });
}

/// Puts an account before or after the one next to it.
fn shift(id: AccountId, up: bool, cx: &mut App) {
    let post = Post::of(cx).read(cx);
    let mut order: Vec<AccountId> = post.known.iter().filter(|account| !account.is_local()).map(|account| account.id).collect();
    let Some(at) = order.iter().position(|own| *own == id) else { return };
    let to = if up { at.checked_sub(1) } else { Some(at + 1).filter(|to| *to < order.len()) };
    let Some(to) = to else { return };
    order.swap(at, to);
    order.extend(post.local().map(|local| local.id));
    if let Err(error) = post.engine.order_accounts(&order) {
        eprintln!("betterletter: {error}");
    }
}

fn row(account: &Account, first: bool, last: bool, page: &WeakEntity<SettingsWindow>, cx: &App) -> impl IntoElement + use<> {
    let id = account.id;
    let theme = cx.theme();
    let (muted, hover) = (theme.muted_foreground, theme.accent.opacity(0.5));
    let status = Post::of(cx).read(cx).status(id);
    let about = if account.off { Badge::new(Tone::Neutral, tr!("status.off")).into_any_element() } else { render_status(&status, cx).into_any_element() };
    let moves = |up: bool, off: bool| {
        let (name, icon, text) = if up { ("up", IconName::ArrowUp, tr!("settings.move_up")) } else { ("down", IconName::ArrowDown, tr!("settings.move_down")) };
        ui::icon_button((name, id as u64), Variant::Ghost, icon, text).disabled(off).on_click(move |_, _, cx| {
            cx.stop_propagation();
            shift(id, up, cx);
        })
    };
    let page = page.clone();
    h_flex()
        .id(("account-row", id as u64))
        .gap_3()
        .px_2()
        .py_2()
        .rounded(theme.radius)
        .cursor_pointer()
        .hover(move |this| this.bg(hover))
        .on_click(move |_, _, cx| drop(page.update(cx, |page, cx| page.show(Page::Account(id), cx))))
        .child(gpui_kit::component::Icon::new(AppIcon::Mail).size_4().flex_none().text_color(muted))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(div().truncate().font_medium().child(account_name(account)))
                .child(div().truncate().text_xs().text_color(muted).child(account.email.clone()))
                // As high as a badge, so that no row moves away from under the pointer when an account is turned on.
                .child(h_flex().pt_0p5().min_h(px(24.)).text_xs().text_color(muted).child(about)),
        )
        .child(moves(true, first))
        .child(moves(false, last))
        .child(
            ui::switch(("account-on", id as u64), format!("{}, {}", tr!("settings.account_on"), account_name(account)), !account.off, move |on, _, cx| change(id, cx, |account| account.off = !on))
                .tip(),
        )
}

/// A field for a thing of the program the user registered with a provider.
fn program(id: &'static str, title: SharedString, masked: bool, get: fn(&Settings) -> String, set: fn(&mut Settings, String)) -> SettingItem {
    let name = title.clone();
    let field = SettingField::render(move |_, window, cx| {
        let value = get(cx.global::<Settings>());
        typed(id, SharedString::default(), value, masked, move |text, cx| settings::change(cx, |settings| set(settings, text)), window, cx).w(px(300.)).aria_label(name.clone())
    });
    SettingItem::new(title, field).id(id)
}

pub fn all(page: &WeakEntity<SettingsWindow>) -> SettingPage {
    let own = page.clone();
    let list = SettingItem::render(move |_, _, cx| {
        let known: Vec<Account> = Post::of(cx).read(cx).known.iter().filter(|account| !account.is_local()).cloned().collect();
        let last = known.len().saturating_sub(1);
        let rows: Vec<_> = known.iter().enumerate().map(|(at, account)| row(account, at == 0, at == last, &own, cx).into_any_element()).collect();
        let none = rows.is_empty().then(|| div().px_2().text_color(cx.theme().muted_foreground).child(tr!("settings.no_accounts")));
        v_flex().w_full().gap_1().text_size(TEXT).children(rows).children(none)
    });
    SettingPage::new(tr!("settings.accounts"))
        .icon(AppIcon::AtSign)
        .title_suffix(|_, _| div().pl_2().child(ui::button("add-account", Variant::Secondary, tr!("command.add_account")).h(px(28.)).icon(IconName::Plus).on_click(|_, _, cx| accounts::add(cx))))
        .group(SettingGroup::new().item(list.id("accounts").keywords([tr!("settings.accounts")])))
        .group(
            SettingGroup::new()
                .title(tr!("settings.programs"))
                .description(tr!("settings.programs_note"))
                .item(program(
                    "microsoft-id",
                    tr!("settings.microsoft_id"),
                    false,
                    |settings| settings.microsoft.id.clone(),
                    |settings, id| settings.microsoft = oauth::App { id, ..Default::default() },
                ))
                .item(program("google-id", tr!("settings.google_id"), false, |settings| settings.google.id.clone(), |settings, id| settings.google.id = id))
                .item(program("google-secret", tr!("settings.google_secret"), true, |settings| settings.google.secret.clone(), |settings, secret| settings.google.secret = secret)),
        )
}

/// How the account is doing, and what to do about it.
fn status(account: &Account, cx: &App) -> SettingItem {
    let id = account.id;
    let status = Post::of(cx).read(cx).status(id);
    let (off, blocked, paused) = (account.off, matches!(status, Status::Blocked(_)), status == Status::Paused);
    let field = SettingField::render(move |_, _, _| {
        let action = if blocked {
            ui::button("fix", Variant::Primary, tr!("sidebar.fix")).on_click(move |_, _, cx| accounts::fix(id, cx))
        } else {
            let label = if paused { tr!("status.go_online") } else { tr!("activity.check") };
            ui::button("check-now", Variant::Secondary, label).disabled(off).on_click(move |_, _, cx| check_mail(Some(id), cx))
        };
        let info = ui::button("info", Variant::Secondary, tr!("settings.account_info")).on_click(move |_, window, cx| accounts::info(id, window, cx));
        h_flex().gap_2().child(action.h(px(28.))).child(info.h(px(28.)))
    });
    let about = if off { tr!("status.off") } else { status_text(&status).into() };
    SettingItem::new(tr!("settings.account_status"), field).description(about)
}

/// A text of the account.
fn text(name: &'static str, id: AccountId, title: SharedString, hint: SharedString, get: fn(&Account) -> String, set: fn(&mut Account, String)) -> SettingItem {
    let label = title.clone();
    let field = SettingField::render(move |_, window, cx| {
        let value = Post::of(cx).read(cx).account(id).map(get).unwrap_or_default();
        typed(SharedString::from(format!("{name}-{id}")), hint.clone(), value, false, move |text, cx| change(id, cx, |account| set(account, text)), window, cx).w(px(260.)).aria_label(label.clone())
    });
    SettingItem::new(title, field)
}

/// One of a few answers for the account.
fn answer<T: Clone + PartialEq + 'static>(name: &'static str, id: AccountId, title: SharedString, picks: Vec<Pick<T>>, now: T, set: impl Fn(&mut Account, T) + 'static) -> SettingItem {
    let set = std::rc::Rc::new(set);
    let label = title.clone();
    let field = SettingField::render(move |_, _, _| {
        let set = set.clone();
        choice(name, label.clone(), &now, picks.clone(), move |value, _, cx| change(id, cx, |account| set(account, value)))
    });
    SettingItem::new(title, field)
}

/// Where the account keeps what belongs in a mailbox of this kind. The mailboxes go by the names the server has for
/// them: elsewhere the one that is chosen here goes by its kind.
fn mailbox(account: &Account, role: Purpose, title: SharedString, cx: &App) -> SettingItem {
    let post = Post::of(cx).read(cx);
    let path = |folder: &Folder| folder.parents.iter().map(String::as_str).chain([folder.name.as_str()]).collect::<Vec<_>>().join(" / ");
    let now = account.roles.iter().find(|(own, _)| *own == role).map(|(_, path)| path.clone());
    // Which one it would be without the choice of the user is not known while there is one.
    let found = post.folder_of(account.id, role).filter(|_| now.is_none());
    let mut picks = vec![Pick::new(None, found.map_or_else(|| tr!("settings.by_itself"), |folder| tr!("settings.by_itself_as", name = path(folder)))), Pick::Line];
    let folders = post.folders.iter().filter(|folder| folder.account == account.id && folder.selectable && !matches!(folder.role, Some(Purpose::Inbox | Purpose::View | Purpose::All)));
    picks.extend(folders.map(|folder| Pick::With(Some(folder.path.clone()), path(folder).into(), icon_of(folder.role))));
    answer(role.name(), account.id, title, picks, now, move |account, path| {
        account.roles.retain(|(own, _)| *own != role);
        account.roles.extend(path.map(|path| (role, path)));
    })
}

/// After how long a mailbox is emptied.
fn erasing(name: &'static str, id: AccountId, title: SharedString, now: Option<u32>, set: fn(&mut Account, Option<u32>)) -> SettingItem {
    let picks = vec![
        Pick::new(None, tr!("settings.never")),
        Pick::new(Some(1), tr!("settings.after_day")),
        Pick::new(Some(7), tr!("settings.after_week")),
        Pick::new(Some(30), tr!("settings.after_month")),
        Pick::new(Some(0), tr!("settings.when_quitting")),
    ];
    answer(name, id, title, picks, now, set)
}

fn aliases(account: &Account) -> SettingItem {
    let id = account.id;
    let list = account.aliases.clone();
    SettingItem::render(move |_, window, cx| {
        let add = move |address: betterletter_core::Address, cx: &mut App| {
            change(id, cx, |account| {
                if !account.is_me(&address.email) {
                    account.aliases.push(address);
                }
            });
        };
        let remove = move |address: &betterletter_core::Address, cx: &mut App| change(id, cx, |account| account.aliases.retain(|own| !own.same(&address.email)));
        addresses(format!("aliases-{id}"), tr!("settings.aliases"), tr!("settings.aliases_none"), list.clone(), add, remove, window, cx)
    })
    .keywords([tr!("settings.aliases")])
}

fn ask_to_remove(id: AccountId, window: &mut Window, cx: &mut App) {
    let Some(account) = Post::of(cx).read(cx).account(id).cloned() else { return };
    // What only this computer has goes for good; of the rest the server has its own.
    let text = if account.keeps_mail_here() { tr!("settings.remove_only_copy") } else { tr!("settings.remove_text") };
    let title = tr!("settings.remove_title", name = account_name(&account));
    ui::ask(title, text, tr!("settings.remove_account"), true, window, cx, move |window, cx| {
        let post = Post::of(cx);
        let engine = post.read(cx).engine.clone();
        // The keychain may ask the user something first, and the window it waits behind must not stand still.
        let removed = cx.background_spawn(async move { engine.remove_account(id) });
        window
            .spawn(cx, async move |cx| {
                let removed = removed.await;
                let _ = cx.update(|window, cx| {
                    post.update(cx, |post, cx| {
                        post.reload(cx);
                        cx.notify();
                    });
                    if let Err(error) = removed {
                        window.push_notification(gpui_kit::component::notification::Notification::error(explain(&error)), cx);
                    }
                });
            })
            .detach();
    });
}

pub fn one(account: &Account, cx: &App) -> SettingPage {
    let id = account.id;
    let on = !account.off;
    let whether = SettingItem::new(
        tr!("settings.account_on"),
        SettingField::render(move |_, _, _| ui::switch("on", tr!("settings.account_on"), on, move |on, _, cx| change(id, cx, |account| account.off = !on))),
    )
    .description(tr!("settings.account_on_note"));
    let mail = SettingGroup::new().title(tr!("settings.account_mail"));
    let mail = match account.protocol {
        Protocol::Imap => {
            let files = [(FilesAhead::All, tr!("settings.files_all")), (FilesAhead::Recent, tr!("settings.files_recent")), (FilesAhead::None, tr!("settings.files_none"))];
            let files = files.map(|(files, name)| Pick::new(files, name)).into();
            mail.item(answer("files", id, tr!("settings.files_ahead"), files, account.files, |account, files| account.files = files).description(tr!("settings.files_ahead_note")))
        }
        // A message comes with all of its files, and what may be done later is to delete it there.
        Protocol::Pop => {
            let days = vec![
                Pick::new(Some(0), tr!("settings.right_away")),
                Pick::new(Some(1), tr!("settings.after_day")),
                Pick::new(Some(7), tr!("settings.after_week")),
                Pick::new(Some(30), tr!("settings.after_month")),
                Pick::new(None, tr!("settings.never")),
            ];
            mail.item(answer("pop-days", id, tr!("settings.pop_days"), days, account.pop_days, |account, days| account.pop_days = days))
        }
    };
    let mut boxes = SettingGroup::new().title(tr!("settings.account_boxes"));
    if account.protocol == Protocol::Imap {
        boxes = boxes
            .description(tr!("settings.account_boxes_note"))
            .items([Purpose::Drafts, Purpose::Sent, Purpose::Archive, Purpose::Junk, Purpose::Trash].map(|role| mailbox(account, role, role_name(role).into(), cx)));
    }
    boxes = boxes.item(erasing("junk-days", id, tr!("settings.junk_days"), account.junk_days, |account, days| account.junk_days = days)).item(erasing(
        "trash-days",
        id,
        tr!("settings.trash_days"),
        account.trash_days,
        |account, days| account.trash_days = days,
    ));
    let servers = SettingItem::new(
        tr!("settings.servers"),
        SettingField::render(move |_, _, _| ui::button("servers", Variant::Secondary, tr!("settings.change_servers")).h(px(28.)).on_click(move |_, _, cx| accounts::fix(id, cx))),
    )
    .description(format!("{}\n{}", server_text(&account.imap), server_text(&account.smtp)));
    let remove = SettingItem::new(
        tr!("settings.remove_account"),
        SettingField::render(move |_, _, cx| ui::danger_button("remove-account", tr!("settings.remove_account_ask"), cx).h(px(28.)).on_click(move |_, window, cx| ask_to_remove(id, window, cx))),
    )
    .description(tr!("settings.remove_note"));
    SettingPage::new(account_name(account))
        .icon(AppIcon::Mail)
        .description(account.email.clone())
        .resettable(false)
        .group(
            SettingGroup::new()
                .item(whether)
                .item(status(account, cx))
                .item(
                    text("label", id, tr!("settings.account_label"), account.email.clone().into(), |account| account.label.clone(), |account, label| account.label = label)
                        .description(tr!("settings.account_label_note")),
                )
                .item(text("name", id, tr!("account.name"), tr!("account.name_hint"), |account| account.name.clone(), |account, name| account.name = name).description(tr!("settings.name_note"))),
        )
        .group(SettingGroup::new().title(tr!("settings.aliases")).description(tr!("settings.aliases_note")).item(aliases(account)))
        .group(mail)
        .group(boxes)
        .group(SettingGroup::new().title(tr!("account.servers")).item(servers).item(remove))
}
