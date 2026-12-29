use std::collections::BTreeMap;
use std::path::Path;
use std::rc::Rc;

use betterletter_core::{Color, Place, Sort};
use gpui_kit::component::kbd::Kbd;
use gpui_kit::{Action, App, KeyBinding, KeyBindingContextPredicate, Keystroke, Unbind, Window, actions};

use crate::settings::Column;
use crate::ui::find::ReplaceAll;

actions!(
    betterletter,
    [
        // The app and its windows.
        Quit,
        HideApp,
        HideOthers,
        ShowAll,
        About,
        OpenSettings,
        AddAccount,
        CommandPalette,
        ShowShortcuts,
        NewWindow,
        NewTab,
        ShowMain,
        ShowActivity,
        CheckConnection,
        CheckForUpdates,
        ReportProblem,
        CloseWindow,
        CloseAllWindows,
        MinimizeWindow,
        ZoomWindow,
        FullScreen,
        ToggleSidebar,
        FocusNextPane,
        FocusPreviousPane,
        LayoutSide,
        LayoutBelow,
        LayoutHidden,
        ToggleCompact,
        UsualColumns,
        // Where to look.
        GoToMailbox,
        Search,
        ShowInbox,
        ShowVips,
        ShowFlagged,
        ShowReminders,
        ShowDrafts,
        ShowSent,
        ShowArchive,
        ShowJunk,
        ShowTrash,
        ShowEverything,
        ShowOutbox,
        ToggleFilter,
        ToggleCategories,
        ToggleConversations,
        SortUp,
        SortDown,
        NextConversation,
        PreviousConversation,
        UnfoldConversation,
        FoldConversation,
        UnfoldAll,
        FoldAll,
        // Mailboxes.
        CheckMail,
        ToggleOffline,
        ReadAll,
        NewMailbox,
        NewSmartMailbox,
        EraseJunk,
        EraseTrash,
        ImportMail,
        ExportMailbox,
        Rebuild,
        ToggleFavourite,
        // Messages.
        OpenConversation,
        OpenInWindow,
        Reply,
        ReplyAll,
        ForwardMessage,
        ForwardAsFile,
        Redirect,
        SendAgain,
        Archive,
        Trash,
        Junk,
        MoveTo,
        CopyTo,
        MovePredicted,
        ToggleFlag,
        ToggleRead,
        ToggleMute,
        RemindMe,
        ToggleVip,
        ToggleBlocked,
        AddToContacts,
        ApplyRules,
        UndoChange,
        RedoChange,
        SaveMessage,
        SaveFiles,
        RemoveFiles,
        QuickLook,
        ExportPdf,
        PrintConversation,
        ShareConversation,
        // Reading.
        NextMessage,
        PreviousMessage,
        ExpandAll,
        CollapseAll,
        ShowPictures,
        ShowHeaders,
        ShowOriginal,
        ShowSource,
        ZoomIn,
        ZoomOut,
        ZoomReset,
        FindInMessage,
        FindNext,
        FindPrevious,
        FindSelection,
        // Writing.
        NewMessage,
        Send,
        SendLater,
        AttachFiles,
        AppendMessages,
        DiscardDraft,
        PopOut,
        MarkBold,
        MarkItalic,
        MarkUnderline,
        MarkLink,
        MarkList,
        MarkNumbers,
        QuoteMore,
        QuoteLess,
        PasteQuoted,
        PasteBare,
        TogglePlain,
        TogglePreview,
        ToggleCc,
        ToggleBcc,
        ToggleReplyTo,
        ToggleSign,
        ToggleEncrypt,
        InsertEmoji,
    ]
);

/// A flag of this colour, or none.
#[derive(Action, Clone, PartialEq)]
#[action(namespace = betterletter, no_json)]
pub struct SetFlag(pub Option<Color>);

/// The list in another order; the same one again turns it round.
#[derive(Action, Clone, PartialEq)]
#[action(namespace = betterletter, no_json)]
pub struct SortBy(pub Sort);

/// Shows a column of the compact list or takes it away.
#[derive(Action, Clone, PartialEq)]
#[action(namespace = betterletter, no_json)]
pub struct ToggleColumn(pub Column);

/// A mailbox of the Favourites or of the menus.
#[derive(Action, Clone, PartialEq)]
#[action(namespace = betterletter, no_json)]
pub struct Show(pub Place);

/// Beside the mail, `~/Library/Application Support/BetterLetter`.
pub const FILE: &str = "keybindings.json";

/// What a command is about, as the shortcut sheet and the palette sort them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Group {
    General,
    View,
    Mailboxes,
    Messages,
    Reading,
    Writing,
}

