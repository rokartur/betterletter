//! What a message offers in menus: behind its own button, and under the right button of the mouse for the link, the words
//! or the person it is over, or else for the message as a whole.

use std::rc::Rc;

use betterletter_core::store::Mark;
use betterletter_core::{Account, Address, Flags, MessageId, Role as Purpose, compose};
use gpui_kit::component::button::Button;
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::{Icon, IconName};
use gpui_kit::*;

use super::answers::{Answer, SaveAs};
use super::{Entry, Reader, ReaderEvent, Text};
use crate::acts::Act;
use crate::ui::field::{DICTIONARY, is_word, look_up_item};
use crate::ui::icons::AppIcon;
use crate::ui::mail_list::Asking;
use crate::ui::mail_list::menu::{flags, reminders};
use crate::ui::{self, Submenu as _};
use crate::{files, tr};

/// More than this is nothing to search the mail for.
const SOUGHT: usize = 80;

type Run = Rc<dyn Fn(&mut Reader, &mut Window, &mut Context<Reader>)>;
/// Fills a menu, whichever way it was opened.
pub(super) type Fill = Rc<dyn Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu>;

fn item(label: SharedString, icon: impl Into<Icon>, reader: &WeakEntity<Reader>, run: Run) -> PopupMenuItem {
    let reader = reader.clone();
    PopupMenuItem::new(label).icon(ui::in_menu(icon)).on_click(move |_, window, cx| {
        let _ = reader.update(cx, |reader, cx| run(reader, window, cx));
    })
}

fn copy_item(label: SharedString, words: SharedString) -> PopupMenuItem {
    PopupMenuItem::new(label).icon(ui::in_menu(IconName::Copy)).on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(words.to_string())))
}

/// The words chosen in the window. A menu takes them with it, since the press on one of its items ends the choice.
fn chosen_words(reader: &WeakEntity<Reader>, window: &mut Window, cx: &mut App) -> SharedString {
    let Some(reader) = reader.upgrade() else { return SharedString::default() };
    let words = reader.update(cx, |reader, cx| reader.selected(window, cx));
    words.trim().to_string().into()
}

fn act(id: MessageId, act: Act) -> Run {
    Rc::new(move |reader, _, cx| {
        let alone = reader.alone(id);
        // Marked unread by hand, it must not turn read again under the pointer.
        if act == Act::Read(false)
            && let Some(entry) = reader.entry(id)
        {
            entry.seen = true;
        }
        cx.emit(ReaderEvent::Act(act, alone));
    })
}

fn ask(id: MessageId, asking: Asking) -> Run {
    Rc::new(move |reader, _, cx| {
        let alone = reader.alone(id);
        cx.emit(ReaderEvent::Ask(asking, alone));
    })
}

/// The ways to answer a message; `words` are what the user chose of it.
fn answers(menu: PopupMenu, id: MessageId, words: &SharedString, reader: &WeakEntity<Reader>) -> PopupMenu {
    let answer = |how: Answer| -> Run {
        let words = words.clone();
        Rc::new(move |reader, window, cx| {
            reader.words = words.clone();
            reader.answer_to(id, how, window, cx);
        })
    };
    menu.item(item(tr!("command.reply"), AppIcon::Reply, reader, answer(Answer::Reply))).item(item(tr!("command.reply_all"), AppIcon::ReplyAll, reader, answer(Answer::All))).item(item(
        tr!("command.forward"),
        AppIcon::Forward,
        reader,
        answer(Answer::Forward),
    ))
}

