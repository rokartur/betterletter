//! What the user chose, in `settings.json` beside the mail. A global: views read it as they draw, and `change` saves it
//! and redraws every window.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use betterletter_core::engine::Options;
use betterletter_core::{Category, Color, Place, Sort, oauth};
use gpui_kit::{App, Global};
use rust_i18n::t;
use serde::{Deserialize, Serialize};

use crate::post::Post;

const FILE: &str = "settings.json";

/// The sizes the text of messages comes in, 1.0 being the usual one.
pub const SIZES: [f32; 11] = [0.75, 0.85, 1., 1.1, 1.25, 1.4, 1.6, 1.8, 2., 2.4, 3.];
/// Those the lines of the list come in; larger ones would leave no room for the words.
pub const LIST_SIZES: &[f32] = SIZES.split_at(9).0;
/// How many lines of the text a line of the list shows at most.
const PREVIEW: u8 = 5;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Appearance {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Language {
    #[default]
    System,
    English,
    Polish,
}

impl Language {
    pub fn code(self) -> &'static str {
        match self {
            Language::English => "en",
            Language::Polish => "pl",
            Language::System => system_language(),
        }
    }
}

/// When the pictures a message links to load; the sender learns of the reading from them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Pictures {
    /// Only after a click.
    Ask,
    /// By themselves from people the user wrote to or has in the address book.
    #[default]
    Known,
    Always,
}

/// Which new mail is announced.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Notify {
    #[default]
    Inbox,
    Vips,
    /// From people in the address book, or the user wrote to.
    Contacts,
    /// From every mailbox, also where rules put it.
    All,
    Nothing,
}

/// The number on the Dock icon.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Badge {
    #[default]
    Inbox,
    All,
    Nothing,
}

/// Where the conversation stands beside the list.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Layout {
    #[default]
    Side,
    Below,
    /// Nowhere: a double click opens it in a window of its own.
    Hidden,
}

/// A column of the compact list.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Column {
    /// Who wrote, or among sent mail who got it.
    People,
    /// Which of the user's addresses it came to.
    To,
    Subject,
    Files,
    Mailbox,
    Account,
    Size,
    Date,
}

impl Column {
    /// In the order they stand in until the user moves them.
    pub const ALL: [Column; 8] = [Column::People, Column::To, Column::Subject, Column::Files, Column::Mailbox, Column::Account, Column::Size, Column::Date];

    /// How wide it is until the user pulls at its edge. The subject takes what the others leave.
    pub fn usual(self) -> f32 {
        match self {
            Column::People => 160.,
            Column::To => 150.,
            Column::Subject => 0.,
            Column::Files => 30.,
            Column::Mailbox | Column::Account => 110.,
            Column::Size => 70.,
            Column::Date => 84.,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reading {
    /// Marked as read after so many tenths of a second in view.
    After(u32),
    #[default]
    Soon,
    ByHand,
}

impl Reading {
    /// How long a message is in view before it counts as read; None for never by itself.
    pub fn delay(self) -> Option<Duration> {
        match self {
            Reading::Soon => Some(Duration::from_millis(500)),
            Reading::After(tenths) => Some(Duration::from_millis(u64::from(tenths) * 100)),
            Reading::ByHand => None,
        }
    }
}

/// Where a swipe, the button on a line and the one on a notification put a message; the backspace key always means the
/// trash.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Discard {
    #[default]
    Trash,
    Archive,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Spelling {
    #[default]
    Typing,
    /// The composer asks before it sends a text with mistakes.
    Sending,
    Never,
}

/// When the page behind a link in a message is asked for its title and its picture.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Previews {
    Never,
    #[default]
    Asked,
    Always,
}

/// A copy of everything the user sends, to the user.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SelfCopy {
    #[default]
    No,
    Cc,
    Bcc,
}

/// How large pictures leave: as they are, or no longer than this many pixels on their longer side.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PictureSize {
    #[default]
    Actual,
    Large,
    Medium,
    Small,
}

impl PictureSize {
    pub const ALL: [PictureSize; 4] = [PictureSize::Actual, PictureSize::Large, PictureSize::Medium, PictureSize::Small];

    pub fn edge(self) -> Option<u32> {
        match self {
            PictureSize::Actual => None,
            PictureSize::Large => Some(1280),
            PictureSize::Medium => Some(640),
            PictureSize::Small => Some(320),
        }
    }
}

