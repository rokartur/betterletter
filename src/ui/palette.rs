//! The panel over the window to type into, from the Agent app: the commands, the mailboxes to go to, those to move or
//! copy mail to, and the times to be reminded at.

use betterletter_core::store::fold;
use betterletter_core::{Conversation, Folder, FolderId, Place, Role as Purpose};
use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::command::{Command, CommandGroup, CommandItem, CommandState};
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit::*;

use crate::acts::Act;
use crate::keys::{COMMANDS, Group, ShowArchive, ShowDrafts, ShowEverything, ShowFlagged, ShowInbox, ShowJunk, ShowOutbox, ShowReminders, ShowSent, ShowTrash, ShowVips, mark};
use crate::post::{Post, account_name, folder_name};
use crate::settings::Settings;
use crate::ui::icons::AppIcon;
use crate::ui::sidebar::{icon_of, spot};
use crate::ui::{self, flag_color};
use crate::{dates, tr};

pub enum PaletteEvent {
    Closed,
    Run(Box<dyn Action>),
    Go(Place),
    Act(Act, Vec<Conversation>),
    /// The reminder is to come at a time that is not on offer.
    OtherTime(Vec<Conversation>),
    Search(String),
}

enum Choice {
    Run(Box<dyn Action>),
    Go(Place),
    Act(Act),
    OtherTime,
    Search,
}

struct Line {
    icon: Icon,
    name: SharedString,
    /// Where it is, or what else there is to know of it.
    detail: SharedString,
    key: Option<Kbd>,
    choice: Choice,
}

struct Section {
    title: SharedString,
    lines: Vec<Line>,
}

pub struct Palette {
    id: &'static str,
    state: Entity<CommandState>,
    placeholder: SharedString,
    sections: Vec<Section>,
    /// The lines that fit what was typed, the best first: a section and its lines.
    shown: Vec<(usize, Vec<usize>)>,
    /// What it is for, when it is for mail.
    conversations: Vec<Conversation>,
    /// The words can be looked for in the mail too.
    searches: bool,
    /// What had the keyboard before, and gets it back.
    before: Option<FocusHandle>,
}

impl EventEmitter<PaletteEvent> for Palette {}

/// A place and the command that shows it.
type Way = (Place, fn() -> Box<dyn Action>);

/// The places with a command of their own: their lines show its key, and the command needs no second line.
const WAYS: [Way; 10] = [
    (Place::Role(Purpose::Inbox), || Box::new(ShowInbox)),
    (Place::Vip(None), || Box::new(ShowVips)),
    (Place::Flagged(None), || Box::new(ShowFlagged)),
    (Place::Reminders, || Box::new(ShowReminders)),
    (Place::Role(Purpose::Drafts), || Box::new(ShowDrafts)),
    (Place::Role(Purpose::Sent), || Box::new(ShowSent)),
    (Place::Role(Purpose::Archive), || Box::new(ShowArchive)),
    (Place::Role(Purpose::All), || Box::new(ShowEverything)),
    (Place::Role(Purpose::Junk), || Box::new(ShowJunk)),
    (Place::Role(Purpose::Trash), || Box::new(ShowTrash)),
];

/// The place as a line of the panel.
fn to_place(place: Place, detail: SharedString, post: &Post, cx: &App) -> Line {
    let spot = spot(place, post, cx);
    let icon = match spot.tint {
        Some(color) => spot.icon.text_color(flag_color(color, cx)),
        None => spot.icon,
    };
    Line { icon, name: spot.name, detail, key: None, choice: Choice::Go(spot.place) }
}

/// Where a folder is: its account and the folders around it.
fn path_of(folder: &Folder, post: &Post) -> SharedString {
    let account = post.account(folder.account).map(account_name).unwrap_or_default();
    let mut around = post.around(folder);
    // With one account its name says nothing.
    if post.known.len() > 1 {
        around.insert(0, account);
    }
    around.join(" / ").into()
}