/// What a click on a person offers. A link to them may say what to write.
fn person(menu: PopupMenu, address: &Address, link: Option<&SharedString>, reader: &WeakEntity<Reader>, cx: &App) -> PopupMenu {
    let known = reader.upgrade().and_then(|reader| reader.read(cx).post.read(cx).sender(&address.email).cloned()).unwrap_or_default();
    let tell = |event: fn(Address) -> ReaderEvent| -> Run {
        let address = address.clone();
        Rc::new(move |_, _, cx| cx.emit(event(address.clone())))
    };
    let mark = |mark: Mark| -> Run {
        let address = address.clone();
        Rc::new(move |_, _, cx| cx.emit(ReaderEvent::Mark(mark, address.clone())))
    };
    let (writes, link) = (address.clone(), link.cloned());
    let write: Run = Rc::new(move |reader, window, cx| match &link {
        Some(link) => reader.follow(link, window, cx),
        None => reader.write_to(writes.clone(), window, cx),
    });
    menu.min_w(px(220.))
        .label(address.email.clone())
        .item(item(tr!("person.write"), AppIcon::SquarePen, reader, write))
        .item(copy_item(tr!("person.copy"), address.email.clone().into()))
        .item(item(tr!("person.search"), IconName::Search, reader, tell(|address| ReaderEvent::Search(address.email))))
        .separator()
        .item(item(if known.vip { tr!("sender.not_vip") } else { tr!("sender.vip") }, if known.vip { IconName::StarOff } else { IconName::Star }, reader, mark(Mark::Vip(!known.vip))))
        .item(item(if known.blocked { tr!("person.unblock") } else { tr!("person.block") }, IconName::Ban, reader, mark(Mark::Blocked(!known.blocked))))
        .item(item(tr!("person.contact"), AppIcon::UserPlus, reader, tell(ReaderEvent::Contact)))
}

/// A person as a button, with the same menu for either button of the mouse.
pub(super) fn person_button(id: impl Into<ElementId>, button: Button, address: &Address, reader: &WeakEntity<Reader>) -> AnyElement {
    let fill = {
        let (address, reader) = (address.clone(), reader.clone());
        move |menu: PopupMenu, _: &mut Window, cx: &mut Context<PopupMenu>| person(menu, &address, None, &reader, cx)
    };
    // The menu's own box around the button is as wide as the button, so the limit is on the box around both.
    div().id(id).flex().flex_none().ml(px(-4.)).overflow_hidden().child(button.dropdown_menu(fill.clone())).context_menu(fill).into_any_element()
}

/// What can be done about a link: to a person, to a telephone, or to a place on the network.
fn link_menu(menu: PopupMenu, link: &SharedString, reader: &WeakEntity<Reader>, cx: &App) -> PopupMenu {
    let follow = |link: SharedString| -> Run { Rc::new(move |reader, window, cx| reader.follow(&link, window, cx)) };
    let (scheme, rest) = link.split_once(':').unwrap_or_default();
    if scheme.eq_ignore_ascii_case("mailto")
        && let Some(address) = compose::mailto(link, &Account::default()).and_then(|draft| draft.to.into_iter().next())
    {
        return person(menu, &address, Some(link), reader, cx);
    }
    let menu = menu.min_w(px(220.));
    if scheme.eq_ignore_ascii_case("tel") {
        let number = SharedString::from(rest.to_string());
        let write: Run = {
            let number = number.clone();
            Rc::new(move |_, _, cx| files::browse(&format!("sms:{number}"), cx))
        };
        return menu
            .label(number.clone())
            .item(item(tr!("found.call"), AppIcon::Phone, reader, follow(link.clone())))
            .item(item(tr!("found.text"), AppIcon::MessageCircle, reader, write))
            .item(copy_item(tr!("menu.copy"), number));
    }
    // Who is at the other end matters more than the rest of the address, which may be very long.
    let host = url::Url::parse(link).ok().and_then(|url| url.host_str().map(str::to_string));
    let menu = host.into_iter().fold(menu, |menu, host| menu.label(host));
    menu.item(item(tr!("reader.open_link"), IconName::ExternalLink, reader, follow(link.clone()))).item(copy_item(tr!("reader.copy_link"), link.clone()))
}