pub fn picture_size_name(size: PictureSize) -> String {
    t!(match size {
        PictureSize::Actual => "size.actual",
        PictureSize::Large => "size.large",
        PictureSize::Medium => "size.medium",
        PictureSize::Small => "size.small",
    })
    .to_string()
}

/// When a downloaded file the user never changed is removed from the downloads.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tidy {
    #[default]
    Never,
    /// With the message it came in.
    WithMessage,
    OnQuit,
}

/// A place sorted another way than by date, newest first.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sorted {
    pub place: Place,
    pub sort: Sort,
    #[serde(default)]
    pub ascending: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub appearance: Appearance,
    pub language: Language,
    /// One of `ui::icons::LOOKS`.
    pub icon: String,
    /// What the engine does by itself: how often it checks, the junk filter, blocked and muted mail.
    pub engine: Options,

    pub notify: Notify,
    /// A system sound's name, or empty for none.
    pub sound: String,
    /// Sending, and a check that failed, have a sound too.
    pub sounds: bool,
    pub badge: Badge,
    /// Where attachments are saved; the system's downloads when None.
    pub downloads: Option<PathBuf>,
    pub tidy: Tidy,
    /// A search in all mailboxes looks here too.
    pub search_junk: bool,
    pub search_trash: bool,

    pub pictures: Pictures,
    /// How many lines of the text a line of the list shows, up to `PREVIEW`.
    pub preview: u8,
    pub avatars: bool,
    /// Marks mail sent to the user by name: To or Cc.
    pub addressed: bool,
    pub sizes: bool,
    pub bold_unread: bool,
    /// The list shows conversations rather than single messages.
    pub conversations: bool,
    /// A conversation shows its messages from other mailboxes too.
    pub related: bool,
    pub newest_first: bool,
    pub discard: Discard,
    pub reading: Reading,
    /// Header fields shown with the details of a message, besides the usual ones.
    pub headers: Vec<String>,
    /// Only names, no addresses, where a message lists people.
    pub short_names: bool,
    pub layout: Layout,
    /// The list has one line for each conversation, in columns, instead of blocks of a few lines.
    pub compact: bool,
    /// The columns of the compact list from the left, and those of another width than the usual one.
    pub columns: Vec<Column>,
    pub column_widths: BTreeMap<Column, f32>,
    pub categories: bool,
    /// The category the inbox opened last; None for all mail.
    pub category: Option<Category>,
    /// The size of message text, 1.0 being the usual one.
    pub zoom: f32,
    /// The size of the texts of the list.
    pub list_text: f32,
    /// Families of fonts for the list, for messages and for what is set in one width; the app's own when empty.
    pub list_font: String,
    pub text_font: String,
    pub fixed_font: String,
    /// Plain text is shown in the font of one width.
    pub fixed_plain: bool,
    /// Quoted text has a colour for each level.
    pub quote_colors: bool,

    /// New messages are written as plain text.
    pub plain: bool,
    /// Answers use the format of what they answer.
    pub same_format: bool,
    pub spelling: Spelling,
    /// The grammar is read along with the spelling.
    pub grammar: bool,
    pub self_copy: SelfCopy,
    /// The endings of the addresses at the user's work; others stand out when writing.
    pub own_domains: Vec<String>,
    /// Looks into the address book of this computer; None until the user said yes or no.
    pub contacts: Option<bool>,
    /// The people of a group one writes to see each other's addresses.
    pub open_groups: bool,
    /// Looks for a new version by itself, and puts it in place when the app ends.
    pub updates: bool,
    /// Takes versions meant for trying too.
    pub betas: bool,
    /// How many seconds a sent message waits, so that it can be taken back.
    pub undo_send: u32,
    /// Answers carry the text they answer.
    pub quote: bool,
    /// Only the selected part of it, when some is selected.
    pub quote_selected: bool,
    /// Quoted text goes one level in.
    pub quote_level: bool,
    pub signature_above: bool,
    pub link_previews: Previews,
    /// Messages are signed when there is a certificate for the address they come from, and encrypted when there is one
    /// for everybody who gets them.
    pub sign: bool,
    pub encrypt: bool,
    /// The bar for the looks of the text is open in the composer.
    pub looks: bool,
    pub picture_size: PictureSize,
    /// The account new messages start from; None for that of the open mailbox.
    pub writes_from: Option<i64>,

    /// What the user calls the colours of the flags.
    pub flag_names: BTreeMap<Color, String>,
    /// The colour the flag button gives: the one last used.
    pub flag: Color,

    /// Where the window was: x, y, width and height.
    pub window: Option<[f32; 4]>,
    pub sidebar: bool,
    pub sidebar_width: f32,
    pub list_width: f32,
    /// How wide it is when it is compact: columns need more room.
    pub compact_width: f32,
    /// How high the list is over the conversation.
    pub list_height: f32,
    /// Sections of the sidebar that are folded, by their names there.
    pub folded: BTreeSet<String>,
    /// Those of them that start folded and the user opened.
    pub unfolded: BTreeSet<String>,
    pub favourites: Vec<Place>,
    pub sorted: Vec<Sorted>,

    /// The program the user registered with the provider, for signing in without a password.
    pub google: oauth::App,
    pub microsoft: oauth::App,
    /// What is done once in the life of the app is done: the first smart mailbox.
    pub settled_in: bool,
    /// The user went on without an account: mailboxes on this computer are all there is.
    pub without_account: bool,
    #[serde(skip)]
    home: PathBuf,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            appearance: Appearance::default(),
            language: Language::default(),
            icon: crate::ui::icons::LOOKS[0].0.into(),
            engine: Options::default(),
            notify: Notify::default(),
            sound: "Pop".into(),
            sounds: true,
            badge: Badge::default(),
            downloads: None,
            tidy: Tidy::default(),
            search_junk: false,
            search_trash: false,
            pictures: Pictures::default(),
            preview: 1,
            avatars: false,
            addressed: false,
            sizes: false,
            bold_unread: true,
            conversations: true,
            related: true,
            newest_first: false,
            discard: Discard::default(),
            reading: Reading::default(),
            headers: Vec::new(),
            short_names: true,
            layout: Layout::default(),
            compact: false,
            columns: vec![Column::People, Column::Subject, Column::Files, Column::Mailbox, Column::Account, Column::Size, Column::Date],
            column_widths: BTreeMap::new(),
            categories: true,
            category: None,
            zoom: 1.,
            list_text: 1.,
            list_font: String::new(),
            text_font: String::new(),
            fixed_font: String::new(),
            fixed_plain: false,
            quote_colors: true,
            plain: false,
            same_format: true,
            spelling: Spelling::default(),
            grammar: true,
            self_copy: SelfCopy::default(),
            own_domains: Vec::new(),
            contacts: None,
            open_groups: true,
            updates: true,
            // Whoever has a beta wants the next one.
            betas: crate::update::CURRENT.contains('-'),
            undo_send: 10,
            quote: true,
            quote_selected: true,
            quote_level: true,
            signature_above: true,
            link_previews: Previews::default(),
            sign: true,
            encrypt: false,
            looks: true,
            picture_size: PictureSize::default(),
            writes_from: None,
            flag_names: BTreeMap::new(),
            flag: Color::Red,
            window: None,
            sidebar: true,
            sidebar_width: 240.,
            list_width: 360.,
            compact_width: 520.,
            list_height: 300.,
            folded: BTreeSet::new(),
            unfolded: BTreeSet::new(),
            favourites: Vec::new(),
            sorted: Vec::new(),
            google: oauth::App::default(),
            microsoft: oauth::App::default(),
            settled_in: false,
            without_account: false,
            home: PathBuf::new(),
        }
    }
}