impl Group {
    pub const ALL: [Group; 6] = [Group::General, Group::View, Group::Mailboxes, Group::Messages, Group::Reading, Group::Writing];

    pub fn name(self) -> String {
        rust_i18n::t!(match self {
            Group::General => "commands.general",
            Group::View => "commands.view",
            Group::Mailboxes => "commands.mailboxes",
            Group::Messages => "commands.messages",
            Group::Reading => "commands.reading",
            Group::Writing => "commands.writing",
        })
        .to_string()
    }
}

/// A command a key, the palette, a menu or the shortcut sheet runs. Its id is the GPUI action name, such as
/// `betterletter::NewMessage`.
pub struct Command {
    /// Its key in the locales.
    pub title: &'static str,
    /// The default keys, the one menus and hints show first; `keybindings.json` replaces them all with one.
    pub keys: &'static [&'static str],
    /// Where the keys work; None is the whole window.
    pub context: Option<&'static str>,
    pub group: Group,
    pub action: fn() -> Box<dyn Action>,
}

impl Command {
    pub fn id(&self) -> &'static str {
        (self.action)().name()
    }

    pub fn name(&self) -> String {
        rust_i18n::t!(self.title).to_string()
    }
}

/// Where the message is the matter, not a text being written.
const MAIL: Option<&str> = Some("Mail && !Composer");
/// The same for keys that would type something: single letters must not fire while someone types.
const LETTERS: &str = "Mail && !Input && !Composer && !PopupMenu && !Command";
/// While the keyboard is in the lines of the list.
const LINES: Option<&str> = Some("Lines");
/// Anywhere in the composer. A key without a context counts as deep as the focus is, and `Composer` alone would lose to
/// it; what holds for the whole stack is as deep, and then the binding made last wins.
const COMPOSER: Option<&str> = Some("!!Composer");
/// The same places for whatever names a key while the keyboard is elsewhere: tooltips and the palette.
pub const IN_MAIL: Option<&str> = Some("Mail");
pub const IN_COMPOSER: Option<&str> = Some("Composer");

/// Whether this system can do it: some commands are for a Mac only.
pub fn is_here(action: &dyn Action) -> bool {
    let mac_only: [&dyn Action; 11] = [&InsertEmoji, &HideApp, &HideOthers, &ShowAll, &CheckForUpdates, &NewTab, &QuickLook, &ShareConversation, &ToggleSign, &ToggleEncrypt, &AddToContacts];
    cfg!(target_os = "macos") || mac_only.iter().all(|own| own.name() != action.name())
}

/// The commands this system can do.
pub fn commands() -> impl Iterator<Item = &'static Command> {
    COMMANDS.iter().filter(|command| is_here(&*(command.action)()))
}

