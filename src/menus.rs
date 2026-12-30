//! The menu bar. macOS shows it at the top of the screen; elsewhere it is behind a button over the sidebar.

use betterletter_core::{Color, Sort};
use gpui_kit::component::input;
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::{App, Context, FocusHandle, Global, Menu, MenuItem, OsAction, OwnedMenuItem, SystemMenuType, Window};

use crate::keys::*;
use crate::post::Post;
use crate::settings::{Column, Layout, Settings};
use crate::ui::mail_list::column_name;
use crate::{here_or, tr};

/// What the menus mark of the window in front.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Shown {
    pub sort: Sort,
    pub ascending: bool,
    pub filtered: bool,
}

impl Global for Shown {}

/// What of the settings the menus mark, and the language they are in.
fn marks(cx: &App) -> (String, Shown, Layout, Vec<Column>, [bool; 4]) {
    let settings = cx.global::<Settings>();
    let names = rust_i18n::locale().to_string() + &format!("{:?}", settings.flag_names);
    (names, *cx.global::<Shown>(), settings.layout, settings.columns.clone(), [settings.sidebar, settings.categories, settings.conversations, settings.compact])
}

/// Sets the menus, and again whenever something they show changes.
pub fn install(cx: &mut App) {
    cx.set_global(Shown::default());
    cx.set_menus(menus(cx));
    let known = std::rc::Rc::new(std::cell::RefCell::new(marks(cx)));
    let again = move |cx: &mut App| {
        let now = marks(cx);
        if known.replace(now.clone()) != now {
            cx.set_menus(menus(cx));
        }
    };
    cx.observe_global::<Settings>(again.clone()).detach();
    cx.observe_global::<Shown>(again).detach();
}

/// Builds the menus anew: they show the keys their commands have when they are made.
pub fn renew(cx: &mut App) {
    cx.set_menus(menus(cx));
}

pub fn sort_name(sort: Sort) -> gpui_kit::SharedString {
    match sort {
        Sort::Date => tr!("sort.date"),
        Sort::From => tr!("sort.from"),
        Sort::To => tr!("sort.to"),
        Sort::Subject => tr!("sort.subject"),
        Sort::Size => tr!("sort.size"),
        Sort::Flag => tr!("sort.flag"),
        Sort::Unread => tr!("sort.unread"),
        Sort::Attachments => tr!("sort.attachments"),
        Sort::Mailbox => tr!("sort.mailbox"),
        Sort::Account => tr!("sort.account"),
        Sort::Priority => tr!("sort.priority"),
    }
}