impl Global for Settings {}

impl Settings {
    /// The settings in `home`; a broken file is reported and leaves the defaults in place.
    pub fn read(home: &Path) -> Settings {
        let file = home.join(FILE);
        let settings = read_json(&file).unwrap_or_else(|error| {
            eprintln!("betterletter: {error}");
            // The next change writes the file anew; what a slip of the hand broke in it stays to be read.
            let _ = std::fs::copy(&file, file.with_extension("json.broken"));
            None
        });
        Settings { home: home.to_path_buf(), ..settings.unwrap_or_default() }.within_bounds()
    }

    /// The file can be written by hand too: every size is one of those there are.
    fn within_bounds(mut self) -> Settings {
        let nearest = |size: f32, sizes: &[f32]| sizes.iter().copied().min_by(|one, other| (one - size).abs().total_cmp(&(other - size).abs())).unwrap_or(1.);
        self.zoom = nearest(self.zoom, &SIZES);
        self.list_text = nearest(self.list_text, LIST_SIZES);
        self.preview = self.preview.min(PREVIEW);
        self
    }

    /// The sort of a place and whether it goes up.
    pub fn sort(&self, place: &Place) -> (Sort, bool) {
        self.sorted.iter().find(|sorted| sorted.place == *place).map_or((Sort::Date, false), |sorted| (sorted.sort, sorted.ascending))
    }

