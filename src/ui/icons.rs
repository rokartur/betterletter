//! One family of icons for the whole app: Lucide, in the weight of the text beside it. The kit's own controls load theirs
//! through here as well, so that no line on the screen is heavier than another.

use std::borrow::Cow;

use gpui_kit::component::{Icon, IconNamed};
use gpui_kit::{AssetSource, Result, SharedString};

/// The line Lucide draws with, two units of a picture of 24, and the one that goes with text of 13 px.
const HEAVY: &str = "stroke-width=\"2\"";
const LINE: &str = "stroke-width=\"1.75\"";

/// What the path of an icon ends with that is to be drawn full of its colour.
const FILLED: &str = "-filled.svg";

/// An icon full of its colour: a mark that is set, like a flag, against the outline of one to be set.
pub fn filled(icon: impl IconNamed) -> Icon {
    Icon::empty().path(icon.path().replace(".svg", FILLED))
}

/// The looks of the icon in the Dock: the text with its name, which the settings keep as well, and its picture by
/// `scripts/dock_icons.py`. The first is that of the bundle.
pub static LOOKS: [(&str, &[u8]); 20] = [
    ("look.ember", include_bytes!("../../assets/dock/ember.webp")),
    ("look.candy", include_bytes!("../../assets/dock/candy.webp")),
    ("look.sunset", include_bytes!("../../assets/dock/sunset.webp")),
    ("look.aurora", include_bytes!("../../assets/dock/aurora.webp")),
    ("look.plum", include_bytes!("../../assets/dock/plum.webp")),
    ("look.ocean", include_bytes!("../../assets/dock/ocean.webp")),
    ("look.meadow", include_bytes!("../../assets/dock/meadow.webp")),
    ("look.tangerine", include_bytes!("../../assets/dock/tangerine.webp")),
    ("look.sorbet", include_bytes!("../../assets/dock/sorbet.webp")),
    ("look.glacier", include_bytes!("../../assets/dock/glacier.webp")),
    ("look.clay", include_bytes!("../../assets/dock/clay.webp")),
    ("look.raspberry", include_bytes!("../../assets/dock/raspberry.webp")),
    ("look.ink", include_bytes!("../../assets/dock/ink.webp")),
    ("look.graphite", include_bytes!("../../assets/dock/graphite.webp")),
    ("look.steel", include_bytes!("../../assets/dock/steel.webp")),
    ("look.silver", include_bytes!("../../assets/dock/silver.webp")),
    ("look.fog", include_bytes!("../../assets/dock/fog.webp")),
    ("look.snow", include_bytes!("../../assets/dock/snow.webp")),
    ("look.linen", include_bytes!("../../assets/dock/linen.webp")),
    ("look.newsprint", include_bytes!("../../assets/dock/newsprint.webp")),
];

pub struct Icons;

impl AssetSource for Icons {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if let Some(name) = path.strip_suffix(FILLED) {
            let outline = self.load(&format!("{name}.svg"))?;
            return Ok(outline.map(|svg| Cow::Owned(String::from_utf8_lossy(&svg).replace("fill=\"none\"", "fill=\"currentColor\"").into_bytes())));
        }
        if let Some((_, picture)) = LOOKS.iter().find(|(look, _)| *look == path) {
            return Ok(Some(Cow::Borrowed(picture)));
        }
        let svg = match Lucide.load(path)? {
            Some(svg) => Some(svg),
            None => gpui_kit::assets::Assets.load(path)?,
        };
        Ok(svg.map(in_weight))
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut paths = Lucide.list(path)?;
        paths.extend(gpui_kit::assets::Assets.list(path)?);
        paths.sort();
        paths.dedup();
        Ok(paths)
    }
}

