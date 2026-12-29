//! Which command does what in the window. A command stands here only while it can do something, so that the menus and
//! the palette leave out what cannot be done now.

use betterletter_core::store::Mark;
use betterletter_core::{Place, Role as Purpose};
use gpui_kit::component::input;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::BetterLetter;
use crate::acts::Act;
use crate::keys::*;
use crate::settings::{self, Layout, SIZES, Settings};
use crate::ui;
use crate::ui::mail_list::{Asking, usual_columns};
use crate::ui::palette::Palette;
use crate::ui::reader::{Answer, Reader};
use crate::ui::sidebar::Location;

/// The next size up or down from `now`.
fn zoomed(now: f32, up: bool) -> f32 {
    let mut sizes = SIZES.into_iter();
    let next = if up { sizes.find(|size| *size > now + 0.01) } else { sizes.rfind(|size| *size < now - 0.01) };
    next.unwrap_or(now)
}

trait Runs: InteractiveElement + Sized {
    /// Runs `run` when the command `A` comes by.
    fn on<A: Action>(self, cx: &mut Context<BetterLetter>, run: impl Fn(&mut BetterLetter, &mut Window, &mut Context<BetterLetter>) + 'static) -> Self {
        self.on_action(cx.listener(move |this, _: &A, window, cx| run(this, window, cx)))
    }

    /// The same for what the reader does.
    fn read<A: Action>(self, cx: &mut Context<BetterLetter>, run: impl Fn(&mut Reader, &mut Window, &mut Context<Reader>) + 'static) -> Self {
        self.on::<A>(cx, move |this, window, cx| this.reader.update(cx, |reader, cx| run(reader, window, cx)))
    }
}

impl<E: InteractiveElement> Runs for E {}

impl BetterLetter {
    pub(super) fn listen(&self, element: Stateful<Div>, cx: &mut Context<BetterLetter>) -> Stateful<Div> {
        let chosen = self.chosen(cx);
        let writing = self.reader.read(cx).is_writing();
        let (some, one) = (!chosen.is_empty() && !writing, chosen.len() == 1 && !writing);
        let place = self.list.read(cx).place().clone();
        let folders = !self.sending && self.only.is_none() && !self.post.read(cx).folders_in(&place).is_empty();
        let main = self.only.is_none();
        element
            .on::<NewMessage>(cx, |this, window, cx| this.new_message(window, cx))
            .on::<CheckMail>(cx, |this, _, cx| this.check_mail(cx))
            .on::<CommandPalette>(cx, |this, window, cx| this.show_palette(Palette::commands, window, cx))
            .on::<GoToMailbox>(cx, |this, window, cx| this.show_palette(Palette::mailboxes, window, cx))
            .on::<ShowShortcuts>(cx, |_, window, cx| ui::shortcuts::show(window, cx))
            .on::<FocusNextPane>(cx, |this, window, cx| this.focus_pane(1, window, cx))
            .on::<FocusPreviousPane>(cx, |this, window, cx| this.focus_pane(-1, window, cx))
            .on::<ZoomIn>(cx, |_, _, cx| settings::change(cx, |settings| settings.zoom = zoomed(settings.zoom, true)))
            .on::<ZoomOut>(cx, |_, _, cx| settings::change(cx, |settings| settings.zoom = zoomed(settings.zoom, false)))
            .on::<ZoomReset>(cx, |_, _, cx| settings::change(cx, |settings| settings.zoom = 1.))
            .on::<ImportMail>(cx, |this, window, cx| this.import(window, cx))
            // Where to look: a window for one conversation passes these on to a whole one.
            .on::<ShowVips>(cx, |this, window, cx| this.go(Place::Vip(None), window, cx))
            .on::<ShowFlagged>(cx, |this, window, cx| this.go(Place::Flagged(None), window, cx))
            .on::<ShowReminders>(cx, |this, window, cx| this.go(Place::Reminders, window, cx))
            .on::<ShowDrafts>(cx, |this, window, cx| this.go(Place::Role(Purpose::Drafts), window, cx))
            .on::<ShowSent>(cx, |this, window, cx| this.go(Place::Role(Purpose::Sent), window, cx))
            .on::<ShowArchive>(cx, |this, window, cx| this.go(Place::Role(Purpose::Archive), window, cx))
            .on::<ShowJunk>(cx, |this, window, cx| this.go(Place::Role(Purpose::Junk), window, cx))
            .on::<ShowTrash>(cx, |this, window, cx| this.go(Place::Role(Purpose::Trash), window, cx))
            .on::<ShowEverything>(cx, |this, window, cx| this.go(Place::Role(Purpose::All), window, cx))
            .on::<ShowOutbox>(cx, |this, window, cx| this.show_outbox(window, cx))
            .on_action(cx.listener(|this, Show(place): &Show, window, cx| this.go(place.clone(), window, cx)))
            // Without a conversation to look in the mail is what there is to search.
            .on::<FindInMessage>(cx, |this, window, cx| {
                if this.sending || !this.reader.update(cx, |reader, cx| reader.find(window, cx)) {
                    window.dispatch_action(Box::new(Search), cx);
                }
            })
            .when(main, |this| self.listen_to_list(this, &place, folders, cx))
            .when(some, |this| self.listen_for_chosen(this, cx))
            .when(one, |this| self.listen_for_one(this, cx))
            .when(self.can_undo(), |this| {
                // Edit > Undo too, when no text field takes it.
                this.on::<UndoChange>(cx, |this, window, cx| this.undo(window, cx)).on::<input::Undo>(cx, |this, window, cx| this.undo(window, cx))
            })
            .when(self.can_redo(), |this| this.on::<RedoChange>(cx, |this, window, cx| this.redo(window, cx)).on::<input::Redo>(cx, |this, window, cx| this.redo(window, cx)))
    }