/// Every place there is, the usual ones first.
fn places(window: &Window, cx: &App) -> Vec<Section> {
    let post = Post::of(cx);
    let post = post.read(cx);
    let line = |place: Place| to_place(place, SharedString::default(), post, cx);
    let usual: Vec<Place> = WAYS
        .iter()
        .map(|(place, _)| place.clone())
        .filter(|place| !matches!(place, Place::Role(role) if *role != Purpose::Inbox && !post.folders.iter().any(|folder| folder.role == Some(*role))))
        .collect();
    let favourites = cx.global::<Settings>().favourites.iter().filter(|place| post.has(place) && !usual.contains(place)).cloned().map(line).collect();
    let smarts = post.smarts.iter().map(|smart| line(Place::Smart(smart.id))).collect();
    let folders = post
        .folders
        .iter()
        // With one account the usual ones are its own.
        .filter(|folder| folder.selectable && folder.role != Some(Purpose::View) && (post.known.len() > 1 || folder.role.is_none()))
        .map(|folder| to_place(Place::Folder(folder.id), path_of(folder, post), post, cx))
        .collect();
    let key = |place: &Place| WAYS.iter().find(|(own, _)| own == place).and_then(|(_, action)| Kbd::binding_for_action(&*action(), None, window));
    let mut usual: Vec<Line> = usual.into_iter().map(|place| Line { key: key(&place), ..line(place) }).collect();
    usual.push(Line {
        icon: AppIcon::MailClock.into(),
        name: tr!("place.outbox"),
        detail: SharedString::default(),
        key: Kbd::binding_for_action(&ShowOutbox, None, window),
        choice: Choice::Run(Box::new(ShowOutbox)),
    });
    let mut sections = vec![
        Section { title: tr!("palette.mailboxes"), lines: usual },
        Section { title: tr!("sidebar.favourites"), lines: favourites },
        Section { title: tr!("sidebar.smart"), lines: smarts },
        Section { title: tr!("sidebar.folders"), lines: folders },
    ];
    sections.retain(|section| !section.lines.is_empty());
    sections
}

/// How far a line is from the words typed, or nothing when one of them is not in it at all. A word fits best at the start
/// of the name, then at the start of any word, then anywhere, and in the name rather than in what stands beside it.
fn distance(name: &str, detail: &str, words: &[&str]) -> Option<usize> {
    let find = |text: &str, word: &str| {
        let far = text.match_indices(word).map(|(at, _)| if at == 0 { 0 } else { 1 + usize::from(text[..at].ends_with(char::is_alphanumeric)) }).min()?;
        // A single letter is inside of nearly everything.
        (far < 2 || word.chars().nth(1).is_some()).then_some(far)
    };
    words.iter().map(|word| find(name, word).or_else(|| Some(find(detail, word)? + 3))).sum()
}

/// The lines that fit a query, the best first, in the sections they are in.
fn fitting(sections: &[Section], query: &str) -> Vec<(usize, Vec<usize>)> {
    let query = fold(query);
    let words: Vec<&str> = query.split_whitespace().collect();
    let mut found: Vec<(usize, usize, Vec<usize>)> = sections
        .iter()
        .enumerate()
        .filter_map(|(at, section)| {
            let mut lines: Vec<(usize, usize)> = section.lines.iter().enumerate().filter_map(|(row, line)| Some((distance(&fold(&line.name), &fold(&line.detail), &words)?, row))).collect();
            lines.sort();
            Some((lines.first()?.0, at, lines.into_iter().map(|(_, row)| row).collect()))
        })
        .collect();
    found.sort();
    found.into_iter().map(|(_, at, lines)| (at, lines)).collect()
}

impl Palette {
    fn new(id: &'static str, placeholder: SharedString, sections: Vec<Section>, window: &mut Window, cx: &mut Context<Palette>) -> Palette {
        let state = cx.new(|cx| CommandState::new(window, cx));
        Palette { id, state, placeholder, shown: fitting(&sections, ""), sections, conversations: Vec::new(), searches: false, before: window.focused(cx) }
    }

