//! What the sidebar lists, in which order, and what each row takes in.

use std::collections::{HashMap, HashSet};

use betterletter_core::{AccountId, Color, Folder, FolderId, Place, Role as Purpose};
use gpui_kit::component::{Icon, IconName};
use gpui_kit::{App, ElementId, SharedString};

use crate::acts::Act;
use crate::post::Post;
use crate::settings::Settings;
use crate::tr;
use crate::ui::icons::{AppIcon, filled};

/// A row that hides or shows those under it.
#[derive(Clone, Debug, PartialEq)]
pub struct Fold {
    pub key: String,
    /// How it is until the user touches it.
    pub starts: bool,
    pub folded: bool,
}

impl Fold {
    fn new(key: impl Into<String>, starts: bool, cx: &App) -> Fold {
        let key = key.into();
        let folded = cx.global::<Settings>().is_folded(&key, starts);
        Fold { key, starts, folded }
    }

    /// The one of a folder with others inside.
    pub fn of(folder: FolderId, cx: &App) -> Fold {
        Fold::new(format!("folder-{folder}"), false, cx)
    }
}

/// A row that opens a place.
#[derive(Clone)]
pub struct Spot {
    pub place: Place,
    pub icon: Icon,
    pub tint: Option<Color>,
    pub name: SharedString,
    pub count: u32,
    /// Its count matters most: the inbox.
    pub loud: bool,
    pub depth: usize,
    pub folder: Option<FolderId>,
    /// False for a name that only holds other folders.
    pub open: bool,
    pub fold: Option<Fold>,
    /// Listed among the favourites.
    pub favourite: bool,
    /// For a folder among those of its account.
    pub stand: Option<Stand>,
}

/// Where a folder stands in its account.
#[derive(Clone, Debug, PartialEq)]
pub struct Stand {
    pub account: AccountId,
    /// The folders it is in, the nearest first.
    pub over: Vec<FolderId>,
    /// One of the usual mailboxes, which keep their places.
    pub fixed: bool,
    /// Can have folders inside.
    pub nests: bool,
}

#[derive(Clone)]
pub enum Heading {
    Favourites,
    Smart,
    /// Mailboxes that are only on this computer.
    Local,
    Account {
        id: AccountId,
        name: SharedString,
    },
    /// The heading over the folders of the only account.
    Folders,
}

/// What makes a row the same one after a change.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Key {
    Place(Place, bool),
    Outbox,
    Heading(Option<AccountId>, &'static str),
}

impl From<&Key> for ElementId {
    fn from(key: &Key) -> ElementId {
        format!("{key:?}").into()
    }
}

#[derive(Clone)]
#[allow(clippy::large_enum_variant, reason = "nearly all rows are places")]
pub enum Row {
    Spot(Spot),
    Outbox { count: usize, stuck: bool },
    Heading(Heading),
}

impl Heading {
    pub fn name_and_fold(&self, cx: &App) -> (SharedString, Option<Fold>) {
        match self {
            Heading::Favourites => (tr!("sidebar.favourites"), Some(Fold::new("favourites", false, cx))),
            Heading::Smart => (tr!("sidebar.smart"), Some(Fold::new("smart", false, cx))),
            Heading::Local => (tr!(crate::here_or("place.local", "place.local_here")), Some(Fold::new("local", false, cx))),
            Heading::Account { id, name } => (name.clone(), Some(Fold::new(format!("account-{id}"), false, cx))),
            Heading::Folders => (tr!("sidebar.folders"), None),
        }
    }
}

impl Row {
    pub fn key(&self) -> Key {
        match self {
            Row::Spot(spot) => Key::Place(spot.place.clone(), spot.favourite),
            Row::Outbox { .. } => Key::Outbox,
            Row::Heading(Heading::Account { id, .. }) => Key::Heading(Some(*id), "account"),
            Row::Heading(Heading::Favourites) => Key::Heading(None, "favourites"),
            Row::Heading(Heading::Smart) => Key::Heading(None, "smart"),
            Row::Heading(Heading::Local) => Key::Heading(None, "local"),
            Row::Heading(Heading::Folders) => Key::Heading(None, "folders"),
        }
    }

    pub fn place(&self) -> Option<&Place> {
        match self {
            Row::Spot(spot) if spot.open => Some(&spot.place),
            _ => None,
        }
    }

    /// Whether the user can drag the row somewhere.
    pub fn moves(&self) -> bool {
        match self {
            Row::Spot(spot) => spot.open && !matches!(spot.place, Place::Search { .. }),
            Row::Heading(heading) => matches!(heading, Heading::Account { .. }),
            Row::Outbox { .. } => false,
        }
    }