const COMMANDS: &[Command] = &[
    Command { title: "command.new_message", keys: &["secondary-n"], context: None, group: Group::Writing, action: || Box::new(NewMessage) },
    Command { title: "command.palette", keys: &["secondary-k", "secondary-shift-p"], context: None, group: Group::General, action: || Box::new(CommandPalette) },
    Command { title: "command.settings", keys: &["secondary-,"], context: None, group: Group::General, action: || Box::new(OpenSettings) },
    Command { title: "command.add_account", keys: &[], context: None, group: Group::General, action: || Box::new(AddAccount) },
    Command { title: "command.shortcuts", keys: &["secondary-/"], context: None, group: Group::General, action: || Box::new(ShowShortcuts) },
    Command { title: "command.new_window", keys: &["secondary-alt-n"], context: None, group: Group::General, action: || Box::new(NewWindow) },
    Command { title: "command.new_tab", keys: &["secondary-alt-shift-n"], context: None, group: Group::General, action: || Box::new(NewTab) },
    Command { title: "command.main_window", keys: &["secondary-0"], context: None, group: Group::General, action: || Box::new(ShowMain) },
    Command { title: "command.activity", keys: &["secondary-ctrl-0", "secondary-alt-0"], context: None, group: Group::General, action: || Box::new(ShowActivity) },
    Command { title: "command.connection", keys: &[], context: None, group: Group::General, action: || Box::new(CheckConnection) },
    Command { title: "command.updates", keys: &[], context: None, group: Group::General, action: || Box::new(CheckForUpdates) },
    Command { title: "command.report", keys: &[], context: None, group: Group::General, action: || Box::new(ReportProblem) },
    Command { title: "command.close", keys: &["secondary-w"], context: None, group: Group::General, action: || Box::new(CloseWindow) },
    Command { title: "command.close_all", keys: &["secondary-alt-w"], context: None, group: Group::General, action: || Box::new(CloseAllWindows) },
    Command { title: "command.quit", keys: &["secondary-q"], context: None, group: Group::General, action: || Box::new(Quit) },
    Command { title: "command.sidebar", keys: &["ctrl-cmd-s", "secondary-b"], context: None, group: Group::View, action: || Box::new(ToggleSidebar) },
    Command { title: "command.next_pane", keys: &["f6"], context: None, group: Group::View, action: || Box::new(FocusNextPane) },
    Command { title: "command.previous_pane", keys: &["shift-f6"], context: None, group: Group::View, action: || Box::new(FocusPreviousPane) },
    Command { title: "command.layout_side", keys: &[], context: None, group: Group::View, action: || Box::new(LayoutSide) },
    Command { title: "command.layout_below", keys: &[], context: None, group: Group::View, action: || Box::new(LayoutBelow) },
    Command { title: "command.layout_hidden", keys: &[], context: None, group: Group::View, action: || Box::new(LayoutHidden) },
    Command { title: "command.compact", keys: &[], context: None, group: Group::View, action: || Box::new(ToggleCompact) },
    Command { title: "command.filter", keys: &["secondary-l"], context: None, group: Group::View, action: || Box::new(ToggleFilter) },
    Command { title: "command.categories", keys: &[], context: None, group: Group::View, action: || Box::new(ToggleCategories) },
    Command { title: "command.conversations", keys: &[], context: None, group: Group::View, action: || Box::new(ToggleConversations) },
    Command { title: "command.unfold_all", keys: &[], context: None, group: Group::View, action: || Box::new(UnfoldAll) },
    Command { title: "command.fold_all", keys: &[], context: None, group: Group::View, action: || Box::new(FoldAll) },
    Command { title: "command.go_to_mailbox", keys: &["secondary-j"], context: None, group: Group::Mailboxes, action: || Box::new(GoToMailbox) },
    Command { title: "command.search", keys: &["secondary-alt-f"], context: None, group: Group::Mailboxes, action: || Box::new(Search) },
    Command { title: "command.inbox", keys: &["secondary-1"], context: None, group: Group::Mailboxes, action: || Box::new(ShowInbox) },
    Command { title: "command.vips", keys: &["secondary-2"], context: None, group: Group::Mailboxes, action: || Box::new(ShowVips) },
    Command { title: "command.flagged", keys: &["secondary-3"], context: None, group: Group::Mailboxes, action: || Box::new(ShowFlagged) },
    Command { title: "command.drafts", keys: &["secondary-4"], context: None, group: Group::Mailboxes, action: || Box::new(ShowDrafts) },
    Command { title: "command.sent", keys: &["secondary-5"], context: None, group: Group::Mailboxes, action: || Box::new(ShowSent) },
    Command { title: "command.archive_folder", keys: &["secondary-6"], context: None, group: Group::Mailboxes, action: || Box::new(ShowArchive) },
    Command { title: "command.junk_folder", keys: &["secondary-7"], context: None, group: Group::Mailboxes, action: || Box::new(ShowJunk) },
    Command { title: "command.trash_folder", keys: &["secondary-8"], context: None, group: Group::Mailboxes, action: || Box::new(ShowTrash) },
    Command { title: "command.everything", keys: &["secondary-9"], context: None, group: Group::Mailboxes, action: || Box::new(ShowEverything) },
    Command { title: "command.reminders", keys: &[], context: None, group: Group::Mailboxes, action: || Box::new(ShowReminders) },
    Command { title: "command.outbox", keys: &[], context: None, group: Group::Mailboxes, action: || Box::new(ShowOutbox) },
    Command { title: "command.check_mail", keys: &["secondary-shift-n"], context: None, group: Group::Mailboxes, action: || Box::new(CheckMail) },
    Command { title: "command.offline", keys: &[], context: None, group: Group::Mailboxes, action: || Box::new(ToggleOffline) },
    Command { title: "command.read_all", keys: &[], context: None, group: Group::Mailboxes, action: || Box::new(ReadAll) },
    Command { title: "command.new_mailbox", keys: &[], context: None, group: Group::Mailboxes, action: || Box::new(NewMailbox) },
    Command { title: "command.new_smart", keys: &[], context: None, group: Group::Mailboxes, action: || Box::new(NewSmartMailbox) },
    Command { title: "command.favourite", keys: &[], context: None, group: Group::Mailboxes, action: || Box::new(ToggleFavourite) },
    Command { title: "command.erase_junk", keys: &["secondary-alt-j"], context: None, group: Group::Mailboxes, action: || Box::new(EraseJunk) },
    Command { title: "command.erase_trash", keys: &[], context: None, group: Group::Mailboxes, action: || Box::new(EraseTrash) },
    Command { title: "command.import", keys: &[], context: None, group: Group::Mailboxes, action: || Box::new(ImportMail) },
    Command { title: "command.export", keys: &[], context: None, group: Group::Mailboxes, action: || Box::new(ExportMailbox) },
    Command { title: "command.rebuild", keys: &[], context: None, group: Group::Mailboxes, action: || Box::new(Rebuild) },
    Command { title: "command.next", keys: &["j"], context: MAIL, group: Group::Messages, action: || Box::new(NextConversation) },
    Command { title: "command.previous", keys: &["k"], context: MAIL, group: Group::Messages, action: || Box::new(PreviousConversation) },
    Command { title: "command.unfold", keys: &["right"], context: LINES, group: Group::Messages, action: || Box::new(UnfoldConversation) },
    Command { title: "command.fold", keys: &["left"], context: LINES, group: Group::Messages, action: || Box::new(FoldConversation) },
    Command { title: "command.open", keys: &["secondary-o"], context: MAIL, group: Group::Messages, action: || Box::new(OpenInWindow) },
    Command { title: "command.reply", keys: &["secondary-r", "r"], context: MAIL, group: Group::Messages, action: || Box::new(Reply) },
    Command { title: "command.reply_all", keys: &["secondary-shift-r", "a"], context: MAIL, group: Group::Messages, action: || Box::new(ReplyAll) },
    Command { title: "command.forward", keys: &["secondary-shift-f", "f"], context: MAIL, group: Group::Messages, action: || Box::new(ForwardMessage) },
    Command { title: "command.forward_file", keys: &[], context: MAIL, group: Group::Messages, action: || Box::new(ForwardAsFile) },
    Command { title: "command.redirect", keys: &["secondary-shift-e"], context: MAIL, group: Group::Messages, action: || Box::new(Redirect) },
    Command { title: "command.send_again", keys: &["secondary-shift-d"], context: MAIL, group: Group::Messages, action: || Box::new(SendAgain) },
    Command { title: "command.archive", keys: &["ctrl-cmd-a", "e"], context: MAIL, group: Group::Messages, action: || Box::new(Archive) },
    Command { title: "command.trash", keys: &["backspace", "delete", "secondary-backspace", "shift-3"], context: MAIL, group: Group::Messages, action: || Box::new(Trash) },
    Command { title: "command.junk", keys: &["secondary-shift-j", "shift-1"], context: MAIL, group: Group::Messages, action: || Box::new(Junk) },
    Command { title: "command.move", keys: &["secondary-shift-m", "v"], context: MAIL, group: Group::Messages, action: || Box::new(MoveTo) },
    Command { title: "command.move_predicted", keys: &["ctrl-cmd-m", "secondary-alt-m"], context: MAIL, group: Group::Messages, action: || Box::new(MovePredicted) },
    Command { title: "command.copy", keys: &["secondary-shift-c"], context: MAIL, group: Group::Messages, action: || Box::new(CopyTo) },
    Command { title: "command.read", keys: &["secondary-shift-u", "u"], context: MAIL, group: Group::Messages, action: || Box::new(ToggleRead) },
    Command { title: "command.flag", keys: &["secondary-shift-l", "s"], context: MAIL, group: Group::Messages, action: || Box::new(ToggleFlag) },
    Command { title: "command.mute", keys: &["ctrl-shift-m", "m"], context: MAIL, group: Group::Messages, action: || Box::new(ToggleMute) },
    Command { title: "command.remind", keys: &["h"], context: MAIL, group: Group::Messages, action: || Box::new(RemindMe) },
    Command { title: "command.vip", keys: &[], context: MAIL, group: Group::Messages, action: || Box::new(ToggleVip) },
    Command { title: "command.block", keys: &[], context: MAIL, group: Group::Messages, action: || Box::new(ToggleBlocked) },
    Command { title: "command.add_contact", keys: &[], context: MAIL, group: Group::Messages, action: || Box::new(AddToContacts) },
    Command { title: "command.apply_rules", keys: &["ctrl-cmd-l", "secondary-alt-shift-l"], context: MAIL, group: Group::Messages, action: || Box::new(ApplyRules) },
    Command { title: "command.undo", keys: &["secondary-z", "z"], context: MAIL, group: Group::Messages, action: || Box::new(UndoChange) },
    Command { title: "command.redo", keys: &["secondary-shift-z"], context: MAIL, group: Group::Messages, action: || Box::new(RedoChange) },
    Command { title: "command.save_message", keys: &["secondary-shift-s"], context: MAIL, group: Group::Messages, action: || Box::new(SaveMessage) },
    Command { title: "command.export_pdf", keys: &[], context: MAIL, group: Group::Messages, action: || Box::new(ExportPdf) },
    Command { title: "command.print", keys: &["secondary-p"], context: MAIL, group: Group::Messages, action: || Box::new(PrintConversation) },
    Command { title: "command.share", keys: &[], context: MAIL, group: Group::Messages, action: || Box::new(ShareConversation) },
    Command { title: "command.quick_look", keys: &["secondary-y"], context: MAIL, group: Group::Messages, action: || Box::new(QuickLook) },
    Command { title: "command.save_files", keys: &[], context: MAIL, group: Group::Messages, action: || Box::new(SaveFiles) },
    Command { title: "command.remove_files", keys: &[], context: MAIL, group: Group::Messages, action: || Box::new(RemoveFiles) },
    Command { title: "command.find", keys: &["secondary-f"], context: None, group: Group::Reading, action: || Box::new(FindInMessage) },
    Command { title: "command.find_next", keys: &["secondary-g"], context: None, group: Group::Reading, action: || Box::new(FindNext) },
    Command { title: "command.find_previous", keys: &["secondary-shift-g"], context: None, group: Group::Reading, action: || Box::new(FindPrevious) },
    Command { title: "command.find_selection", keys: &["secondary-e"], context: None, group: Group::Reading, action: || Box::new(FindSelection) },
    Command { title: "command.next_message", keys: &["alt-down"], context: MAIL, group: Group::Reading, action: || Box::new(NextMessage) },
    Command { title: "command.previous_message", keys: &["alt-up"], context: MAIL, group: Group::Reading, action: || Box::new(PreviousMessage) },
    Command { title: "command.expand_all", keys: &[], context: MAIL, group: Group::Reading, action: || Box::new(ExpandAll) },
    Command { title: "command.collapse_all", keys: &[], context: MAIL, group: Group::Reading, action: || Box::new(CollapseAll) },
    Command { title: "command.pictures", keys: &[], context: MAIL, group: Group::Reading, action: || Box::new(ShowPictures) },
    Command { title: "command.headers", keys: &["secondary-shift-h"], context: MAIL, group: Group::Reading, action: || Box::new(ShowHeaders) },
    Command { title: "command.original", keys: &[], context: MAIL, group: Group::Reading, action: || Box::new(ShowOriginal) },
    Command { title: "command.source", keys: &["secondary-alt-u"], context: MAIL, group: Group::Reading, action: || Box::new(ShowSource) },
    Command { title: "command.zoom_in", keys: &["secondary-=", "secondary-shift-="], context: None, group: Group::Reading, action: || Box::new(ZoomIn) },
    Command { title: "command.zoom_out", keys: &["secondary--"], context: None, group: Group::Reading, action: || Box::new(ZoomOut) },
    Command { title: "command.zoom_reset", keys: &["secondary-shift-0"], context: None, group: Group::Reading, action: || Box::new(ZoomReset) },
    Command { title: "command.send", keys: &["secondary-shift-d", "secondary-enter"], context: COMPOSER, group: Group::Writing, action: || Box::new(Send) },
    Command { title: "command.send_later", keys: &["secondary-shift-enter"], context: COMPOSER, group: Group::Writing, action: || Box::new(SendLater) },
    Command { title: "command.attach", keys: &["secondary-shift-a"], context: COMPOSER, group: Group::Writing, action: || Box::new(AttachFiles) },
    Command { title: "command.append", keys: &["secondary-alt-i"], context: COMPOSER, group: Group::Writing, action: || Box::new(AppendMessages) },
    Command { title: "command.bold", keys: &["secondary-b"], context: COMPOSER, group: Group::Writing, action: || Box::new(MarkBold) },
    Command { title: "command.italic", keys: &["secondary-i"], context: COMPOSER, group: Group::Writing, action: || Box::new(MarkItalic) },
    Command { title: "command.underline", keys: &["secondary-u"], context: COMPOSER, group: Group::Writing, action: || Box::new(MarkUnderline) },
    Command { title: "command.link", keys: &["secondary-k"], context: COMPOSER, group: Group::Writing, action: || Box::new(MarkLink) },
    Command { title: "command.list", keys: &["secondary-shift-8"], context: COMPOSER, group: Group::Writing, action: || Box::new(MarkList) },
    Command { title: "command.numbers", keys: &["secondary-shift-7"], context: COMPOSER, group: Group::Writing, action: || Box::new(MarkNumbers) },
    Command { title: "command.quote_more", keys: &["secondary-'", "secondary-shift-9"], context: COMPOSER, group: Group::Writing, action: || Box::new(QuoteMore) },
    Command { title: "command.quote_less", keys: &["secondary-alt-'"], context: COMPOSER, group: Group::Writing, action: || Box::new(QuoteLess) },
    Command { title: "command.paste_quoted", keys: &["secondary-shift-v"], context: COMPOSER, group: Group::Writing, action: || Box::new(PasteQuoted) },
    Command { title: "command.paste_bare", keys: &["secondary-alt-shift-v"], context: COMPOSER, group: Group::Writing, action: || Box::new(PasteBare) },
    Command { title: "command.plain", keys: &["secondary-shift-t"], context: COMPOSER, group: Group::Writing, action: || Box::new(TogglePlain) },
    Command { title: "command.preview", keys: &["secondary-alt-p"], context: COMPOSER, group: Group::Writing, action: || Box::new(TogglePreview) },
    Command { title: "command.cc", keys: &[], context: COMPOSER, group: Group::Writing, action: || Box::new(ToggleCc) },
    Command { title: "command.bcc", keys: &["secondary-alt-b"], context: COMPOSER, group: Group::Writing, action: || Box::new(ToggleBcc) },
    Command { title: "command.reply_to", keys: &["secondary-alt-r"], context: COMPOSER, group: Group::Writing, action: || Box::new(ToggleReplyTo) },
    Command { title: "command.sign", keys: &[], context: COMPOSER, group: Group::Writing, action: || Box::new(ToggleSign) },
    Command { title: "command.encrypt", keys: &[], context: COMPOSER, group: Group::Writing, action: || Box::new(ToggleEncrypt) },
    Command { title: "command.emoji", keys: &["ctrl-cmd-space", "secondary-alt-e"], context: COMPOSER, group: Group::Writing, action: || Box::new(InsertEmoji) },
    Command { title: "command.pop_out", keys: &["secondary-shift-o"], context: COMPOSER, group: Group::Writing, action: || Box::new(PopOut) },
    Command { title: "command.discard", keys: &["secondary-shift-backspace"], context: COMPOSER, group: Group::Writing, action: || Box::new(DiscardDraft) },
];

