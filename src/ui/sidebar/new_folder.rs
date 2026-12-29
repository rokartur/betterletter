//! The dialog that makes a folder: what it is called, and the account or the folder it goes into.

use betterletter_core::{AccountId, Error, Folder, FolderId, Place, Reason};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{IconName, StyledExt as _, h_flex, v_flex};
use gpui_kit::*;

use super::rows::{Heading, icon_of, nested};
use crate::errors::explain;
use crate::post::{Post, account_name, folder_name};
use crate::settings::{self, Settings};
use crate::ui::choice::{Pick, choice};
use crate::ui::dialog::failure;
use crate::ui::icons::AppIcon;
use crate::ui::{self, CONTROL, TEXT};
use crate::{tr, windows};

/// Where a folder can go.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Location {
    /// None is this computer, whose account may still be missing: it comes with its first folder.
    account: Option<AccountId>,
    parent: Option<FolderId>,
}

impl Location {
    /// This computer, beside all accounts.
    pub const HERE: Location = Location { account: None, parent: None };

    pub fn new(account: AccountId, parent: Option<FolderId>, post: &Post) -> Location {
        Location { account: Some(account).filter(|id| post.local().is_none_or(|local| local.id != *id)), parent }
    }
}

/// Every place there is: the accounts, each with its folders under it, and this computer at the end.
fn picks(cx: &App) -> Vec<Pick<Location>> {
    let post = Post::of(cx).read(cx);
    let inside = |account: Option<AccountId>, id: AccountId| {
        let folders: Vec<&Folder> = post.folders.iter().filter(|folder| folder.account == id).collect();
        let shown = nested(&folders).into_iter().filter(|(folder, _)| folder.nests);
        shown.map(|(folder, over)| Pick::Under(Location { account, parent: Some(folder.id) }, folder_name(folder).into(), icon_of(folder.role), over.len())).collect::<Vec<_>>()
    };
    let mut picks = Vec::new();
    for account in &post.accounts {
        picks.push(Pick::With(Location { account: Some(account.id), parent: None }, account_name(account).into(), AppIcon::AtSign.into()));
        picks.extend(inside(Some(account.id), account.id));
        picks.push(Pick::Line);
    }
    picks.push(Pick::With(Location::HERE, tr!(crate::here_or("place.local", "place.local_here")), IconName::HardDrive.into()));
    picks.extend(post.local().map(|local| inside(None, local.id)).unwrap_or_default());
    picks
}

struct NewFolder {
    name: Entity<InputState>,
    location: Location,
    failure: Option<SharedString>,
    _typed: Subscription,
}

impl NewFolder {
    /// Makes it; false while that does not work, which the dialog then says.
    fn save(&mut self, cx: &mut Context<NewFolder>) -> bool {
        let name = self.name.read(cx).value().trim().to_string();
        let engine = Post::of(cx).read(cx).engine.clone();
        let Location { account, parent } = self.location;
        let made = if name.is_empty() { Err(Error::Refused(Reason::NoName.into())) } else { account.map_or_else(|| engine.local(), Ok).and_then(|account| engine.make_folder(account, parent, &name)) };
        match made {
            Ok(folder) => {
                unfold(self.location, cx);
                // The window with the sidebar is the one being drawn, most likely.
                cx.defer(move |cx| windows::in_main(cx, move |betterletter, _, cx| betterletter.reveal(Place::Folder(folder), cx)));
                true
            }
            Err(error) => {
                self.failure = Some(explain(&error).into());
                cx.notify();
                false
            }
        }
    }
}

impl Render for NewFolder {
    fn render(&mut self, window: &mut Window, cx: &mut Context<NewFolder>) -> impl IntoElement {
        let this = cx.weak_entity();
        let location = choice("location", tr!("sidebar.location"), &self.location, picks(cx), move |location, _, cx| {
            let _ = this.update(cx, |this, cx| {
                this.location = location;
                this.failure = None;
                cx.notify();
            });
        });
        let named = |name: SharedString, field: AnyElement| v_flex().gap_1p5().child(div().text_xs().font_medium().child(name)).child(h_flex().child(field));
        v_flex()
            .text_size(TEXT)
            .child(named(tr!("sidebar.folder_name"), ui::input(&self.name).h(CONTROL).aria_label(tr!("sidebar.folder_name")).into_any_element()))
            .child(named(tr!("sidebar.location"), location).pt_4())
            .children(failure(self.failure.clone(), window, cx))
    }
}

/// Opens the folds over a place, so that what was just made there is seen.
fn unfold(Location { account, parent }: Location, cx: &mut App) {
    let post = Post::of(cx).read(cx);
    let heading = match account {
        Some(id) => Heading::Account { id, name: SharedString::default() },
        None => Heading::Local,
    };
    let folders: Vec<&Folder> = post.folders.iter().collect();
    let over =
        parent.and_then(|id| nested(&folders).into_iter().find(|(folder, _)| folder.id == id)).map(|(folder, over)| over.into_iter().chain([folder]).map(|folder| folder.id).collect::<Vec<_>>());
    let folds: Vec<_> = heading.name_and_fold(cx).1.into_iter().chain(over.unwrap_or_default().into_iter().map(|id| super::Fold::of(id, cx))).filter(|fold| fold.folded).collect();
    if !folds.is_empty() {
        settings::change(cx, |settings: &mut Settings| folds.iter().for_each(|fold| settings.fold(&fold.key, fold.starts)));
    }
}

/// Asks for a new folder, at first at `location`.
pub fn open(location: Location, window: &mut Window, cx: &mut App) {
    let editor = cx.new(|cx| {
        let name = cx.new(|cx| InputState::new(window, cx));
        // What was wrong with the last name says nothing about the next.
        let typed = cx.subscribe(&name, |this: &mut NewFolder, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) && this.failure.take().is_some() {
                cx.notify();
            }
        });
        NewFolder { name, location, failure: None, _typed: typed }
    });
    let (own, name) = (editor.clone(), editor.read(cx).name.clone());
    ui::form(
        tr!("sidebar.new_folder_title"),
        tr!("sidebar.create"),
        px(400.),
        editor,
        move |window, cx| name.update(cx, |name, cx| name.focus(window, cx)),
        move |_, cx| own.update(cx, |editor, cx| editor.save(cx)),
        window,
        cx,
    );
}
