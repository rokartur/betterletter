//! What a right click offers on the rows of the sidebar.

use betterletter_core::store::Mark;
use betterletter_core::{Account, AccountId, Address, Color, Folder, FolderId, Place, Role as Purpose, Smart, SmartId};
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::component::{Icon, IconName};
use gpui_kit::*;

use super::drag::{Order, step};
use super::new_folder::{self, Location};
use super::rows::Row;
use super::{Sidebar, SidebarEvent};
use crate::post::{Post, check_mail, folder_name, role_name};
use crate::settings::{self, Settings};
use crate::ui::icons::AppIcon;
use crate::ui::{self, Submenu as _};
use crate::{keys, tr};

/// An item that does something to the sidebar.
fn item(sidebar: &Entity<Sidebar>, label: SharedString, icon: impl Into<Icon>, run: impl Fn(&mut Sidebar, &mut Window, &mut Context<Sidebar>) + 'static) -> PopupMenuItem {
    let sidebar = sidebar.downgrade();
    PopupMenuItem::new(label).icon(ui::in_menu(icon)).on_click(move |_, window, cx| {
        let _ = sidebar.update(cx, |sidebar, cx| run(sidebar, window, cx));
    })
}

/// What dragging a row does, for the keyboard: a step up or down among those it stands with.
fn steps(sidebar: &Entity<Sidebar>, menu: PopupMenu, row: &Row, cx: &App) -> PopupMenu {
    let rows = &sidebar.read(cx).rows;
    let (up, down) = (step(rows, row, false), step(rows, row, true));
    if up.is_none() && down.is_none() {
        return menu;
    }
    let to = |label: SharedString, icon: IconName, order: Option<Order>| {
        let (row, none) = (row.clone(), order.is_none());
        item(sidebar, label, icon, move |sidebar, _, cx| {
            if let Some(order) = order.clone() {
                sidebar.arrange(&row, order, cx);
            }
        })
        .disabled(none)
    };
    menu.item(to(tr!("sidebar.move_up"), IconName::ArrowUp, up)).item(to(tr!("sidebar.move_down"), IconName::ArrowDown, down))
}

/// The menu of a row that opens a place. `folder` is the one folder the place stands for, if it is one.
pub fn place(sidebar: &Entity<Sidebar>, menu: PopupMenu, row: &Row, place: &Place, folder: Option<FolderId>, window: &mut Window, cx: &mut Context<PopupMenu>) -> PopupMenu {
    let mut menu = menu.min_w(px(210.));
    let post = Post::of(cx).read(cx);
    if let Some(folder) = folder.and_then(|id| post.folder(id)).cloned() {
        return folder_menu(sidebar, menu, row, place, &folder, window, cx);
    }
    match place {
        Place::Smart(id) => {
            let (id, name) = (*id, SharedString::from(post.name(place, cx)));
            menu = menu
                .item(item(sidebar, tr!("smart.edit"), AppIcon::Pencil, move |_, _, cx| cx.emit(SidebarEvent::Smart(Some(id)))))
                .item(item(sidebar, tr!("smart.duplicate"), IconName::Copy, move |sidebar, _, cx| {
                    let post = sidebar.post.read(cx);
                    if let Some(own) = post.smart(id) {
                        let mut copy = Smart { id: 0, name: tr!("smart.copy_name", name = own.name).to_string(), ..own.clone() };
                        let done = post.engine.save_smart(&mut copy);
                        sidebar.report(done, cx);
                    }
                }))
                .item(favourite(place, cx));
            menu = steps(sidebar, menu, row, cx)
                .separator()
                .item(item(sidebar, tr!("smart.delete"), AppIcon::Trash, move |sidebar, window, cx| sidebar.confirm_delete_smart(id, name.clone(), window, cx)).danger());
        }
        Place::Vip(Some(email)) => {
            let address = post.sender(email).map_or_else(|| Address::new("", email), |sender| sender.address.clone());
            menu = steps(sidebar, menu.item(favourite(place, cx)), row, cx).separator().item(item(sidebar, tr!("sender.not_vip"), IconName::StarOff, move |sidebar, _, cx| {
                let done = sidebar.post.read(cx).engine.mark_sender(&address, Mark::Vip(false));
                sidebar.report(done, cx);
            }));
        }
        Place::Flagged(Some(color)) => {
            let color = *color;
            menu = menu.item(item(sidebar, tr!("sidebar.rename"), AppIcon::Pencil, move |_, window, cx| name_flag(color, window, cx))).item(favourite(place, cx));
            menu = steps(sidebar, menu, row, cx);
        }
        Place::Role(role) => {
            let (role, unread) = (*role, post.folders_in(place).iter().any(|folder| folder.unread > 0));
            let total: u32 = post.folders_in(place).iter().map(|folder| folder.total).sum();
            menu = menu.item(read_all(sidebar, place).disabled(!unread)).item(favourite(place, cx));
            menu = steps(sidebar, menu, row, cx);
            if matches!(role, Purpose::Trash | Purpose::Junk) {
                menu =
                    menu.separator().item(item(sidebar, tr!("sidebar.empty"), AppIcon::Trash, move |sidebar, window, cx| sidebar.confirm_erase(role, None, window, cx)).disabled(total == 0).danger());
            }
        }
        Place::Flagged(None) | Place::Vip(None) | Place::Reminders | Place::Several(_) | Place::Folder(_) | Place::Search { .. } => menu = steps(sidebar, menu.item(favourite(place, cx)), row, cx),
    }
    menu
}