    /// What can be done now, then where to go.
    pub fn commands(window: &mut Window, cx: &mut Context<Palette>) -> Palette {
        let goes = |action: &dyn Action| WAYS.iter().any(|(_, way)| way().name() == action.name()) || action.name() == ShowOutbox.name();
        let lines = |group: Group| -> Vec<Line> {
            COMMANDS
                .iter()
                .filter(|command| command.group == group && command.title != "command.palette")
                .map(|command| (command, (command.action)()))
                .filter(|(_, action)| !goes(&**action) && window.is_action_available(&**action, cx))
                .map(|(command, action)| Line {
                    icon: icon(command.title).unwrap_or_default(),
                    name: command.name().into(),
                    detail: SharedString::default(),
                    key: mark(command, window),
                    choice: Choice::Run(action),
                })
                .collect()
        };
        // What there is to do with the mail at hand comes before the rest.
        let mut sections: Vec<Section> =
            [Group::Messages, Group::Reading, Group::Writing, Group::General, Group::View].into_iter().map(|group| Section { title: group.name().into(), lines: lines(group) }).collect();
        // The mailboxes and what can be done to them are one thing.
        let mut places = places(window, cx);
        places[0].lines.extend(lines(Group::Mailboxes));
        sections.extend(places);
        sections.retain(|section| !section.lines.is_empty());
        Palette { searches: true, ..Palette::new("command-palette", tr!("palette.commands"), sections, window, cx) }
    }

    pub fn mailboxes(window: &mut Window, cx: &mut Context<Palette>) -> Palette {
        let sections = places(window, cx);
        Palette::new("mailbox-palette", tr!("palette.go"), sections, window, cx)
    }

    /// The mailboxes these conversations can go to: where such mail went before, then those of their account.
    pub fn folders(conversations: Vec<Conversation>, copy: bool, window: &mut Window, cx: &mut Context<Palette>) -> Palette {
        let post = Post::of(cx);
        let post = post.read(cx);
        let act = |folder: FolderId| if copy { Act::Copy(folder) } else { Act::Move(folder) };
        let account = conversations.first().map(|conversation| conversation.account);
        let message = conversations.first().and_then(|conversation| conversation.messages.last().copied());
        let here = message.filter(|_| conversations.len() == 1).and_then(|message| post.folder_of_message(message)).map(|folder| folder.id);
        let usual = message.and_then(|message| post.engine.store().usual_folder(message).ok().flatten()).filter(|folder| Some(*folder) != here);
        let line = |folder: &Folder| Line { icon: icon_of(folder.role), name: folder_name(folder).into(), detail: path_of(folder, post), key: None, choice: Choice::Act(act(folder.id)) };
        let fits = |folder: &&Folder| folder.selectable && !matches!(folder.role, Some(Purpose::Drafts | Purpose::View)) && Some(folder.id) != here;
        let own = post.folders.iter().filter(fits).filter(|folder| Some(folder.account) == account).map(line).collect();
        let others = post.folders.iter().filter(fits).filter(|folder| Some(folder.account) != account).map(line).collect();
        let usual = usual.and_then(|id| post.folder(id)).map(line).into_iter().collect();
        let name = account.and_then(|account| post.account(account)).map(account_name).unwrap_or_default();
        let mut sections = vec![Section { title: tr!("palette.usual"), lines: usual }, Section { title: name.into(), lines: own }, Section { title: tr!("palette.other_accounts"), lines: others }];
        sections.retain(|section| !section.lines.is_empty());
        let palette = Palette::new("folder-palette", if copy { tr!("palette.copy") } else { tr!("palette.move") }, sections, window, cx);
        Palette { conversations, ..palette }
    }

    /// When to be reminded of these conversations.
    pub fn times(conversations: Vec<Conversation>, window: &mut Window, cx: &mut Context<Palette>) -> Palette {
        let now = dates::now();
        let mut lines: Vec<Line> = dates::remind(&now)
            .into_iter()
            .map(|(name, at)| Line { icon: AppIcon::AlarmClock.into(), name: tr!(name), detail: dates::long(at, &now).into(), key: None, choice: Choice::Act(Act::Remind(Some(at))) })
            .collect();
        lines.push(Line { icon: AppIcon::CalendarClock.into(), name: tr!("later.other"), detail: SharedString::default(), key: None, choice: Choice::OtherTime });
        if conversations.iter().any(|conversation| conversation.remind.is_some()) {
            lines.push(Line { icon: AppIcon::AlarmClockOff.into(), name: tr!("remind.forget"), detail: SharedString::default(), key: None, choice: Choice::Act(Act::Remind(None)) });
        }
        let palette = Palette::new("time-palette", tr!("palette.remind"), vec![Section { title: tr!("remind.name"), lines }], window, cx);
        Palette { conversations, ..palette }
    }