/// `keybindings.json`: a command id to its key, or to null for no key. Commands it leaves out keep their default.
pub type Overrides = BTreeMap<String, Option<String>>;

/// The keys `command` runs on under `overrides`.
pub fn keys<'a>(command: &'a Command, overrides: &'a Overrides) -> Vec<&'a str> {
    match overrides.get(command.id()) {
        Some(key) => key.as_deref().into_iter().collect(),
        None => defaults(command).collect(),
    }
}

/// Keys with ⌃ are Mail's own. Elsewhere it is the key every other command has, and ⌘ belongs to the system.
fn defaults(command: &Command) -> impl Iterator<Item = &'static str> + use<> {
    command.keys.iter().copied().filter(|key| cfg!(target_os = "macos") || !key.contains("ctrl"))
}

/// `keybindings.json` under `root`; a broken file is reported and leaves every default in place.
pub fn read(root: &Path) -> Overrides {
    crate::settings::read_json(&root.join(FILE))
        .unwrap_or_else(|error| {
            eprintln!("betterletter: {error}");
            None
        })
        .unwrap_or_default()
}

/// Binds every command to its key under `overrides`. An unknown id or a key that does not parse is reported and skipped.
pub fn bind(overrides: &Overrides, cx: &mut App) {
    for id in overrides.keys().filter(|id| find(id).is_none()) {
        eprintln!("betterletter: {FILE}: no command {id}");
    }
    let mut bindings = Vec::new();
    for command in commands() {
        // Menus show the key bound last, so the first one goes in at the end.
        for key in keys(command, overrides).into_iter().rev() {
            match binding(key, (command.action)(), command, cx) {
                Ok(binding) => bindings.push(binding),
                Err(error) => eprintln!("betterletter: {FILE}: {error}"),
            }
        }
    }
    cx.bind_keys(bindings.into_iter().chain([in_find_bar()]));
}