fn read_all(sidebar: &Entity<Sidebar>, place: &Place) -> PopupMenuItem {
    let place = place.clone();
    item(sidebar, tr!("sidebar.read_all"), AppIcon::MailCheck, move |_, _, cx| cx.emit(SidebarEvent::ReadAll(place.clone())))
}

/// Puts a place among the favourites, or takes it out.
fn favourite(place: &Place, cx: &App) -> PopupMenuItem {
    let (on, place) = (cx.global::<Settings>().favourites.contains(place), place.clone());
    let label = if on { tr!("sidebar.not_favourite") } else { tr!("sidebar.favourite") };
    PopupMenuItem::new(label).icon(ui::in_menu(if on { IconName::HeartOff } else { IconName::Heart })).on_click(move |_, _, cx| toggle_favourite(&place, cx))
}

pub fn toggle_favourite(place: &Place, cx: &mut App) {
    settings::change(cx, |settings| match settings.favourites.iter().position(|own| own == place) {
        Some(at) => drop(settings.favourites.remove(at)),
        None => settings.favourites.push(place.clone()),
    });
}

fn folder_menu(sidebar: &Entity<Sidebar>, menu: PopupMenu, row: &Row, place: &Place, folder: &Folder, window: &mut Window, cx: &mut Context<PopupMenu>) -> PopupMenu {
    let post = Post::of(cx).read(cx);
    let (id, account, own) = (folder.id, folder.account, folder.clone());
    let local = post.account(account).is_some_and(|account| account.is_local() || account.keeps_mail_here());
    let holds = folder.delimiter.is_some_and(|delimiter| {
        let inside = format!("{}{delimiter}", folder.path);
        post.folders.iter().any(|other| other.account == account && other.path.starts_with(&inside))
    });
    let mut menu = menu.item(read_all(sidebar, &Place::Folder(id)).disabled(folder.unread == 0));
    menu = steps(sidebar, menu.item(favourite(place, cx)), row, cx).separator();
    let post = Post::of(cx).read(cx);
    if folder.nests {
        let inside = Location::new(account, Some(id), post);
        menu = menu.item(item(sidebar, tr!("sidebar.new_folder_inside"), AppIcon::FolderPlus, move |_, window, cx| new_folder::open(inside, window, cx)));
    }
    if folder.role.is_none() {
        let named = own.clone();
        menu = menu.item(item(sidebar, tr!("sidebar.rename"), AppIcon::Pencil, move |_, window, cx| name_folder(&named, window, cx)));
        if folder.selectable && !local {
            // The server did not say what this mailbox is for, or the user wants another one.
            let weak = sidebar.downgrade();
            menu = menu.inner(AppIcon::FolderCog, tr!("sidebar.use_as"), window, cx, move |mut menu, _, _| {
                for role in [Purpose::Drafts, Purpose::Sent, Purpose::Archive, Purpose::Junk, Purpose::Trash] {
                    let sidebar = weak.clone();
                    menu = menu.item(PopupMenuItem::new(role_name(role)).icon(ui::in_menu(super::rows::icon_of(Some(role)))).on_click(move |_, _, cx| {
                        let _ = sidebar.update(cx, |sidebar, cx| sidebar.use_as(id, role, cx));
                    }));
                }
                menu
            });
        }
    }
    menu = menu.separator().item(item(sidebar, tr!("command.export"), AppIcon::FileDown, move |_, _, cx| cx.emit(SidebarEvent::Export(id))));
    if !local {
        menu = menu.item(item(sidebar, tr!("command.rebuild"), AppIcon::FolderSync, move |sidebar, _, cx| {
            let done = sidebar.post.read(cx).engine.rebuild(id);
            sidebar.report(done, cx);
        }));
    }
    if matches!(folder.role, Some(Purpose::Trash | Purpose::Junk)) {
        let named = own.clone();
        menu = menu.separator().item(item(sidebar, tr!("sidebar.empty"), AppIcon::Trash, move |sidebar, window, cx| sidebar.confirm_empty(&named, window, cx)).disabled(folder.total == 0).danger());
    }
    if folder.role.is_none() {
        // Servers disagree on what becomes of the folders inside, so those go first.
        menu = menu.separator().item(item(sidebar, tr!("sidebar.delete_folder"), AppIcon::Trash, move |sidebar, window, cx| sidebar.confirm_delete(&own, window, cx)).disabled(holds).danger());
    }
    menu
}

