//! What a right click on a line offers.

use std::rc::Rc;

use betterletter_core::store::Mark;
use betterletter_core::{Category, Color, Conversation, Raise, Role as Purpose};
use gpui_kit::component::list::ListState;
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::component::{Icon, IconName, Side};
use gpui_kit::*;

use super::rows::Rows;
use super::{Asking, MailList, MailListEvent};
use crate::acts::Act;
use crate::post::{Post, category_name, folder_name, sender_of};
use crate::settings::Settings;
use crate::ui::icons::{AppIcon, filled};
use crate::ui::{self, Submenu as _, flag_color};
use crate::{dates, keys, tr};

/// The colours of a flag as rows of a menu, the ones in use marked, and the way to take the flag off.
pub fn flags(menu: PopupMenu, on: Option<Color>, choose: impl Fn(Option<Color>, &mut Window, &mut App) + Clone + 'static, cx: &App) -> PopupMenu {
    let settings = cx.global::<Settings>();
    let mut menu = menu.check_side(Side::Right);
    for color in Color::ALL {
        let choose = choose.clone();
        let icon = filled(AppIcon::Flag).text_color(flag_color(color, cx));
        menu = menu.item(PopupMenuItem::new(settings.flag_name(color)).icon(ui::in_menu(icon)).checked(on == Some(color)).on_click(move |_, window, cx| choose(Some(color), window, cx)));
    }
    if on.is_some() {
        menu = menu.separator().item(PopupMenuItem::new(tr!("list.unflag")).icon(ui::in_menu(AppIcon::FlagOff)).on_click(move |_, window, cx| choose(None, window, cx)));
    }
    menu
}

/// When to be reminded: soon, tonight, tomorrow, or another time the user names.
pub fn reminders(mut menu: PopupMenu, set: Option<i64>, choose: impl Fn(Option<i64>, &mut Window, &mut App) + Clone + 'static, other: impl Fn(&mut Window, &mut App) + 'static) -> PopupMenu {
    let now = dates::now();
    for (name, at) in dates::remind(&now) {
        let choose = choose.clone();
        menu = menu.item(ui::timed(name, dates::long(at, &now).into()).on_click(move |_, window, cx| choose(Some(at), window, cx)));
    }
    menu = menu.separator().item(PopupMenuItem::new(tr!("later.other")).icon(ui::in_menu(AppIcon::CalendarClock)).on_click(move |_, window, cx| other(window, cx)));
    if let Some(at) = set {
        menu = menu
            .separator()
            .label(tr!("remind.set", time = dates::long(at, &now)))
            .item(PopupMenuItem::new(tr!("remind.forget")).icon(ui::in_menu(AppIcon::AlarmClockOff)).on_click(move |_, window, cx| choose(None, window, cx)));
    }
    menu
}

impl MailList {
    /// Marks the line for as long as the menu that is being built is open.
    fn point_at(list: &Entity<MailList>, key: i64, window: &mut Window, cx: &mut Context<PopupMenu>) {
        let point = |state: &mut ListState<Rows>, key: Option<i64>, cx: &mut Context<ListState<Rows>>| {
            state.delegate_mut().pointed = key;
            cx.notify();
        };
        let state = list.read(cx).state.clone();
        state.update(cx, |state, cx| point(state, Some(key), cx));
        ui::once_closed(window, cx, move |cx| {
            state.update(cx, |state, cx| {
                // Another menu may be open by now.
                if state.delegate().pointed == Some(key) {
                    point(state, None, cx);
                }
            });
        });
    }