    pub fn set_sort(&mut self, place: &Place, sort: Sort, ascending: bool) {
        self.sorted.retain(|sorted| sorted.place != *place);
        if (sort, ascending) != (Sort::Date, false) {
            self.sorted.push(Sorted { place: place.clone(), sort, ascending });
        }
    }

    /// Whether a section of the sidebar is folded; `starts` says how it is until the user touches it.
    pub fn is_folded(&self, section: &str, starts: bool) -> bool {
        if starts { !self.unfolded.contains(section) } else { self.folded.contains(section) }
    }

    pub fn fold(&mut self, section: &str, starts: bool) {
        let kept = if starts { &mut self.unfolded } else { &mut self.folded };
        if !kept.remove(section) {
            kept.insert(section.to_string());
        }
    }

    /// Shows a column of the compact list, where it usually stands among the others, or takes it away. The subject stays.
    pub fn toggle_column(&mut self, column: Column) {
        if let Some(at) = self.columns.iter().position(|own| *own == column) {
            if column != Column::Subject {
                self.columns.remove(at);
            }
            return;
        }
        let at = self.columns.iter().position(|own| *own > column).unwrap_or(self.columns.len());
        self.columns.insert(at, column);
    }

    pub fn flag_name(&self, color: Color) -> String {
        match self.flag_names.get(&color) {
            Some(name) => name.clone(),
            None => t!(match color {
                Color::Red => "flag.red",
                Color::Orange => "flag.orange",
                Color::Yellow => "flag.yellow",
                Color::Green => "flag.green",
                Color::Blue => "flag.blue",
                Color::Purple => "flag.purple",
                Color::Gray => "flag.gray",
            })
            .to_string(),
        }
    }

    /// What the engine goes by, with the words it puts into mail in the user's language.
    pub fn options(&self) -> Options {
        let language = self.language.code();
        Options { forward_intro: t!("rule.forward_intro", locale = language).to_string(), draft_note: t!("compose.draft_note", locale = language).to_string(), ..self.engine.clone() }
    }

    /// The client IDs to sign in with: the user's own, else those the app was built with.
    pub fn apps(&self) -> betterletter_core::engine::Apps {
        let own = |app: &oauth::App, id: Option<&str>, secret: Option<&str>| match app.id.trim() {
            "" => id.filter(|id| !id.is_empty()).map(|id| oauth::App { id: id.into(), secret: secret.unwrap_or_default().into() }),
            id => Some(oauth::App { id: id.into(), secret: app.secret.trim().into() }),
        };
        betterletter_core::engine::Apps {
            google: own(&self.google, option_env!("BETTERLETTER_GOOGLE_CLIENT_ID"), option_env!("BETTERLETTER_GOOGLE_CLIENT_SECRET")),
            microsoft: own(&self.microsoft, option_env!("BETTERLETTER_MICROSOFT_CLIENT_ID"), None),
        }
    }
}

/// Changes the settings, saves them and redraws every window with them. The engine learns of what is meant for it.
pub fn change(cx: &mut App, change: impl FnOnce(&mut Settings)) {
    let mut settings = cx.global::<Settings>().clone();
    change(&mut settings);
    let old = cx.global::<Settings>();
    if settings == *old {
        return;
    }
    let (options, apps) = (settings.options() != old.options(), settings.apps() != old.apps());
    if let Some(post) = Post::try_of(cx).filter(|_| options || apps) {
        let engine = &post.read(cx).engine;
        if options {
            engine.set_options(settings.options());
        }
        if apps {
            engine.set_apps(settings.apps());
        }
    }
    let path = settings.home.join(FILE);
    if !settings.home.as_os_str().is_empty()
        && let Err(error) = write_json(&path, &settings)
    {
        eprintln!("betterletter: {error}");
    }
    let looks = settings.appearance != old.appearance || settings.fixed_font != old.fixed_font;
    if settings.icon != old.icon {
        crate::notify::set_icon(&settings.icon);
    }
    rust_i18n::set_locale(settings.language.code());
    cx.set_global(settings);
    cx.refresh_windows();
    if looks {
        // Later: the window the change comes from is still in use.
        cx.defer(|cx| {
            crate::ui::theme::renew(cx);
            for window in cx.windows() {
                let _ = window.update(cx, |_, window, cx| crate::ui::theme::apply_mode(window, cx));
            }
        });
    }
}