/// Beside the words to find and those to put there the key that sends a message changes them all, and sends nothing.
fn in_find_bar() -> KeyBinding {
    KeyBinding::new(if cfg!(target_os = "macos") { "cmd-enter" } else { "ctrl-enter" }, ReplaceAll, Some("!!Find"))
}

/// Sets the key of command `id`, None for no key, in `root`'s `keybindings.json`, and rebinds it in the running app.
/// The first default key brings the others back too.
pub fn write_binding(root: &Path, id: &str, key: Option<&str>, cx: &mut App) -> Result<(), String> {
    let command = find(id).ok_or_else(|| format!("no command {id}"))?;
    let path = root.join(FILE);
    let mut overrides: Overrides = crate::settings::read_json(&path)?.unwrap_or_default();
    if let Some(key) = key {
        binding(key, (command.action)(), command, cx)?;
    }
    let old: Vec<String> = keys(command, &overrides).into_iter().map(str::to_string).collect();
    if same_keys(key, defaults(command).next(), cx) {
        overrides.remove(id);
    } else {
        overrides.insert(id.to_string(), key.map(str::to_string));
    }
    crate::settings::write_json(&path, &overrides)?;
    // An old key that did not parse was never bound, so there is nothing to unbind.
    let unbound: Vec<_> = old.iter().filter_map(|old| binding(old, Box::new(Unbind(id.into())), command, cx).ok()).collect();
    // A new key of the window must not go before one the composer has.
    let again = commands().filter(|other| command.context != COMPOSER && other.context == COMPOSER);
    let bound: Vec<_> =
        [command].into_iter().chain(again).flat_map(|command| keys(command, &overrides).into_iter().rev().filter_map(|key| binding(key, (command.action)(), command, cx).ok())).collect();
    cx.bind_keys(unbound.into_iter().chain(bound).chain([in_find_bar()]));
    Ok(())
}