    /// What hides or shows the rows under it.
    pub fn fold(&self, cx: &App) -> Option<Fold> {
        match self {
            Row::Spot(spot) => spot.fold.clone(),
            Row::Heading(heading) => heading.name_and_fold(cx).1,
            Row::Outbox { .. } => None,
        }
    }
}

pub fn icon_of(role: Option<Purpose>) -> Icon {
    match role {
        Some(Purpose::Inbox) => IconName::Inbox.into(),
        Some(Purpose::Drafts) => AppIcon::FilePenLine.into(),
        Some(Purpose::Sent) => AppIcon::Send.into(),
        Some(Purpose::Archive) => AppIcon::Archive.into(),
        Some(Purpose::Junk) => AppIcon::OctagonAlert.into(),
        Some(Purpose::Trash) => AppIcon::Trash.into(),
        Some(Purpose::All) => AppIcon::Mails.into(),
        Some(Purpose::View | Purpose::Opened) | None => IconName::Folder.into(),
    }
}

/// How a place shows wherever places are listed.
pub fn spot(place: Place, post: &Post, cx: &App) -> Spot {
    let role = post.role_of(&place);
    let folder = match &place {
        Place::Folder(id) => Some(*id),
        _ => None,
    };
    let (icon, tint): (Icon, _) = match &place {
        Place::Flagged(None) => (AppIcon::Flag.into(), None),
        Place::Flagged(Some(color)) => (filled(AppIcon::Flag), Some(*color)),
        Place::Vip(None) => (IconName::Star.into(), None),
        Place::Vip(Some(_)) => (IconName::User.into(), None),
        Place::Reminders => (AppIcon::AlarmClock.into(), None),
        Place::Smart(_) => (AppIcon::FolderCog.into(), None),
        Place::Search { .. } => (IconName::Search.into(), None),
        Place::Several(_) => (AppIcon::Layers.into(), None),
        Place::Role(_) | Place::Folder(_) => (icon_of(role), None),
    };
    // What is unread in these is no news.
    let quiet = matches!(role, Some(Purpose::Sent | Purpose::Archive | Purpose::Trash | Purpose::All));
    Spot {
        icon,
        tint,
        name: post.name(&place, cx).into(),
        count: if quiet { 0 } else { post.count(&place) },
        loud: role == Some(Purpose::Inbox),
        depth: 0,
        folder,
        open: folder.is_none_or(|id| post.folder(id).is_some_and(|folder| folder.selectable)),
        fold: None,
        favourite: false,
        stand: None,
        place,
    }
}

/// Folders, each with those over it, the nearest first. The usual ones stand at the top, wherever the server keeps them,
/// and nothing is over them.
pub fn nested<'a>(folders: &[&'a Folder]) -> Vec<(&'a Folder, Vec<&'a Folder>)> {
    let by_id: HashMap<FolderId, &'a Folder> = folders.iter().map(|folder| (folder.id, *folder)).collect();
    let parent = |folder: &&'a Folder| folder.parent.filter(|_| folder.role.is_none()).and_then(|id| by_id.get(&id).copied());
    folders.iter().map(|folder| (*folder, std::iter::successors(parent(folder), parent).take(20).collect())).collect()
}

/// The folders of an account, those inside others under them, without what is folded away.
fn tree(folders: &[&Folder], post: &Post, cx: &App) -> Vec<Row> {
    let nested = nested(folders);
    let holders: HashSet<FolderId> = nested.iter().filter_map(|(_, over)| Some(over.first()?.id)).collect();
    let mut rows = Vec::new();
    for (folder, over) in &nested {
        if over.iter().any(|over| Fold::of(over.id, cx).folded) {
            continue;
        }
        let fold = holders.contains(&folder.id).then(|| Fold::of(folder.id, cx));
        let stand = Stand { account: folder.account, over: over.iter().map(|over| over.id).collect(), fixed: folder.role.is_some(), nests: folder.nests };
        rows.push(Row::Spot(Spot { depth: over.len(), fold, stand: Some(stand), ..spot(Place::Folder(folder.id), post, cx) }));
    }
    rows
}