/// None when there is no such file.
pub fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<Option<T>, String> {
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map(Some).map_err(|error| format!("{}: {error}", path.display())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("{}: {error}", path.display())),
    }
}

/// Writes beside `path` first, so that a crash leaves the old file and not half of the new one.
pub fn write_json(path: &Path, value: &impl Serialize) -> Result<(), String> {
    let failed = |error: std::io::Error| format!("{}: {error}", path.display());
    let beside = path.with_extension("json.new");
    std::fs::write(&beside, serde_json::to_vec_pretty(value).expect("settings serialize")).map_err(failed)?;
    std::fs::rename(&beside, path).map_err(failed)
}

#[cfg(target_os = "macos")]
fn system_language() -> &'static str {
    let languages = objc2_foundation::NSLocale::preferredLanguages();
    if languages.firstObject().is_some_and(|first| first.to_string().starts_with("pl")) { "pl" } else { "en" }
}

#[cfg(not(target_os = "macos"))]
fn system_language() -> &'static str {
    let set = ["LC_ALL", "LC_MESSAGES", "LANG"].into_iter().find_map(|name| std::env::var(name).ok().filter(|value| !value.is_empty()));
    if set.is_some_and(|value| value.starts_with("pl")) { "pl" } else { "en" }
}

#[cfg(test)]
mod tests {
    use betterletter_core::{Place, Role, Sort};

    use super::{Appearance, Column, Settings, read_json, write_json};

    #[test]
    fn a_file_with_a_few_keys_keeps_the_other_defaults() {
        let settings: Settings = serde_json::from_str(r#"{"appearance": "dark", "something_newer": 1}"#).unwrap();
        assert_eq!((settings.appearance, settings.undo_send, settings.sidebar), (Appearance::Dark, 10, true));
    }

    #[test]
    fn what_is_written_is_read_back() {
        let path = std::env::temp_dir().join(format!("betterletter-settings-{}.json", std::process::id()));
        assert_eq!(read_json::<Settings>(&path), Ok(None));
        write_json(&path, &Settings { undo_send: 30, ..Settings::default() }).unwrap();
        assert_eq!(read_json::<Settings>(&path).unwrap().unwrap().undo_send, 30);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn a_size_written_by_hand_is_one_of_those_there_are() {
        let read = |text: &str| serde_json::from_str::<Settings>(text).unwrap().within_bounds();
        let settings = read(r#"{"zoom": 1.45, "list_text": 15, "preview": 40}"#);
        assert_eq!((settings.zoom, settings.list_text, settings.preview), (1.4, 2., 5));
        assert_eq!(read("{}"), Settings::default());
    }

    #[test]
    fn a_place_remembers_how_it_is_sorted() {
        let mut settings = Settings::default();
        let sent = Place::Role(Role::Sent);
        settings.set_sort(&sent, Sort::Size, false);
        settings.set_sort(&Place::Vip(Some("ola@example.com".into())), Sort::From, true);
        let read: Settings = serde_json::from_str(&serde_json::to_string(&settings).unwrap()).unwrap();
        assert_eq!((read.sort(&sent), read.sort(&Place::Role(Role::Inbox))), ((Sort::Size, false), (Sort::Date, false)));
        settings.set_sort(&sent, Sort::Date, false);
        assert_eq!(settings.sorted.len(), 1);
    }

    #[test]
    fn a_column_comes_back_where_it_was() {
        use Column::*;
        let mut settings = Settings { compact: true, ..Settings::default() };
        for column in [Files, Subject, Date] {
            settings.toggle_column(column);
        }
        assert_eq!(settings.columns, [People, Subject, Mailbox, Account, Size], "the subject stays");
        settings.column_widths.insert(People, 220.);
        let mut read: Settings = serde_json::from_str(&serde_json::to_string(&settings).unwrap()).unwrap();
        assert_eq!(read, settings);
        for column in [Date, To, Files] {
            read.toggle_column(column);
        }
        assert_eq!(read.columns, Column::ALL);
    }

    #[test]
    fn sections_fold_both_ways() {
        let mut settings = Settings::default();
        assert!(settings.is_folded("flags", true) && !settings.is_folded("smart", false));
        settings.fold("flags", true);
        settings.fold("smart", false);
        assert!(!settings.is_folded("flags", true) && settings.is_folded("smart", false));
        settings.fold("flags", true);
        assert!(settings.is_folded("flags", true));
    }
}