/// The other command `key` runs already in the place where `id` works. Those of the composer win over the window's, so
/// the two never meet.
pub fn taken(key: &str, id: &str, overrides: &Overrides, cx: &App) -> Option<&'static Command> {
    let writes = |command: &Command| command.context == COMPOSER;
    let own = find(id)?;
    commands().find(|other| other.id() != id && writes(other) == writes(own) && keys(other, overrides).iter().any(|taken| same_keys(Some(taken), Some(key), cx)))
}

/// Whether two keys are the same strokes on this platform: the recorder writes `cmd-b` where a default is `secondary-b`.
fn same_keys(a: Option<&str>, b: Option<&str>, cx: &App) -> bool {
    let os = cx.platform_info().os;
    let strokes = |key: &str| key.split_whitespace().map(|stroke| Keystroke::parse_with_os(stroke, os).ok()).collect::<Vec<_>>();
    match (a, b) {
        (Some(a), Some(b)) => strokes(a) == strokes(b),
        (a, b) => a == b,
    }
}

/// The key `command` runs on now, to stand beside its name.
pub fn mark(command: &Command, window: &Window) -> Option<Kbd> {
    let place = match command.context {
        COMPOSER => IN_COMPOSER,
        LINES => LINES,
        _ => IN_MAIL,
    };
    Kbd::binding_for_action(&*(command.action)(), place, window)
}