    /// Which panel it is.
    pub fn id(&self) -> &'static str {
        self.id
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        self.state.update(cx, |state, cx| state.focus(window, cx));
    }

    /// What had the keyboard before the panel took it.
    pub fn before(&self) -> Option<&FocusHandle> {
        self.before.as_ref()
    }

    fn choose(&mut self, section: usize, row: usize, cx: &mut Context<Palette>) {
        let query = self.state.read(cx).query(cx).trim().to_string();
        let line = self.shown.get(section).and_then(|(section, lines)| self.sections[*section].lines.get(*lines.get(row)?));
        let event = match line.map(|line| &line.choice) {
            Some(Choice::Run(action)) => PaletteEvent::Run(action.boxed_clone()),
            Some(Choice::Go(place)) => PaletteEvent::Go(place.clone()),
            Some(Choice::Act(act)) => PaletteEvent::Act(*act, std::mem::take(&mut self.conversations)),
            Some(Choice::OtherTime) => PaletteEvent::OtherTime(std::mem::take(&mut self.conversations)),
            // The line after all sections looks for what was typed.
            Some(Choice::Search) | None => PaletteEvent::Search(query),
        };
        cx.emit(event);
    }
}

/// The icon of a command, the same one it has elsewhere in the app.
fn icon(title: &str) -> Option<Icon> {
    let icon: Icon = match title {
        "command.new_message" => AppIcon::SquarePen.into(),
        "command.settings" => IconName::Settings.into(),
        "command.add_account" => AppIcon::MailPlus.into(),
        "command.shortcuts" => AppIcon::Keyboard.into(),
        "command.new_window" => AppIcon::AppWindow.into(),
        "command.new_tab" => IconName::Plus.into(),
        "command.main_window" => IconName::Inbox.into(),
        "command.activity" => AppIcon::Activity.into(),
        "command.connection" => AppIcon::Stethoscope.into(),
        "command.updates" => AppIcon::CircleArrowUp.into(),
        "command.report" => AppIcon::Bug.into(),
        "command.sidebar" => IconName::PanelLeft.into(),
        "command.layout_side" => IconName::PanelRight.into(),
        "command.layout_below" => IconName::PanelBottom.into(),
        "command.layout_hidden" => AppIcon::AppWindow.into(),
        "command.compact" => AppIcon::Table2.into(),
        "command.conversations" => AppIcon::MessagesSquare.into(),
        "command.filter" => AppIcon::ListFilter.into(),
        "command.categories" => AppIcon::Layers.into(),
        "command.go_to_mailbox" => IconName::ArrowRight.into(),
        "command.search" => IconName::Search.into(),
        "command.find" | "command.find_selection" => AppIcon::TextSearch.into(),
        "command.find_next" => IconName::ChevronDown.into(),
        "command.find_previous" => IconName::ChevronUp.into(),
        "command.inbox" => IconName::Inbox.into(),
        "command.vips" => IconName::Star.into(),
        "command.flagged" | "command.flag" => AppIcon::Flag.into(),
        "command.drafts" => AppIcon::FilePenLine.into(),
        "command.sent" | "command.send" | "command.send_again" => AppIcon::Send.into(),
        "command.outbox" => AppIcon::MailClock.into(),
        "command.archive_folder" | "command.archive" => AppIcon::Archive.into(),
        "command.junk_folder" | "command.junk" => AppIcon::OctagonAlert.into(),
        "command.trash_folder" | "command.trash" | "command.erase_trash" | "command.discard" => AppIcon::Trash.into(),
        "command.everything" => AppIcon::Mails.into(),
        "command.reminders" | "command.remind" => AppIcon::AlarmClock.into(),
        "command.check_mail" => IconName::RefreshCw.into(),
        "command.offline" => AppIcon::WifiOff.into(),
        "command.read_all" => AppIcon::MailCheck.into(),
        "command.new_mailbox" => AppIcon::FolderPlus.into(),
        "command.new_smart" => AppIcon::FolderCog.into(),
        "command.favourite" => IconName::Heart.into(),
        "command.erase_junk" => AppIcon::Eraser.into(),
        "command.import" => AppIcon::Import.into(),
        "command.export" | "command.export_pdf" => AppIcon::FileDown.into(),
        "command.rebuild" => AppIcon::FolderSync.into(),
        "command.open" | "command.pop_out" => AppIcon::PictureInPicture2.into(),
        "command.reply" => AppIcon::Reply.into(),
        "command.reply_all" => AppIcon::ReplyAll.into(),
        "command.forward" => AppIcon::Forward.into(),
        "command.forward_file" | "command.attach" => AppIcon::Paperclip.into(),
        "command.redirect" => AppIcon::ArrowRightFromLine.into(),
        "command.move" | "command.move_predicted" => AppIcon::FolderInput.into(),
        "command.copy" => IconName::Copy.into(),
        "command.read" => AppIcon::MailOpen.into(),
        "command.mute" => AppIcon::BellOff.into(),
        "command.vip" => IconName::Star.into(),
        "command.block" => IconName::Ban.into(),
        "command.add_contact" => AppIcon::UserPlus.into(),
        "command.apply_rules" => AppIcon::ListChecks.into(),
        "command.undo" => IconName::Undo2.into(),
        "command.redo" => IconName::Redo2.into(),
        "command.save_message" => AppIcon::Download.into(),
        "command.share" => AppIcon::Share.into(),
        "command.save_files" => AppIcon::FileDown.into(),
        "command.remove_files" => AppIcon::Eraser.into(),
        "command.print" => AppIcon::Printer.into(),
        "command.quick_look" => IconName::Eye.into(),
        "command.expand_all" => IconName::ChevronsUpDown.into(),
        "command.unfold_all" => AppIcon::ListChevronsUpDown.into(),
        "command.fold_all" => AppIcon::ListChevronsDownUp.into(),
        "command.unfold" => IconName::ChevronDown.into(),
        "command.fold" => IconName::ChevronUp.into(),
        "command.collapse_all" => AppIcon::ChevronsDownUp.into(),
        "command.pictures" => AppIcon::Image.into(),
        "command.headers" => IconName::Info.into(),
        "command.original" => AppIcon::AppWindow.into(),
        "command.source" => AppIcon::Code.into(),
        "command.zoom_in" => AppIcon::ZoomIn.into(),
        "command.zoom_out" => AppIcon::ZoomOut.into(),
        "command.zoom_reset" => IconName::ALargeSmall.into(),
        "command.send_later" => AppIcon::CalendarClock.into(),
        "command.bold" => AppIcon::Bold.into(),
        "command.italic" => AppIcon::Italic.into(),
        "command.underline" => AppIcon::Underline.into(),
        "command.link" => AppIcon::Link.into(),
        "command.list" => AppIcon::List.into(),
        "command.numbers" => AppIcon::ListOrdered.into(),
        "command.emoji" => AppIcon::FaceSlightlySmiling.into(),
        "command.quote_more" => AppIcon::ListIndentIncrease.into(),
        "command.quote_less" => AppIcon::ListIndentDecrease.into(),
        "command.paste_bare" => AppIcon::ClipboardType.into(),
        "command.paste_quoted" => AppIcon::Quote.into(),
        "command.append" => AppIcon::Mails.into(),
        "command.plain" => IconName::FileText.into(),
        "command.preview" => IconName::Eye.into(),
        "command.cc" | "command.bcc" => AppIcon::Users.into(),
        "command.reply_to" => AppIcon::Reply.into(),
        "command.sign" => AppIcon::BadgeCheck.into(),
        "command.encrypt" => AppIcon::Lock.into(),
        "command.palette" => IconName::Search.into(),
        "command.close" | "command.close_all" => IconName::Close.into(),
        "command.quit" => AppIcon::Power.into(),
        "command.next" | "command.next_message" | "command.next_pane" => IconName::ArrowDown.into(),
        "command.previous" | "command.previous_message" | "command.previous_pane" => IconName::ArrowUp.into(),
        _ => return None,
    };
    Some(icon)
}