/// What can be done with the words chosen in a message.
fn words_menu(menu: PopupMenu, words: SharedString, id: MessageId, reader: &WeakEntity<Reader>, window: &Window) -> PopupMenu {
    let mut menu = menu.min_w(px(220.));
    if DICTIONARY && is_word(&words) {
        menu = menu.item(look_up_item(words.clone(), window.mouse_position()));
    }
    let find: Run = {
        let words = words.clone();
        Rc::new(move |reader, window, cx| _ = reader.find_words(&words, window, cx))
    };
    menu = menu.item(copy_item(tr!("menu.copy"), words.clone())).item(item(tr!("command.find_selection"), AppIcon::TextSearch, reader, find));
    if words.len() <= SOUGHT && !words.contains('\n') {
        let sought = words.to_string();
        menu = menu.item(item(tr!("reader.search_words"), IconName::Search, reader, Rc::new(move |_, _, cx| cx.emit(ReaderEvent::Search(sought.clone())))));
    }
    answers(menu.separator(), id, &words, reader)
}

impl Reader {
    /// What the right button of the mouse offers on a message. `whole` is the menu of all of it.
    pub(super) fn pointed_menu(menu: PopupMenu, id: MessageId, whole: &Fill, reader: &WeakEntity<Reader>, window: &mut Window, cx: &mut Context<PopupMenu>) -> PopupMenu {
        let link = reader.upgrade().and_then(|reader| reader.read(cx).over.clone());
        if let Some(link) = link {
            return link_menu(menu, &link, reader, cx);
        }
        let words = chosen_words(reader, window, cx);
        if words.is_empty() { whole(menu, window, cx) } else { words_menu(menu, words, id, reader, window) }
    }