fn menus(cx: &App) -> Vec<Menu> {
    let settings = cx.global::<Settings>();
    let shown = *cx.global::<Shown>();
    let sorts = Sort::ALL.into_iter().map(|sort| MenuItem::action(sort_name(sort), SortBy(sort)).checked(sort == shown.sort));
    let order = [MenuItem::separator(), MenuItem::action(tr!("sort.up"), SortUp).checked(shown.ascending), MenuItem::action(tr!("sort.down"), SortDown).checked(!shown.ascending)];
    let sorting = Menu::new(tr!("sort.name")).items(sorts.chain(order));
    let columns = Column::ALL.into_iter().map(|column| MenuItem::action(column_name(column), ToggleColumn(column)).checked(settings.columns.contains(&column)));
    let columns = Menu::new(tr!("columns.name")).items(columns.chain([MenuItem::separator(), MenuItem::action(tr!("columns.usual"), UsualColumns)]));
    let flags = Menu::new(tr!("menu.flag")).items(
        [MenuItem::action(tr!("command.flag"), ToggleFlag), MenuItem::separator()]
            .into_iter()
            .chain(Color::ALL.into_iter().map(|color| MenuItem::action(settings.flag_name(color), SetFlag(Some(color)))))
            .chain([MenuItem::separator(), MenuItem::action(tr!("list.unflag"), SetFlag(None))]),
    );
    here(vec![
        Menu::new("BetterLetter").items([
            MenuItem::action(tr!("menu.about"), About),
            MenuItem::action(tr!("command.updates"), CheckForUpdates),
            MenuItem::separator(),
            MenuItem::action(tr!("command.settings"), OpenSettings),
            MenuItem::action(tr!("command.add_account"), AddAccount),
            MenuItem::separator(),
            MenuItem::os_submenu(tr!("menu.services"), SystemMenuType::Services),
            MenuItem::separator(),
            MenuItem::action(tr!("menu.hide"), HideApp),
            MenuItem::action(tr!("menu.hide_others"), HideOthers),
            MenuItem::action(tr!("menu.show_all"), ShowAll),
            MenuItem::separator(),
            MenuItem::action(tr!("command.quit"), Quit),
        ]),
        Menu::new(tr!("menu.file")).items([
            MenuItem::action(tr!("command.new_message"), NewMessage),
            MenuItem::action(tr!("command.new_window"), NewWindow),
            MenuItem::action(tr!("command.new_tab"), NewTab),
            MenuItem::separator(),
            MenuItem::action(tr!("command.open"), OpenInWindow),
            MenuItem::action(tr!("command.close"), CloseWindow),
            MenuItem::action(tr!("command.close_all"), CloseAllWindows),
            MenuItem::separator(),
            MenuItem::action(tr!("command.attach"), AttachFiles),
            MenuItem::action(tr!("command.quick_look"), QuickLook),
            MenuItem::action(tr!("command.save_files"), SaveFiles),
            MenuItem::separator(),
            MenuItem::action(tr!("command.import"), ImportMail),
            MenuItem::separator(),
            MenuItem::action(tr!("command.save_message"), SaveMessage),
            MenuItem::action(tr!("command.export_pdf"), ExportPdf),
            MenuItem::action(tr!("command.share"), ShareConversation),
            MenuItem::action(tr!("command.print"), PrintConversation),
        ]),
        Menu::new(tr!("menu.edit")).items([
            MenuItem::os_action(tr!("command.undo"), input::Undo, OsAction::Undo),
            MenuItem::os_action(tr!("menu.redo"), input::Redo, OsAction::Redo),
            MenuItem::separator(),
            MenuItem::os_action(tr!("menu.cut"), input::Cut, OsAction::Cut),
            MenuItem::os_action(tr!("menu.copy"), input::Copy, OsAction::Copy),
            MenuItem::os_action(tr!("menu.paste"), input::Paste, OsAction::Paste),
            MenuItem::action(tr!("command.paste_bare"), PasteBare),
            MenuItem::action(tr!("command.paste_quoted"), PasteQuoted),
            MenuItem::os_action(tr!("menu.select_all"), input::SelectAll, OsAction::SelectAll),
            MenuItem::separator(),
            MenuItem::action(tr!("command.append"), AppendMessages),
            MenuItem::action(tr!("command.link"), MarkLink),
            MenuItem::action(tr!("command.emoji"), InsertEmoji),
            MenuItem::separator(),
            MenuItem::submenu(Menu::new(tr!("menu.find")).items([
                MenuItem::action(tr!("command.search"), Search),
                MenuItem::separator(),
                MenuItem::action(tr!("command.find"), FindInMessage),
                MenuItem::action(tr!("command.find_next"), FindNext),
                MenuItem::action(tr!("command.find_previous"), FindPrevious),
                MenuItem::action(tr!("command.find_selection"), FindSelection),
            ])),
        ]),
        Menu::new(tr!("menu.view")).items([
            MenuItem::submenu(sorting),
            MenuItem::action(tr!("command.filter"), ToggleFilter).checked(shown.filtered),
            MenuItem::action(tr!("command.conversations"), ToggleConversations).checked(settings.conversations),
            MenuItem::action(tr!("command.unfold_all"), UnfoldAll),
            MenuItem::action(tr!("command.fold_all"), FoldAll),
            MenuItem::action(tr!("command.categories"), ToggleCategories).checked(settings.categories),
            MenuItem::separator(),
            MenuItem::action(tr!("command.layout_side"), LayoutSide).checked(settings.layout == Layout::Side),
            MenuItem::action(tr!("command.layout_below"), LayoutBelow).checked(settings.layout == Layout::Below),
            MenuItem::action(tr!("command.layout_hidden"), LayoutHidden).checked(settings.layout == Layout::Hidden),
            MenuItem::separator(),
            MenuItem::action(tr!("command.compact"), ToggleCompact).checked(settings.compact),
            MenuItem::submenu(columns),
            MenuItem::separator(),
            MenuItem::action(tr!("command.expand_all"), ExpandAll),
            MenuItem::action(tr!("command.collapse_all"), CollapseAll),
            MenuItem::action(tr!("command.next_message"), NextMessage),
            MenuItem::action(tr!("command.previous_message"), PreviousMessage),
            MenuItem::action(tr!("command.pictures"), ShowPictures),
            MenuItem::action(tr!("command.headers"), ShowHeaders),
            MenuItem::action(tr!("command.original"), ShowOriginal),
            MenuItem::action(tr!("command.source"), ShowSource),
            MenuItem::separator(),
            MenuItem::action(tr!("command.cc"), ToggleCc),
            MenuItem::action(tr!("command.bcc"), ToggleBcc),
            MenuItem::action(tr!("command.reply_to"), ToggleReplyTo),
            MenuItem::action(tr!("command.sign"), ToggleSign),
            MenuItem::action(tr!("command.encrypt"), ToggleEncrypt),
            MenuItem::separator(),
            MenuItem::action(tr!("command.zoom_in"), ZoomIn),
            MenuItem::action(tr!("command.zoom_out"), ZoomOut),
            MenuItem::action(tr!("command.zoom_reset"), ZoomReset),
            MenuItem::separator(),
            MenuItem::action(tr!("command.sidebar"), ToggleSidebar).checked(settings.sidebar),
            MenuItem::action(tr!("menu.full_screen"), FullScreen),
        ]),
        Menu::new(tr!("menu.mailbox")).items([
            MenuItem::action(tr!("command.check_mail"), CheckMail),
            MenuItem::action(tr!("menu.offline"), ToggleOffline).checked(Post::try_of(cx).is_some_and(|post| post.read(cx).is_offline())),
            MenuItem::action(tr!("command.read_all"), ReadAll),
            MenuItem::separator(),
            MenuItem::action(tr!("command.erase_trash"), EraseTrash),
            MenuItem::action(tr!("command.erase_junk"), EraseJunk),
            MenuItem::separator(),
            MenuItem::action(tr!("command.new_mailbox"), NewMailbox),
            MenuItem::action(tr!("command.new_smart"), NewSmartMailbox),
            MenuItem::action(tr!("command.favourite"), ToggleFavourite),
            MenuItem::action(tr!("command.export"), ExportMailbox),
            MenuItem::action(tr!("command.rebuild"), Rebuild),
            MenuItem::separator(),
            MenuItem::action(tr!("command.go_to_mailbox"), GoToMailbox),
            MenuItem::submenu(Menu::new(tr!("menu.go")).items([
                MenuItem::action(tr!("command.inbox"), ShowInbox),
                MenuItem::action(tr!("command.vips"), ShowVips),
                MenuItem::action(tr!("command.flagged"), ShowFlagged),
                MenuItem::action(tr!("command.drafts"), ShowDrafts),
                MenuItem::action(tr!("command.sent"), ShowSent),
                MenuItem::action(tr!("command.archive_folder"), ShowArchive),
                MenuItem::action(tr!("command.junk_folder"), ShowJunk),
                MenuItem::action(tr!("command.trash_folder"), ShowTrash),
                MenuItem::action(tr!("command.everything"), ShowEverything),
                MenuItem::separator(),
                MenuItem::action(tr!("command.reminders"), ShowReminders),
                MenuItem::action(tr!("command.outbox"), ShowOutbox),
            ])),
        ]),
        Menu::new(tr!("menu.message")).items([
            MenuItem::action(tr!("command.send"), Send),
            MenuItem::action(tr!("command.send_later"), SendLater),
            MenuItem::action(tr!("command.pop_out"), PopOut),
            MenuItem::action(tr!("command.discard"), DiscardDraft),
            MenuItem::separator(),
            MenuItem::action(tr!("command.reply"), Reply),
            MenuItem::action(tr!("command.reply_all"), ReplyAll),
            MenuItem::action(tr!("command.forward"), ForwardMessage),
            MenuItem::action(tr!("command.forward_file"), ForwardAsFile),
            MenuItem::action(tr!("command.redirect"), Redirect),
            MenuItem::action(tr!("command.send_again"), SendAgain),
            MenuItem::separator(),
            MenuItem::action(tr!("command.read"), ToggleRead),
            MenuItem::submenu(flags),
            MenuItem::action(tr!("command.mute"), ToggleMute),
            MenuItem::action(tr!("command.remind"), RemindMe),
            MenuItem::separator(),
            MenuItem::action(tr!("command.archive"), Archive),
            MenuItem::action(tr!("command.trash"), Trash),
            MenuItem::action(tr!("command.junk"), Junk),
            MenuItem::action(tr!("command.move"), MoveTo),
            MenuItem::action(tr!("command.copy"), CopyTo),
            MenuItem::action(tr!("command.move_predicted"), MovePredicted),
            MenuItem::separator(),
            MenuItem::action(tr!("command.vip"), ToggleVip),
            MenuItem::action(tr!("command.block"), ToggleBlocked),
            MenuItem::action(tr!("command.add_contact"), AddToContacts),
            MenuItem::separator(),
            MenuItem::action(tr!("command.apply_rules"), ApplyRules),
            MenuItem::action(tr!("command.remove_files"), RemoveFiles),
        ]),
        Menu::new(tr!("menu.format")).items([
            MenuItem::action(tr!("command.bold"), MarkBold),
            MenuItem::action(tr!("command.italic"), MarkItalic),
            MenuItem::action(tr!("command.underline"), MarkUnderline),
            MenuItem::separator(),
            MenuItem::action(tr!("command.list"), MarkList),
            MenuItem::action(tr!("command.numbers"), MarkNumbers),
            MenuItem::action(tr!("command.quote_more"), QuoteMore),
            MenuItem::action(tr!("command.quote_less"), QuoteLess),
            MenuItem::separator(),
            MenuItem::action(tr!("command.plain"), TogglePlain),
            MenuItem::action(tr!("command.preview"), TogglePreview),
        ]),
        Menu::new(tr!("menu.window")).items([
            MenuItem::action(tr!(here_or("menu.minimize", "menu.minimize_here")), MinimizeWindow),
            MenuItem::action(tr!("menu.zoom"), ZoomWindow),
            MenuItem::separator(),
            MenuItem::action(tr!("command.main_window"), ShowMain),
            MenuItem::action(tr!("command.activity"), ShowActivity),
            MenuItem::action(tr!("command.connection"), CheckConnection),
        ]),
        Menu::new(tr!("menu.help")).items([
            MenuItem::action(tr!("command.palette"), CommandPalette),
            MenuItem::action(tr!("command.shortcuts"), ShowShortcuts),
            MenuItem::separator(),
            MenuItem::action(tr!("command.report"), ReportProblem),
        ]),
    ])
}