/// Drawn by hand: the panel shows what a line is about beside its key.
fn item(line: &Line) -> CommandItem {
    let (icon, name, detail, key) = (line.icon.clone(), line.name.clone(), line.detail.clone(), line.key.clone());
    CommandItem::new().label(name.clone()).child(move |_, cx| {
        let muted = cx.theme().muted_foreground;
        h_flex()
            .w_full()
            .gap_2p5()
            .child(icon.clone().size_4().flex_none().text_color(muted))
            .child(div().flex_none().max_w(relative(0.62)).truncate().child(name.clone()))
            .child(div().flex_1().min_w_0().truncate().text_xs().text_color(muted).child(detail.clone()))
            .children(key.clone())
    })
}

impl Render for Palette {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Palette>) -> impl IntoElement {
        let palette = cx.entity().downgrade();
        let (chosen, cancelled) = (palette.clone(), palette.clone());
        let mut command = Command::new(&self.state)
            .large()
            .bordered(false)
            .max_h(px(420.))
            // Its own search takes what was typed for one word and does not know the best line from the rest.
            .filterable(false)
            .placeholder(self.placeholder.clone())
            .empty(|_, _, cx| div().p_4().text_size(ui::TEXT).text_color(cx.theme().muted_foreground).child(tr!("palette.nothing")))
            .on_query(move |query, _, cx| {
                let _ = palette.update(cx, |palette, cx| {
                    palette.shown = fitting(&palette.sections, query);
                    cx.notify();
                });
            })
            .on_confirm(move |at, _, cx| drop(chosen.update(cx, |palette, cx| palette.choose(at.section, at.row, cx))))
            .on_cancel(move |_, cx| drop(cancelled.update(cx, |_, cx| cx.emit(PaletteEvent::Closed))));
        for (section, lines) in &self.shown {
            let section = &self.sections[*section];
            command = command.group(CommandGroup::new().label(section.title.clone()).items(lines.iter().map(|row| item(&section.lines[*row]))));
        }
        let query = self.state.read(cx).query(cx).trim().to_string();
        if self.searches && !query.is_empty() {
            let line = Line { icon: IconName::Search.into(), name: tr!("palette.search", query = query), detail: SharedString::default(), key: None, choice: Choice::Search };
            command = command.group(CommandGroup::new().label(tr!("command.search")).item(item(&line)));
        }
        let theme = cx.theme();
        v_flex()
            .id(self.id)
            .test_support()
            .occlude()
            .w(px(560.))
            .rounded(theme.radius_lg)
            .border_1()
            .border_color(theme.border)
            .bg(theme.popover)
            .shadow(ui::floating_shadow(cx))
            .text_size(ui::TEXT)
            .overflow_hidden()
            .on_mouse_down_out(cx.listener(|_, _, _, cx| cx.emit(PaletteEvent::Closed)))
            .child(command)
    }
}