/// The renderer keeps every drawing, so each is only written anew the first time it is shown at a size.
fn in_weight(svg: Cow<'static, [u8]>) -> Cow<'static, [u8]> {
    match std::str::from_utf8(&svg) {
        Ok(text) if text.contains(HEAVY) => Cow::Owned(text.replace(HEAVY, LINE).into_bytes()),
        _ => svg,
    }
}

/// The icons the kit does not ship by default: `AppIcon` has them under their Lucide names, and the same names embed them.
macro_rules! app_icons {
    ($($name:ident => $file:literal,)+) => {
        gpui_kit::assets::icon_assets!(Lucide, [$($name),+]);

        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum AppIcon {
            $($name),+
        }

        impl AppIcon {
            #[cfg(test)]
            const ALL: &'static [AppIcon] = &[$(AppIcon::$name),+];
        }

        impl IconNamed for AppIcon {
            fn path(self) -> SharedString {
                match self {
                    $(AppIcon::$name => concat!("icons/", $file, ".svg"),)+
                }
                .into()
            }
        }
    };
}

app_icons! {
    Activity => "activity",
    AlarmClock => "alarm-clock",
    AlarmClockCheck => "alarm-clock-check",
    AlarmClockOff => "alarm-clock-off",
    AppWindow => "app-window",
    Archive => "archive",
    ArrowRightFromLine => "arrow-right-from-line",
    ArrowRightLeft => "arrow-right-left",
    ArrowUpDown => "arrow-up-down",
    AtSign => "at-sign",
    BadgeAlert => "badge-alert",
    BadgeCheck => "badge-check",
    BellMinus => "bell-minus",
    BellOff => "bell-off",
    BellRing => "bell-ring",
    Bold => "bold",
    BookA => "book-a",
    BookPlus => "book-plus",
    Bug => "bug",
    CalendarClock => "calendar-clock",
    CalendarPlus => "calendar-plus",
    ChevronsDownUp => "chevrons-down-up",
    Circle => "circle",
    CircleArrowUp => "circle-arrow-up",
    CircleQuestionMark => "circle-question-mark",
    ClipboardPaste => "clipboard-paste",
    ClipboardType => "clipboard-type",
    Clock => "clock",
    Code => "code",
    Columns3 => "columns-3",
    ContactRound => "contact-round",
    Download => "download",
    Eraser => "eraser",
    FaceSlightlySmiling => "face-slightly-smiling",
    FileDown => "file-down",
    FilePenLine => "file-pen-line",
    Flag => "flag",
    FlagOff => "flag-off",
    FolderCog => "folder-cog",
    FolderInput => "folder-input",
    FolderPlus => "folder-plus",
    FolderSync => "folder-sync",
    Forward => "forward",
    Highlighter => "highlighter",
    Image => "image",
    Import => "import",
    Italic => "italic",
    Keyboard => "keyboard",
    Layers => "layers",
    LayoutGrid => "layout-grid",
    LayoutList => "layout-list",
    Link => "link",
    List => "list",
    ListChecks => "list-checks",
    ListChevronsDownUp => "list-chevrons-down-up",
    ListChevronsUpDown => "list-chevrons-up-down",
    ListFilter => "list-filter",
    ListIndentDecrease => "list-indent-decrease",
    ListIndentIncrease => "list-indent-increase",
    ListOrdered => "list-ordered",
    Lock => "lock",
    LockOpen => "lock-open",
    Mail => "mail",
    MailCheck => "mail-check",
    MailClock => "mail-clock",
    MailOpen => "mail-open",
    MailPlus => "mail-plus",
    MailX => "mail-x",
    Mails => "mails",
    MapPin => "map-pin",
    Megaphone => "megaphone",
    MessageCircle => "message-circle",
    MessagesSquare => "messages-square",
    Newspaper => "newspaper",
    OctagonAlert => "octagon-alert",
    Package => "package",
    Paperclip => "paperclip",
    PenTool => "pen-tool",
    Pencil => "pencil",
    Phone => "phone",
    PictureInPicture2 => "picture-in-picture-2",
    Plane => "plane",
    Power => "power",
    Printer => "printer",
    Quote => "quote",
    Reply => "reply",
    ReplyAll => "reply-all",
    Scissors => "scissors",
    Send => "send",
    Share => "share",
    ShieldCheck => "shield-check",
    ShoppingCart => "shopping-cart",
    Signature => "signature",
    SpellCheck => "spell-check",
    SquareDashedText => "square-dashed-text",
    SquarePen => "square-pen",
    Stethoscope => "stethoscope",
    Strikethrough => "strikethrough",
    Table2 => "table-2",
    TextAlignCenter => "text-align-center",
    TextAlignEnd => "text-align-end",
    TextAlignStart => "text-align-start",
    TextQuote => "text-quote",
    TextSearch => "text-search",
    Trash => "trash",
    Type => "type",
    Underline => "underline",
    UserPlus => "user-plus",
    Users => "users",
    Video => "video",
    WifiOff => "wifi-off",
    ZoomIn => "zoom-in",
    ZoomOut => "zoom-out",
}

#[cfg(test)]
mod tests {
    use gpui_kit::AssetSource as _;

    #[test]
    fn draws_every_kit_icon() {
        let kit = gpui_kit::assets::Assets.list("icons/").unwrap();
        assert!(kit.len() > 100);
        for path in kit {
            assert!(super::Icons.load(&path).unwrap().is_some(), "{path} draws nothing");
        }
    }

    #[test]
    fn draws_every_app_icon() {
        for icon in super::AppIcon::ALL {
            let path = gpui_kit::component::IconNamed::path(*icon);
            assert!(super::Icons.load(&path).unwrap().is_some(), "{path} draws nothing");
        }
    }

    #[test]
    fn every_look_has_a_picture_of_its_own_at_the_size_of_the_dock() {
        let pictures: std::collections::HashSet<_> = super::LOOKS.iter().map(|(look, _)| super::Icons.load(look).unwrap().unwrap()).collect();
        assert_eq!(pictures.len(), super::LOOKS.len());
        for picture in pictures {
            let size = imagesize::blob_size(&picture).unwrap();
            assert_eq!((size.width, size.height), (256, 256));
        }
    }

    #[test]
    fn fills_the_marks_that_are_set() {
        for path in ["icons/flag-filled.svg", "icons/star-filled.svg"] {
            let svg = super::Icons.load(path).unwrap().unwrap_or_else(|| panic!("{path} draws nothing"));
            assert!(std::str::from_utf8(&svg).unwrap().contains("fill=\"currentColor\""), "{path} is an outline");
        }
    }

    #[test]
    fn draws_everything_in_one_weight() {
        for path in ["icons/refresh-cw.svg", "icons/trash.svg", "icons/chevron-down.svg"] {
            let svg = super::Icons.load(path).unwrap().unwrap();
            let svg = std::str::from_utf8(&svg).unwrap();
            assert!(svg.contains(super::LINE) && !svg.contains(super::HEAVY), "{path}: {svg}");
        }
    }
}