/// What only a Mac can do has no place elsewhere, nor has a second line where it stood.
fn here(mut menus: Vec<Menu>) -> Vec<Menu> {
    if cfg!(target_os = "macos") {
        return menus;
    }
    for menu in &mut menus {
        let mut line = true;
        menu.items.retain(|item| match item {
            MenuItem::Separator => !std::mem::replace(&mut line, true),
            MenuItem::SystemMenu(_) => false,
            MenuItem::Action { action, .. } => {
                let stays = is_here(&**action);
                line &= !stays;
                stays
            }
            MenuItem::Submenu(_) => {
                line = false;
                true
            }
        });
    }
    menus
}

/// The menu bar as one menu, for a button. Its commands go to what had the keyboard `before` the button was pressed.
pub fn all(menu: PopupMenu, before: &FocusHandle, window: &mut Window, cx: &mut Context<PopupMenu>) -> PopupMenu {
    let menus = cx.get_menus().unwrap_or_default();
    fill(menu.action_context(before.clone()), before, &menus.into_iter().map(OwnedMenuItem::Submenu).collect::<Vec<_>>(), window, cx)
}

fn fill(menu: PopupMenu, before: &FocusHandle, items: &[OwnedMenuItem], window: &mut Window, cx: &mut Context<PopupMenu>) -> PopupMenu {
    items.iter().fold(menu.max_h(crate::ui::inside(window).height), |menu, item| match item {
        OwnedMenuItem::Separator => menu.separator(),
        OwnedMenuItem::SystemMenu(_) => menu,
        OwnedMenuItem::Submenu(inside) => {
            let (items, before) = (inside.items.clone(), before.clone());
            menu.submenu(inside.name.clone(), window, cx, move |menu, window, cx| fill(menu.action_context(before.clone()), &before, &items, window, cx))
        }
        OwnedMenuItem::Action { name, action, checked, disabled, .. } => {
            let off = *disabled || !window.is_action_available_in(&**action, before, cx);
            menu.item(PopupMenuItem::new(name.clone()).action(action.boxed_clone()).checked(*checked).disabled(off))
        }
    })
}

#[cfg(target_os = "macos")]
pub fn about(_: &mut App) {
    let main = objc2_foundation::MainThreadMarker::new().expect("gpui runs on the main thread");
    objc2_app_kit::NSApplication::sharedApplication(main).orderFrontStandardAboutPanel(None);
}

#[cfg(not(target_os = "macos"))]
pub fn about(cx: &mut App) {
    use gpui_kit::component::WindowExt as _;
    // The command may have come from that very window, which is in use until it is done with.
    cx.defer(|cx| {
        crate::windows::with_main(cx, |_, window, cx| {
            window.open_alert_dialog(cx, |alert, _, cx| crate::ui::alert(alert, &tr!("app.name"), cx).description(tr!("menu.version", version = crate::update::CURRENT)));
        });
    });
}