pub fn rows(post: &Post, cx: &App) -> Vec<Row> {
    let settings = cx.global::<Settings>();
    let mut rows = Vec::new();
    let any = !post.accounts.is_empty();
    let has = |role: Purpose| post.folders.iter().any(|folder| folder.role == Some(role));
    let of = |place: Place| spot(place, post, cx);
    if any {
        rows.push(Row::Spot(of(Place::Role(Purpose::Inbox))));
        let vips: Vec<&betterletter_core::store::Sender> = post.vips().collect();
        if !vips.is_empty() {
            let fold = Fold::new("vips", true, cx);
            let folded = fold.folded;
            rows.push(Row::Spot(Spot { fold: Some(fold), ..of(Place::Vip(None)) }));
            if !folded {
                rows.extend(vips.iter().map(|vip| Row::Spot(Spot { depth: 1, ..of(Place::Vip(Some(vip.address.email.clone()))) })));
            }
        }
        // One colour alone says no more than the mailbox itself.
        let fold = (post.colors.len() > 1).then(|| Fold::new("flags", true, cx));
        let folded = fold.as_ref().is_none_or(|fold| fold.folded);
        rows.push(Row::Spot(Spot { fold, ..of(Place::Flagged(None)) }));
        if !folded {
            rows.extend(post.colors.iter().map(|(color, _)| Row::Spot(Spot { depth: 1, ..of(Place::Flagged(Some(*color))) })));
        }
        if post.count(&Place::Reminders) > 0 {
            rows.push(Row::Spot(of(Place::Reminders)));
        }
        rows.push(Row::Spot(of(Place::Role(Purpose::Drafts))));
        rows.push(Row::Spot(of(Place::Role(Purpose::Sent))));
    }
    let waiting = post.stuck(cx);
    if waiting > 0 {
        rows.push(Row::Outbox { count: waiting, stuck: post.outbox.iter().any(|outgoing| outgoing.error.is_some()) });
    }
    if any {
        rows.extend([Purpose::Archive, Purpose::All, Purpose::Junk, Purpose::Trash].into_iter().filter(|role| has(*role)).map(|role| Row::Spot(of(Place::Role(role)))));
    }
    let section = |rows: &mut Vec<Row>, heading: Heading, inside: Vec<Row>| {
        let folded = heading.name_and_fold(cx).1.is_some_and(|fold| fold.folded);
        rows.push(Row::Heading(heading));
        if !folded {
            rows.extend(inside);
        }
    };
    let favourites: Vec<Row> = settings.favourites.iter().filter(|place| post.has(place)).map(|place| Row::Spot(Spot { favourite: true, ..of(place.clone()) })).collect();
    if !favourites.is_empty() {
        section(&mut rows, Heading::Favourites, favourites);
    }
    if any {
        section(&mut rows, Heading::Smart, post.smarts.iter().map(|smart| Row::Spot(of(Place::Smart(smart.id)))).collect());
    }
    let own = |account: AccountId| post.folders.iter().filter(|folder| folder.account == account && folder.role != Some(Purpose::View)).collect::<Vec<_>>();
    if let Some(local) = post.local() {
        let folders = tree(&own(local.id), post, cx);
        if !folders.is_empty() {
            section(&mut rows, Heading::Local, folders);
        }
    }
    if let [account] = post.accounts.as_slice() {
        // The usual folders are at the top already; here they only show for what is in them.
        let folders = own(account.id);
        let others: Vec<Row> = tree(&folders, post, cx).into_iter().filter(|row| !matches!(row, Row::Spot(Spot { fold: None, stand: Some(Stand { fixed: true, .. }), .. }))).collect();
        if folders.iter().any(|folder| folder.role.is_none()) {
            section(&mut rows, Heading::Folders, others);
        }
    } else {
        for account in &post.accounts {
            section(&mut rows, Heading::Account { id: account.id, name: account.title().to_string().into() }, tree(&own(account.id), post, cx));
        }
    }
    rows
}

/// What a drop on a place does; None for places that take nothing in.
pub fn taken_in(place: &Place, post: &Post) -> Option<Act> {
    let role = match place {
        Place::Flagged(color) => return Some(Act::Flag(Some(color.unwrap_or_default()))),
        Place::Role(role) => *role,
        Place::Folder(id) => match post.folder(*id)?.role {
            Some(Purpose::Drafts | Purpose::View) => return None,
            _ => return Some(Act::Move(*id)),
        },
        Place::Vip(_) | Place::Reminders | Place::Smart(_) | Place::Several(_) | Place::Search { .. } => return None,
    };
    match role {
        Purpose::Inbox => Some(Act::Inbox),
        Purpose::Archive => Some(Act::Archive),
        Purpose::Junk => Some(Act::Junk),
        Purpose::Trash => Some(Act::Trash),
        Purpose::Drafts | Purpose::Sent | Purpose::All | Purpose::View | Purpose::Opened => None,
    }
}