pub fn account(sidebar: &Entity<Sidebar>, menu: PopupMenu, row: &Row, id: AccountId, cx: &mut Context<PopupMenu>) -> PopupMenu {
    let post = Post::of(cx).read(cx);
    let total = |role: Purpose| post.folder_of(id, role).map_or(0, |folder| folder.total);
    let inside = Location::new(id, None, post);
    let menu = menu
        .min_w(px(210.))
        .item(item(sidebar, tr!("command.check_mail"), IconName::RefreshCw, move |_, _, cx| check_mail(Some(id), cx)).action(Box::new(keys::CheckMail)))
        .item(item(sidebar, tr!("sidebar.new_folder"), AppIcon::FolderPlus, move |_, window, cx| new_folder::open(inside, window, cx)))
        .separator()
        .item(item(sidebar, tr!("sidebar.describe"), AppIcon::Pencil, move |_, window, cx| describe(id, window, cx)))
        .item(item(sidebar, tr!("sidebar.account_info"), IconName::Info, move |_, _, cx| cx.emit(SidebarEvent::Info(id))))
        .item(item(sidebar, tr!("sidebar.account_settings"), IconName::Settings, move |_, _, cx| cx.emit(SidebarEvent::Account(id))))
        .separator();
    steps(sidebar, menu, row, cx)
        .item(item(sidebar, tr!("sidebar.turn_off"), AppIcon::Power, move |sidebar, _, cx| sidebar.turn_off(id, cx)))
        .separator()
        .item(
            item(sidebar, tr!("command.erase_junk"), AppIcon::Eraser, move |sidebar, window, cx| sidebar.confirm_erase(Purpose::Junk, Some(id), window, cx))
                .disabled(total(Purpose::Junk) == 0)
                .danger(),
        )
        .item(
            item(sidebar, tr!("command.erase_trash"), AppIcon::Trash, move |sidebar, window, cx| sidebar.confirm_erase(Purpose::Trash, Some(id), window, cx))
                .disabled(total(Purpose::Trash) == 0)
                .danger(),
        )
}

impl Sidebar {
    /// From now on the account keeps its drafts, its sent mail and so on in this folder.
    fn use_as(&mut self, folder: FolderId, role: Purpose, cx: &mut Context<Sidebar>) {
        let post = self.post.read(cx);
        let Some((account, path)) = post.folder(folder).and_then(|folder| Some((post.account(folder.account)?.clone(), folder.path.clone()))) else { return };
        let mut roles = account.roles.clone();
        roles.retain(|(own, at)| *own != role && *at != path);
        roles.push((role, path));
        let done = post.engine.update_account(&Account { roles, ..account }, None);
        self.report(done, cx);
    }

    fn turn_off(&mut self, id: AccountId, cx: &mut Context<Sidebar>) {
        let post = self.post.read(cx);
        let Some(account) = post.account(id).cloned() else { return };
        let done = post.engine.update_account(&Account { off: true, ..account }, None);
        self.report(done, cx);
    }