    pub(super) fn menu(list: &Entity<MailList>, menu: PopupMenu, key: i64, window: &mut Window, cx: &mut Context<PopupMenu>) -> PopupMenu {
        MailList::point_at(list, key, window, cx);
        let this = list.read(cx);
        let targets = Rc::new(this.targets(key, cx));
        let Some(first) = targets.first().cloned() else { return menu };
        let alone = targets.len() == 1;
        let post = Post::of(cx).read(cx);
        let folder = first.messages.last().and_then(|message| post.folder_of_message(*message));
        let role = folder.and_then(|folder| folder.role);
        let usual = if alone {
            first.messages.last().and_then(|message| post.engine.store().usual_folder(*message).ok().flatten()).and_then(|id| post.folder(id)).map(|folder| (folder.id, folder_name(folder)))
        } else {
            None
        };
        let sender = sender_of(&first).cloned();
        let known = sender.as_ref().and_then(|sender| post.sender(&sender.email)).cloned().unwrap_or_default();
        let any = |test: fn(&Conversation) -> bool| targets.iter().any(test);
        let (unread, muted) = (any(|line| line.unread), targets.iter().all(|line| line.muted));
        let (draft, trash) = (role == Some(Purpose::Drafts), role == Some(Purpose::Trash));

        let act = |label: SharedString, icon: Icon, act: Act| {
            let (list, targets) = (list.downgrade(), targets.clone());
            PopupMenuItem::new(label).icon(ui::in_menu(icon)).on_click(move |_, _, cx| {
                let _ = list.update(cx, |_, cx| cx.emit(MailListEvent::Act(act, targets.to_vec())));
            })
        };
        let ask = |label: SharedString, icon: Icon, asking: Asking| {
            let (list, targets) = (list.downgrade(), targets.clone());
            PopupMenuItem::new(label).icon(ui::in_menu(icon)).on_click(move |_, _, cx| {
                let _ = list.update(cx, |_, cx| cx.emit(MailListEvent::Ask(asking, targets.to_vec())));
            })
        };
        let mark = |label: SharedString, icon: Icon, mark: Mark| {
            let (list, targets) = (list.downgrade(), targets.clone());
            PopupMenuItem::new(label).icon(ui::in_menu(icon)).on_click(move |_, _, cx| {
                let _ = list.update(cx, |_, cx| cx.emit(MailListEvent::Mark(mark, targets.to_vec())));
            })
        };
        // What the reader does is for the conversation it shows, so this one is chosen first.
        let command = |label: SharedString, icon: Icon, action: fn() -> Box<dyn Action>| {
            let list = list.downgrade();
            PopupMenuItem::new(label).icon(ui::in_menu(icon)).action(action()).on_click(move |_, window, cx| {
                let _ = list.update(cx, |list, cx| {
                    if list.chosen != [key] {
                        list.choose(key, window, cx);
                    }
                    list.focus(window, cx);
                });
                window.defer(cx, move |window, cx| window.dispatch_action(action(), cx));
            })
        };

        // The kit would cut one this long at half the window.
        let mut menu = menu.min_w(px(230.)).max_h(window.viewport_size().height);
        if alone && !draft {
            menu = menu
                .item(ask(tr!("command.open"), AppIcon::PictureInPicture2.into(), Asking::Window))
                .separator()
                .item(command(tr!("command.reply"), AppIcon::Reply.into(), || Box::new(keys::Reply)))
                .item(command(tr!("command.reply_all"), AppIcon::ReplyAll.into(), || Box::new(keys::ReplyAll)))
                .item(command(tr!("command.forward"), AppIcon::Forward.into(), || Box::new(keys::ForwardMessage)))
                .item(command(tr!("command.redirect"), AppIcon::ArrowRightFromLine.into(), || Box::new(keys::Redirect)));
            if first.outgoing {
                menu = menu.item(command(tr!("command.send_again"), AppIcon::Send.into(), || Box::new(keys::SendAgain)));
            }
            menu = menu.separator();
        }
        menu = menu.item(
            act(if unread { tr!("list.mark_read") } else { tr!("list.mark_unread") }, if unread { AppIcon::MailOpen } else { AppIcon::Mail }.into(), Act::Read(unread))
                .action(Box::new(keys::ToggleRead)),
        );
        let (weak, lines, color) = (list.downgrade(), targets.clone(), first.color);
        menu = menu.inner(AppIcon::Flag, tr!("menu.flag"), window, cx, move |menu, _, cx| {
            let (list, lines) = (weak.clone(), lines.clone());
            flags(
                menu,
                color,
                move |color, _, cx| {
                    let _ = list.update(cx, |_, cx| cx.emit(MailListEvent::Act(Act::Flag(color), lines.to_vec())));
                },
                cx,
            )
        });
        if !draft && !trash {
            menu = menu.item(
                act(if muted { tr!("list.unmute") } else { tr!("list.mute") }, if muted { AppIcon::BellRing } else { AppIcon::BellOff }.into(), Act::Mute(!muted)).action(Box::new(keys::ToggleMute)),
            );
            let (weak, lines, set) = (list.downgrade(), targets.clone(), first.remind);
            menu = menu.inner(AppIcon::AlarmClock, tr!("remind.name"), window, cx, move |menu, _, _| {
                let (list, lines, other, whose) = (weak.clone(), lines.clone(), weak.clone(), lines.clone());
                reminders(
                    menu,
                    set,
                    move |at, _, cx| {
                        let _ = list.update(cx, |_, cx| cx.emit(MailListEvent::Act(Act::Remind(at), lines.to_vec())));
                    },
                    move |_, cx| {
                        let _ = other.update(cx, |_, cx| cx.emit(MailListEvent::Ask(Asking::Remind, whose.to_vec())));
                    },
                )
            });
            if let Some((_, why)) = first.raised {
                let (label, icon) = if why == Raise::FollowUp { (tr!("list.ignore_follow_up"), AppIcon::BellMinus.into()) } else { (tr!("list.lower"), IconName::ArrowDown.into()) };
                menu = menu.item(act(label, icon, Act::Lower));
            }
        }
        menu = menu.separator();
        if matches!(role, Some(Purpose::Trash | Purpose::Junk | Purpose::Archive | Purpose::All)) {
            let label = if role == Some(Purpose::Junk) { tr!("list.not_junk") } else { tr!("list.to_inbox") };
            menu = menu.item(act(label, IconName::Inbox.into(), Act::Inbox));
        }
        if !matches!(role, Some(Purpose::Archive | Purpose::All | Purpose::Drafts)) {
            menu = menu.item(act(tr!("command.archive"), AppIcon::Archive.into(), Act::Archive).action(Box::new(keys::Archive)));
        }
        menu = menu.item(ask(tr!("command.move"), AppIcon::FolderInput.into(), Asking::MoveTo).action(Box::new(keys::MoveTo)));
        if let Some((id, name)) = usual {
            menu = menu.item(act(tr!("list.move_to", name = name), IconName::Folder.into(), Act::Move(id)).action(Box::new(keys::MovePredicted)));
        }
        menu = menu.item(ask(tr!("command.copy"), IconName::Copy.into(), Asking::CopyTo).action(Box::new(keys::CopyTo)));
        if !matches!(role, Some(Purpose::Junk | Purpose::Drafts | Purpose::Sent)) {
            menu = menu.item(act(tr!("command.junk"), AppIcon::OctagonAlert.into(), Act::Junk).action(Box::new(keys::Junk)));
        }
        if let Some(sender) = sender.filter(|_| !draft) {
            let marks: Vec<PopupMenuItem> = vec![
                mark(if known.vip { tr!("sender.not_vip") } else { tr!("sender.vip") }, if known.vip { IconName::StarOff } else { IconName::Star }.into(), Mark::Vip(!known.vip)),
                mark(if known.blocked { tr!("sender.unblock") } else { tr!("sender.block") }, IconName::Ban.into(), Mark::Blocked(!known.blocked)),
                ask(tr!("command.add_contact"), AppIcon::UserPlus.into(), Asking::Contact),
            ];
            let category = known.category;
            let categories: Vec<PopupMenuItem> = std::iter::once(None)
                .chain(Category::ALL.into_iter().map(Some))
                .map(|choice| {
                    let label = if choice.is_none() { tr!("sender.by_itself") } else { category_name(choice).into() };
                    mark(label, Icon::empty(), Mark::Category(choice)).checked(category == choice)
                })
                .collect();
            menu = menu.separator().label(sender.display().to_string());
            for item in marks {
                menu = menu.item(item);
            }
            // The builder of a submenu may run only once here, as the menu is made anew each time it opens.
            let categories = std::cell::RefCell::new(Some(categories));
            menu = menu.inner(AppIcon::Layers, tr!("sender.category"), window, cx, move |menu, _, _| {
                let mut menu = menu.check_side(Side::Right);
                for item in categories.take().into_iter().flatten() {
                    menu = menu.item(item);
                }
                menu
            });
        }
        menu = menu.separator();
        if !draft {
            menu = menu.item(ask(tr!("command.apply_rules"), AppIcon::ListChecks.into(), Asking::Rules));
        }
        menu.item(match role {
            Some(Purpose::Trash) => act(tr!("list.delete"), AppIcon::Trash.into(), Act::Delete).action(Box::new(keys::Trash)).danger(),
            _ => act(tr!("command.trash"), AppIcon::Trash.into(), Act::Trash).action(Box::new(keys::Trash)),
        })
    }
}