    /// Everything that can be done to one message.
    pub(super) fn message_menu(&self, entry: &Entry, cx: &mut Context<Reader>) -> Fill {
        let (reader, id) = (cx.weak_entity(), entry.message.id);
        let (unread, color, leaves) = (!entry.message.flags.has(Flags::SEEN), entry.message.flags.color(), entry.message.unsubscribe.is_some());
        let set = self.shown().and_then(|conversation| conversation.remind);
        let post = self.post.read(cx);
        let mine = post.is_me(&entry.message.from);
        let role = post.folder(entry.message.folder).and_then(|folder| folder.role);
        let (in_trash, opened) = (role == Some(Purpose::Trash), role == Some(Purpose::Opened));
        let (plain, both, all_headers) = (entry.plain, matches!(&entry.text, Text::Here(shown) if shown.both), entry.all_headers);
        let (has_files, icons) = (entry.files.iter().any(|file| !file.inline), entry.icons);
        Rc::new(move |menu, window, cx| {
            // The kit would cut it at half the window, with half of it out of sight.
            let mut menu = menu.min_w(px(240.)).max_h(ui::inside(window).height * 0.8);
            let item = |label: SharedString, icon: Icon, run: Run| item(label, icon, &reader, run);
            let answer = |how: Answer| -> Run { Rc::new(move |reader, window, cx| reader.answer_to(id, how, window, cx)) };
            menu = answers(menu, id, &chosen_words(&reader, window, cx), &reader).item(item(tr!("command.forward_file"), AppIcon::Paperclip.into(), answer(Answer::File))).item(item(
                tr!("command.redirect"),
                AppIcon::ArrowRightFromLine.into(),
                answer(Answer::Redirect),
            ));
            if mine {
                menu = menu.item(item(tr!("command.send_again"), AppIcon::Send.into(), answer(Answer::Again)));
            }
            menu = menu.separator();
            // What was only opened from a file has no mailbox to be flagged or thrown away in.
            if !opened {
                menu = menu.item(item(if unread { tr!("list.mark_read") } else { tr!("list.mark_unread") }, if unread { AppIcon::MailOpen } else { AppIcon::Mail }.into(), act(id, Act::Read(unread))));
                let whose = reader.clone();
                menu = menu.inner(AppIcon::Flag, tr!("menu.flag"), window, cx, move |menu, _, cx| {
                    let reader = whose.clone();
                    flags(menu, color, move |color, _, cx| drop(reader.update(cx, |reader, cx| cx.emit(ReaderEvent::Act(Act::Flag(color), reader.alone(id))))), cx)
                });
                let whose = reader.clone();
                menu = menu.inner(AppIcon::AlarmClock, tr!("remind.name"), window, cx, move |menu, _, _| {
                    let (reader, other) = (whose.clone(), whose.clone());
                    reminders(
                        menu,
                        set,
                        move |at, _, cx| drop(reader.update(cx, |reader, cx| cx.emit(ReaderEvent::Act(Act::Remind(at), reader.alone(id))))),
                        move |_, cx| drop(other.update(cx, |reader, cx| cx.emit(ReaderEvent::Ask(Asking::Remind, reader.alone(id))))),
                    )
                });
            }
            menu =
                menu.item(item(tr!("command.move"), AppIcon::FolderInput.into(), ask(id, Asking::MoveTo))).item(item(tr!("command.copy"), IconName::Copy.into(), ask(id, Asking::CopyTo))).separator();
            if both {
                menu = menu.item(item(if plain { tr!("reader.as_page") } else { tr!("reader.as_text") }, IconName::FileText.into(), Rc::new(move |reader, _, cx| reader.toggle_plain(id, cx))));
            }
            menu = menu
                .item(item(tr!("command.original"), AppIcon::AppWindow.into(), Rc::new(move |reader, _, cx| reader.original_of(id, cx))))
                .item(item(if all_headers { tr!("reader.fewer_headers") } else { tr!("command.headers") }, IconName::Info.into(), Rc::new(move |reader, _, cx| reader.toggle_headers(id, cx))))
                .item(item(tr!("command.source"), AppIcon::Code.into(), Rc::new(move |reader, _, cx| reader.source_of(id, cx))));
            let whose = reader.clone();
            menu = menu.inner(AppIcon::Download, tr!("reader.save_message"), window, cx, move |mut menu, _, _| {
                for kind in SaveAs::here() {
                    let reader = whose.clone();
                    menu = menu.item(PopupMenuItem::new(kind.name()).on_click(move |_, window, cx| drop(reader.update(cx, |reader, cx| reader.save_message_as(id, kind, window, cx)))));
                }
                menu
            });
            if has_files {
                menu = menu.separator().item(item(tr!("command.save_files"), AppIcon::FileDown.into(), Rc::new(move |reader, window, cx| reader.save_all(id, window, cx)))).item(item(
                    if icons { tr!("reader.in_place") } else { tr!("reader.as_icons") },
                    AppIcon::Image.into(),
                    Rc::new(move |reader, _, cx| reader.toggle_icons(id, cx)),
                ));
                if !opened {
                    menu = menu.item(item(tr!("command.remove_files"), AppIcon::Eraser.into(), Rc::new(move |reader, window, cx| reader.remove_files_of(id, window, cx))));
                }
            }
            if leaves {
                menu = menu.separator().item(item(tr!("reader.unsubscribe_more"), AppIcon::MailX.into(), Rc::new(move |reader, window, cx| reader.unsubscribe(id, window, cx))));
            }
            if opened {
                return menu;
            }
            menu.separator().item(if in_trash {
                item(tr!("list.delete"), AppIcon::Trash.into(), act(id, Act::Delete)).danger()
            } else {
                item(tr!("command.trash"), AppIcon::Trash.into(), act(id, Act::Trash))
            })
        })
    }

    /// What can be done to a draft among the messages.
    pub(super) fn draft_menu(menu: PopupMenu, id: MessageId, reader: &WeakEntity<Reader>) -> PopupMenu {
        menu.min_w(px(200.)).item(item(tr!("reader.continue_draft"), AppIcon::Pencil, reader, Rc::new(move |reader, window, cx| reader.edit(id, window, cx)))).separator().item(item(
            tr!("command.trash"),
            AppIcon::Trash,
            reader,
            act(id, Act::Trash),
        ))
    }
}