#[cfg(test)]
mod tests {
    use super::{COMMANDS, Choice, IconName, Line, Section, fitting, icon};

    fn section(title: &'static str, lines: &[(&'static str, &'static str)]) -> Section {
        let line = |(name, detail): &(&'static str, &'static str)| Line { icon: IconName::Inbox.into(), name: (*name).into(), detail: (*detail).into(), key: None, choice: Choice::Search };
        Section { title: title.into(), lines: lines.iter().map(line).collect() }
    }

    #[test]
    fn every_command_has_an_icon() {
        let without: Vec<&str> = COMMANDS.iter().map(|command| command.title).filter(|title| icon(title).is_none()).collect();
        assert!(without.is_empty(), "{without:?}");
    }

    #[test]
    fn a_line_has_every_word_that_was_typed() {
        let sections = [section("Gmail", &[("Sent", "Gmail"), ("Projekty", "Gmail")]), section("Other accounts", &[("Inbox", "iCloud"), ("Sent", "iCloud"), ("Wysłane do klientów", "Praca")])];
        let names = |query: &str| -> Vec<String> { fitting(&sections, query).iter().flat_map(|(at, lines)| lines.iter().map(|row| sections[*at].lines[*row].name.to_string())).collect() };
        assert_eq!(names("").len(), 5);
        assert_eq!(names("inbox icl"), ["Inbox"]);
        assert_eq!(names("icloud sent"), ["Sent"]);
        assert_eq!(names("i"), ["Inbox", "Sent"], "one letter only starts words");
        assert_eq!(names("wysłane"), names("WYSLANE"));
        assert!(names("inbox praca").is_empty());
    }

    #[test]
    fn the_best_line_comes_first() {
        let sections = [section("Messages", &[("Mark as unread", ""), ("Archive", "")]), section("Mailboxes", &[("All archives", ""), ("Archive", "iCloud")])];
        assert_eq!(fitting(&sections, "arch"), [(0, vec![1]), (1, vec![1, 0])]);
        assert_eq!(fitting(&sections, "icloud"), [(1, vec![1])]);
        assert_eq!(fitting(&sections, "read"), [(0, vec![0])]);
    }
}