    /// The commands about the sidebar and the list.
    fn listen_to_list(&self, element: Stateful<Div>, place: &Place, folders: bool, cx: &mut Context<BetterLetter>) -> Stateful<Div> {
        let layout = |layout: Layout| move |_: &mut BetterLetter, _: &mut Window, cx: &mut Context<BetterLetter>| settings::change(cx, move |settings| settings.layout = layout);
        let search = matches!(place, Place::Search { .. });
        element
            .on::<ToggleSidebar>(cx, |this, window, cx| this.toggle_sidebar(window, cx))
            .on::<LayoutSide>(cx, layout(Layout::Side))
            .on::<LayoutBelow>(cx, layout(Layout::Below))
            .on::<LayoutHidden>(cx, layout(Layout::Hidden))
            .on::<ToggleCompact>(cx, |_, _, cx| settings::change(cx, |settings| settings.compact ^= true))
            .when(cx.global::<Settings>().compact, |this| {
                this.on_action(cx.listener(|_, ToggleColumn(column): &ToggleColumn, _, cx| settings::change(cx, |settings| settings.toggle_column(*column))))
                    .on::<UsualColumns>(cx, |_, _, cx| usual_columns(cx))
            })
            .on::<ToggleCategories>(cx, |_, _, cx| settings::change(cx, |settings| settings.categories ^= true))
            .on::<ToggleConversations>(cx, |_, _, cx| settings::change(cx, |settings| settings.conversations ^= true))
            .on::<Search>(cx, |this, window, cx| {
                this.leave_outbox(window, cx);
                this.list.update(cx, |list, cx| list.focus_search(window, cx));
            })
            .on::<NextConversation>(cx, |this, window, cx| this.step(1, window, cx))
            .on::<PreviousConversation>(cx, |this, window, cx| this.step(-1, window, cx))
            .on::<OpenConversation>(cx, |this, window, cx| this.open_chosen(window, cx))
            .when(self.sending, |this| this.on::<Trash>(cx, |this, window, cx| this.outbox.update(cx, |outbox, cx| outbox.delete_shown(window, cx))))
            .on::<NewSmartMailbox>(cx, |_, window, cx| ui::conditions::edit_smart(None, window, cx))
            .on::<EraseJunk>(cx, |this, window, cx| this.erase(Purpose::Junk, window, cx))
            .on::<EraseTrash>(cx, |this, window, cx| this.erase(Purpose::Trash, window, cx))
            .when(!self.sending, |this| {
                this.on::<ToggleFilter>(cx, |this, window, cx| this.list.update(cx, |list, cx| list.toggle_filter(window, cx)))
                    .on_action(cx.listener(|this, SortBy(sort): &SortBy, window, cx| this.list.update(cx, |list, cx| list.sort_by(*sort, window, cx))))
                    .on::<SortUp>(cx, |this, window, cx| this.list.update(cx, |list, cx| list.set_sort(list.listing().sort, true, window, cx)))
                    .on::<SortDown>(cx, |this, window, cx| this.list.update(cx, |list, cx| list.set_sort(list.listing().sort, false, window, cx)))
                    .on::<ReadAll>(cx, |this, window, cx| this.read_here(window, cx))
            })
            .when(!self.sending && !search, |this| {
                this.on::<ToggleFavourite>(cx, |this, _, cx| {
                    let place = this.list.read(cx).place().clone();
                    ui::sidebar::toggle_favourite(&place, cx);
                })
            })
            .on::<NewMailbox>(cx, |this, window, cx| {
                let post = this.post.read(cx);
                let location = this.account_here(cx).map_or(Location::HERE, |account| Location::new(account, None, post));
                ui::sidebar::new_folder(location, window, cx);
            })
            .when(!self.sending && cx.global::<Settings>().conversations, |this| {
                this.on::<UnfoldAll>(cx, |this, window, cx| this.list.update(cx, |list, cx| list.unfold_all(true, window, cx)))
                    .on::<FoldAll>(cx, |this, window, cx| this.list.update(cx, |list, cx| list.unfold_all(false, window, cx)))
                    .on::<UnfoldConversation>(cx, |this, window, cx| this.list.update(cx, |list, cx| list.unfold_chosen(window, cx)))
                    .on::<FoldConversation>(cx, |this, window, cx| this.list.update(cx, |list, cx| list.fold_chosen(window, cx)))
            })
            .when(folders, |this| this.on::<Rebuild>(cx, |this, window, cx| this.rebuild(window, cx)).on::<ExportMailbox>(cx, |this, window, cx| this.export_here(window, cx)))
    }