/// A key as the platform writes it: `⌘⇧F` or `Ctrl+Shift+F`.
pub fn shown(key: &str, cx: &App) -> String {
    let os = cx.platform_info().os;
    // GPUI's own spelling mixes up the order macOS has for the modifiers.
    Keystroke::parse_with_os(key, os).map_or_else(|_| key.to_string(), |keystroke| Kbd::format(&keystroke))
}

fn find(id: &str) -> Option<&'static Command> {
    commands().find(|command| command.id() == id)
}

fn binding(key: &str, action: Box<dyn Action>, command: &Command, cx: &App) -> Result<KeyBinding, String> {
    let context = context(key, command, cx).map(|context| Rc::new(KeyBindingContextPredicate::parse(context).expect("a valid key context")));
    KeyBinding::load(key, action, context, false, None, cx).map_err(|error| format!("{}: {error}", command.id()))
}

/// Where `key` runs `command`: one that types something leaves text fields alone.
fn context(key: &str, command: &Command, cx: &App) -> Option<&'static str> {
    let types = Keystroke::parse_with_os(key, cx.platform_info().os).is_ok_and(|stroke| {
        let held = stroke.modifiers;
        !(held.platform || held.control || held.alt || (stroke.key.len() > 1 && stroke.key.starts_with('f')))
    });
    // In a text field ⌘⌫ deletes to the start of the line, and ⌥ with an arrow moves by words.
    let edits = matches!(key, "secondary-backspace" | "alt-up" | "alt-down" | "secondary-z" | "secondary-shift-z");
    if command.context == MAIL && (types || edits) { Some(LETTERS) } else { command.context }
}

#[cfg(test)]
mod tests {
    use gpui_kit::TestAppContext;

    #[gpui_kit::test]
    fn every_command_has_its_own_id_and_a_default_key_that_parses(cx: &mut TestAppContext) {
        let mut ids = std::collections::HashSet::new();
        for command in super::COMMANDS {
            assert!(ids.insert(command.id()), "two commands are {}", command.id());
            for key in command.keys {
                cx.update(|cx| super::binding(key, (command.action)(), command, cx)).unwrap();
                // cmd is the Windows key on Windows; secondary is ctrl there.
                let windows = gpui_kit::Keystroke::parse_with_os(key, gpui_kit::OperatingSystem::Windows).unwrap();
                assert!(!windows.modifiers.platform || key.starts_with("ctrl-cmd-"), "{} takes the Windows key on Windows", command.id());
            }
        }
    }