    pub fn confirm_empty(&mut self, folder: &Folder, window: &mut Window, cx: &mut Context<Sidebar>) {
        let id = folder.id;
        self.confirm(tr!("sidebar.empty_title", name = folder_name(folder)), tr!("sidebar.empty_description"), tr!("sidebar.empty_ok"), window, cx, move |sidebar, cx| {
            let done = sidebar.post.read(cx).engine.empty_folder(id);
            sidebar.report(done, cx);
        });
    }

    /// Asks before the trash or the junk of one account, or of all of them, is deleted for good.
    pub fn confirm_erase(&mut self, role: Purpose, account: Option<AccountId>, window: &mut Window, cx: &mut Context<Sidebar>) {
        let title = match account.and_then(|id| self.post.read(cx).account(id)) {
            Some(account) => tr!("sidebar.erase_title", name = role_name(role), account = account.title()),
            None if self.post.read(cx).accounts.len() > 1 => tr!("sidebar.erase_all_title", name = role_name(role)),
            None => tr!("sidebar.empty_title", name = role_name(role)),
        };
        self.confirm(title, tr!("sidebar.empty_description"), tr!("sidebar.empty_ok"), window, cx, move |sidebar, cx| {
            let done = sidebar.post.read(cx).engine.erase(role, account);
            sidebar.report(done, cx);
        });
    }

    fn confirm_delete(&mut self, folder: &Folder, window: &mut Window, cx: &mut Context<Sidebar>) {
        let id = folder.id;
        self.confirm(tr!("sidebar.delete_title", name = folder_name(folder)), tr!("sidebar.delete_description"), tr!("sidebar.delete_ok"), window, cx, move |sidebar, cx| {
            sidebar.leave(&Place::Folder(id), cx);
            let done = sidebar.post.read(cx).engine.remove_folder(id);
            sidebar.report(done, cx);
        });
    }

    fn confirm_delete_smart(&mut self, id: SmartId, name: SharedString, window: &mut Window, cx: &mut Context<Sidebar>) {
        self.confirm(tr!("sidebar.delete_title", name = name), tr!("smart.delete_description"), tr!("smart.delete"), window, cx, move |sidebar, cx| {
            sidebar.leave(&Place::Smart(id), cx);
            let done = sidebar.post.read(cx).engine.remove_smart(id);
            sidebar.report(done, cx);
        });
    }

    /// Goes back to the inbox from a place that is about to go.
    fn leave(&mut self, place: &Place, cx: &mut Context<Sidebar>) {
        if self.current.as_ref() == Some(place) {
            cx.emit(SidebarEvent::Open(Place::Role(Purpose::Inbox)));
        }
    }

    fn confirm(&mut self, title: SharedString, text: SharedString, ok: SharedString, window: &mut Window, cx: &mut Context<Sidebar>, run: impl Fn(&mut Sidebar, &mut Context<Sidebar>) + 'static) {
        let sidebar = cx.weak_entity();
        ui::ask(title, text, ok, true, window, cx, move |_, cx| drop(sidebar.update(cx, |sidebar, cx| run(sidebar, cx))));
    }
}

fn name_folder(folder: &Folder, window: &mut Window, cx: &mut Context<Sidebar>) {
    let id = folder.id;
    ui::ask_name(tr!("sidebar.rename_title"), tr!("sidebar.folder_name"), &folder.name, tr!("sidebar.rename_ok"), window, cx, move |name, cx| Post::of(cx).read(cx).engine.rename_folder(id, &name));
}

/// What the user calls the account, instead of its address.
fn describe(id: AccountId, window: &mut Window, cx: &mut Context<Sidebar>) {
    let Some(now) = Post::of(cx).read(cx).account(id).map(|account| account.title().to_string()) else { return };
    ui::ask_name(tr!("sidebar.describe_title"), tr!("settings.account_label"), &now, tr!("dialog.save"), window, cx, move |label, cx| {
        let post = Post::of(cx).read(cx);
        let Some(account) = post.account(id).cloned() else { return Ok(()) };
        post.engine.update_account(&Account { label, ..account }, None)
    });
}

/// What the user calls the mail with a flag of this colour.
fn name_flag(color: Color, window: &mut Window, cx: &mut Context<Sidebar>) {
    let now = cx.global::<Settings>().flag_name(color);
    ui::ask_name(tr!("sidebar.rename_flag"), tr!("sidebar.flag_name"), &now, tr!("sidebar.rename_ok"), window, cx, move |name, cx| {
        settings::change(cx, |settings| drop(settings.flag_names.insert(color, name)));
        Ok(())
    });
}