    /// The commands for one or more chosen conversations.
    fn listen_for_chosen(&self, element: Stateful<Div>, cx: &mut Context<BetterLetter>) -> Stateful<Div> {
        // What was only opened from a file has no mailbox to be flagged or thrown away in.
        let opened = self.is_opened(cx);
        element
            .on::<OpenInWindow>(cx, |this, window, cx| this.ask(Asking::Window, this.chosen(cx), window, cx))
            .on::<MoveTo>(cx, |this, window, cx| this.ask(Asking::MoveTo, this.chosen(cx), window, cx))
            .on::<CopyTo>(cx, |this, window, cx| this.ask(Asking::CopyTo, this.chosen(cx), window, cx))
            .on::<ToggleVip>(cx, |this, window, cx| this.toggle_mark(|sender| sender.vip, Mark::Vip, window, cx))
            .on::<ToggleBlocked>(cx, |this, window, cx| this.toggle_mark(|sender| sender.blocked, Mark::Blocked, window, cx))
            .on::<AddToContacts>(cx, |this, window, cx| this.ask(Asking::Contact, this.chosen(cx), window, cx))
            .read::<ForwardAsFile>(cx, |reader, window, cx| reader.answer(Answer::File, window, cx))
            .read::<SaveMessage>(cx, |reader, window, cx| reader.save_message(window, cx))
            .when(!opened, |this| self.listen_for_kept(this, cx))
    }

    /// The commands that change chosen mail where it is.
    fn listen_for_kept(&self, element: Stateful<Div>, cx: &mut Context<BetterLetter>) -> Stateful<Div> {
        element
            .on::<Archive>(cx, |this, window, cx| this.act_on_chosen(Act::Archive, window, cx))
            .on::<Trash>(cx, |this, window, cx| this.act_on_chosen(Act::Trash, window, cx))
            .on::<Junk>(cx, |this, window, cx| this.act_on_chosen(Act::Junk, window, cx))
            .on::<MovePredicted>(cx, |this, window, cx| this.move_as_usual(window, cx))
            .on::<ToggleFlag>(cx, |this, window, cx| this.toggle_flag(window, cx))
            .on_action(cx.listener(|this, SetFlag(color): &SetFlag, window, cx| this.act_on_chosen(Act::Flag(*color), window, cx)))
            .on::<ToggleRead>(cx, |this, window, cx| {
                let on = this.chosen(cx).iter().any(|conversation| conversation.unread);
                this.act_on_chosen(Act::Read(on), window, cx);
            })
            .on::<ToggleMute>(cx, |this, window, cx| {
                let on = !this.chosen(cx).iter().all(|conversation| conversation.muted);
                this.act_on_chosen(Act::Mute(on), window, cx);
            })
            .on::<RemindMe>(cx, |this, window, cx| this.ask_when(window, cx))
            .on::<ApplyRules>(cx, |this, window, cx| this.ask(Asking::Rules, this.chosen(cx), window, cx))
    }