    #[gpui_kit::test]
    fn no_key_runs_two_commands(cx: &mut TestAppContext) {
        let mut taken = std::collections::HashMap::new();
        for command in super::COMMANDS {
            for key in super::defaults(command) {
                let place = cx.update(|cx| (gpui_kit::Keystroke::parse_with_os(key, cx.platform_info().os).unwrap(), super::context(key, command, cx).unwrap_or("Mail").contains("!Composer") as u8));
                // The composer has keys of its own, which win over those of the window around it.
                let of = if command.context == super::COMPOSER { 2 } else { place.1 };
                if let Some(other) = taken.insert((format!("{:?}", place.0), of == 2), command.id()) {
                    panic!("{key} runs {other} and {}", command.id());
                }
            }
        }
    }

    #[gpui_kit::test]
    fn the_keys_of_the_composer_win_over_those_of_the_window(cx: &mut TestAppContext) {
        let runs = |key: &str, places: &[&str], cx: &mut TestAppContext| {
            cx.update(|cx| {
                let stack: Vec<_> = places.iter().map(|place| gpui_kit::KeyContext::parse(place).unwrap()).collect();
                let stroke = gpui_kit::Keystroke::parse_with_os(key, cx.platform_info().os).unwrap();
                let (found, _) = cx.key_bindings().borrow().bindings_for_input(&[stroke], &stack);
                found.first().map(|binding| binding.action().name().to_string())
            })
        };
        let (writing, reading) = (["Root", "Mail", "Composer", "Input"], ["Root", "Mail", "List"]);
        cx.update(|cx| super::bind(&super::Overrides::new(), cx));
        for (key, there, here) in [("secondary-b", "MarkBold", "ToggleSidebar"), ("secondary-k", "MarkLink", "CommandPalette"), ("secondary-n", "NewMessage", "NewMessage")] {
            assert_eq!(runs(key, &writing, cx), Some(format!("betterletter::{there}")), "{key}");
            assert_eq!(runs(key, &reading, cx), Some(format!("betterletter::{here}")), "{key}");
        }
        assert_eq!(runs("secondary-shift-d", &writing, cx).as_deref(), Some("betterletter::Send"));
        assert_eq!(runs("secondary-shift-d", &reading, cx).as_deref(), Some("betterletter::SendAgain"));
        assert_eq!(runs("e", &["Root", "Mail", "Input"], cx), None);
        // A key given to a command of the window later leaves the composer its own.
        let home = std::env::temp_dir().join(format!("betterletter-keys-{}", std::process::id()));
        std::fs::create_dir_all(&home).unwrap();
        cx.update(|cx| super::write_binding(&home, "betterletter::ToggleFilter", Some("secondary-i"), cx)).unwrap();
        assert_eq!(runs("secondary-i", &writing, cx).as_deref(), Some("betterletter::MarkItalic"));
        assert_eq!(runs("secondary-i", &reading, cx).as_deref(), Some("betterletter::ToggleFilter"));
        assert_eq!(runs("secondary-l", &reading, cx), None);
        std::fs::remove_dir_all(&home).unwrap();
    }

    #[gpui_kit::test]
    fn a_key_in_use_names_the_command_that_has_it(cx: &mut TestAppContext) {
        let taken = |key: &str, id: &str, overrides: &super::Overrides, cx: &mut TestAppContext| cx.update(|cx| super::taken(key, id, overrides, cx).map(|command| command.id()));
        let mut overrides = super::Overrides::new();
        assert_eq!(taken("secondary-r", "betterletter::Archive", &overrides, cx), Some("betterletter::Reply"));
        assert_eq!(taken("secondary-r", "betterletter::Reply", &overrides, cx), None);
        // In the composer the same key may do something else.
        assert_eq!(taken("secondary-r", "betterletter::MarkBold", &overrides, cx), None);
        overrides.insert("betterletter::Reply".into(), None);
        assert_eq!(taken("secondary-r", "betterletter::Archive", &overrides, cx), None);
    }

    #[gpui_kit::test]
    fn what_types_stays_out_of_text_fields(cx: &mut TestAppContext) {
        let place = |id: &str, key: &str| {
            let command = super::find(id).unwrap();
            cx.update(|cx| super::context(key, command, cx))
        };
        assert_eq!(place("betterletter::Archive", "e"), Some(super::LETTERS));
        assert_eq!(place("betterletter::Trash", "backspace"), Some(super::LETTERS));
        assert_eq!(place("betterletter::Reply", "secondary-r"), super::MAIL);
        assert_eq!(place("betterletter::ForwardMessage", "f"), Some(super::LETTERS));
        assert_eq!(place("betterletter::NewMessage", "secondary-n"), None);
    }
}