    /// Whether this window is for a message opened from a file.
    fn is_opened(&self, cx: &App) -> bool {
        self.only.is_some() && self.post.read(cx).role_of(self.list.read(cx).place()) == Some(Purpose::Opened)
    }

    /// The commands for the one conversation in the reader.
    fn listen_for_one(&self, element: Stateful<Div>, cx: &mut Context<BetterLetter>) -> Stateful<Div> {
        element
            .read::<Reply>(cx, |reader, window, cx| reader.answer(Answer::Reply, window, cx))
            .read::<ReplyAll>(cx, |reader, window, cx| reader.answer(Answer::All, window, cx))
            .read::<ForwardMessage>(cx, |reader, window, cx| reader.answer(Answer::Forward, window, cx))
            .read::<Redirect>(cx, |reader, window, cx| reader.answer(Answer::Redirect, window, cx))
            .read::<SendAgain>(cx, |reader, window, cx| reader.answer(Answer::Again, window, cx))
            .read::<FindNext>(cx, |reader, window, cx| reader.find_step(1, window, cx))
            .read::<FindPrevious>(cx, |reader, window, cx| reader.find_step(-1, window, cx))
            .read::<FindSelection>(cx, |reader, window, cx| _ = reader.find(window, cx))
            .read::<NextMessage>(cx, |reader, window, cx| reader.step(1, window, cx))
            .read::<PreviousMessage>(cx, |reader, window, cx| reader.step(-1, window, cx))
            .read::<ExpandAll>(cx, |reader, window, cx| reader.expand_all(window, cx))
            .read::<CollapseAll>(cx, |reader, _, cx| reader.collapse_all(cx))
            .read::<ShowPictures>(cx, |reader, _, cx| reader.show_pictures(cx))
            .read::<ShowHeaders>(cx, |reader, _, cx| reader.show_headers(cx))
            .read::<ShowOriginal>(cx, |reader, _, cx| reader.show_original(cx))
            .read::<ShowSource>(cx, |reader, _, cx| reader.show_source(cx))
            .read::<QuickLook>(cx, |reader, window, cx| reader.quick_look(window, cx))
            .read::<SaveFiles>(cx, |reader, window, cx| reader.save_files(window, cx))
            .when(!self.is_opened(cx), |this| this.read::<RemoveFiles>(cx, |reader, window, cx| reader.remove_files(window, cx)))
            .read::<ExportPdf>(cx, |reader, window, cx| reader.export_pdf(window, cx))
            .read::<PrintConversation>(cx, |reader, window, cx| reader.print(window, cx))
            .read::<ShareConversation>(cx, |reader, window, cx| reader.share(window, cx))
    }

    /// The next line of what stands in the list's place, or the one before.
    fn step(&mut self, by: isize, window: &mut Window, cx: &mut Context<BetterLetter>) {
        if self.sending { self.outbox.update(cx, |outbox, cx| outbox.step(by, cx)) } else { self.list.update(cx, |list, cx| list.step(by, window, cx)) }
    }

    /// Whether the panes stand beside each other, for the drawing.
    pub(super) fn layout(&self, cx: &App) -> Layout {
        cx.global::<Settings>().layout
    }
}

#[cfg(test)]
mod tests {
    use super::zoomed;

    #[test]
    fn zoom_goes_step_by_step_and_stops_at_the_ends() {
        assert_eq!((zoomed(1., true), zoomed(1., false)), (1.1, 0.85));
        assert_eq!((zoomed(3., true), zoomed(0.75, false)), (3., 0.75));
        assert_eq!(zoomed(1.05, true), 1.1);
    }
}
