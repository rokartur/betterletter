//! The pane around the messages: the top bar, the conversation as a column, and what stands there when several
//! conversations are chosen.

use betterletter_core::{MessageId, Raise, Role as Purpose};
use gpui_kit::base::{ElementExt as _, TestSupportExt as _};
use gpui_kit::component::button::Button;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _, StyledExt as _, TITLE_BAR_HEIGHT, TitleBar, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::answers::Answer;
use super::message::note;
use super::{COLUMN, Entry, Gone, Reader, ReaderEvent, Text};
use crate::acts::Act;
use crate::post::subject_of;
use crate::settings::Settings;
use crate::ui::icons::{AppIcon, filled};
use crate::ui::mail_list::Asking;
use crate::ui::mail_list::menu::{flags, reminders};
use crate::ui::{self, BAR, EmptyState, Submenu as _, Variant, flag_color};
use crate::{dates, keys, share, tr};

/// Threads longer than this hide their middle.
const LONG: usize = 6;
/// What all the buttons of the bar need, and each of them.
const BUTTONS: Pixels = px(410.);
const BUTTON: Pixels = px(30.);
/// A pane narrower than this has shorter dates and no addresses beside the names.
const NARROW: Pixels = px(460.);

/// A button of the bar that runs a command of the window.
fn command(id: &'static str, icon: Icon, name: SharedString, action: Box<dyn Action>) -> Button {
    let tip = action.boxed_clone();
    ui::icon_button(id, Variant::Ghost, IconName::Ellipsis, name.clone())
        .icon(icon)
        .tooltip_with_action(name, &*tip, keys::IN_MAIL)
        .on_click(move |_, window, cx| window.dispatch_action(action.boxed_clone(), cx))
}

/// What the window's own buttons take of the bar: on Linux always, on macOS only where no other pane is under them.
fn window_buttons(alone: bool, cx: &App) -> Pixels {
    if cfg!(target_os = "linux") {
        let shown = cx.button_layout().map_or(3, |layout| layout.left.iter().chain(&layout.right).flatten().count());
        TITLE_BAR_HEIGHT * shown as f32
    } else if alone {
        px(68.)
    } else {
        px(0.)
    }
}

impl Reader {
    /// Takes the width the pane has now. Every update while the window draws has the whole pane drawn anew, so there is
    /// one only for a new width.
    pub fn fit(reader: &Entity<Reader>, room: Pixels, cx: &mut App) {
        if reader.read(cx).room != room {
            reader.update(cx, |reader, cx| {
                reader.room = room;
                cx.notify();
            });
        }
    }

    pub(super) fn is_narrow(&self) -> bool {
        self.room < NARROW
    }

    /// The role of the folder the chosen conversation is in. The bar asks on every frame, so the store is left alone.
    fn role(&self, cx: &App) -> Option<Purpose> {
        let chosen = self.chosen.first()?;
        let message = chosen.messages.last()?;
        let folder = self.entries.iter().find(|entry| entry.message.id == *message).map_or(chosen.folder, |entry| entry.message.folder);
        self.post.read(cx).folder(folder)?.role
    }

    /// The pane's top bar: what can be done to the conversation, then the answers. With `alone` no other pane keeps it
    /// away from the window's own buttons. It only reads the reader, for the reason `fit` gives.
    pub fn render_bar(reader: &Entity<Reader>, alone: bool, cx: &mut App) -> TitleBar {
        let bar = TitleBar::new().h(BAR).pr(ui::bar_end(cx)).when(!alone, |bar| bar.pl_3()).border_0().bg(cx.theme().background);
        let this = reader.read(cx);
        if this.writing {
            let composer = this.composer().cloned();
            return bar.children(composer.map(|composer| composer.update(cx, |composer, cx| composer.render_bar(cx).into_any_element())));
        }
        let weak = reader.downgrade();
        let none = this.chosen.is_empty();
        let role = this.role(cx);
        let any = |test: fn(&betterletter_core::Conversation) -> bool| this.chosen.iter().any(test);
        let color = this.chosen.first().and_then(|conversation| conversation.color);
        let muted = !none && this.chosen.iter().all(|conversation| conversation.muted);
        let set = this.chosen.first().and_then(|conversation| conversation.remind);
        let shelf = match role {
            Some(Purpose::Archive | Purpose::All | Purpose::Trash | Purpose::Junk) => {
                let name = if role == Some(Purpose::Junk) { tr!("list.not_junk") } else { tr!("list.to_inbox") };
                ui::icon_button("to-inbox", Variant::Ghost, IconName::Inbox, name).on_click({
                    let reader = weak.clone();
                    move |_, _, cx| drop(reader.update(cx, |reader, cx| reader.act(Act::Inbox, cx)))
                })
            }
            _ => command("archive", AppIcon::Archive.into(), tr!("command.archive"), Box::new(keys::Archive)),
        };
        let trash = if role == Some(Purpose::Trash) { tr!("list.delete") } else { tr!("command.trash") };
        // A click gives the colour used last, the arrow beside it lets the user pick another.
        let reader = weak.clone();
        // In a narrow pane the first of these move into the menu: reminding, muting, moving and junk.
        let lacking = (BUTTONS + window_buttons(alone, cx) - this.room).max(px(0.));
        let away = (lacking / BUTTON).ceil() as usize;
        let flag = h_flex()
            .child(
                command(
                    "flag",
                    color.map_or_else(|| AppIcon::Flag.into(), |color| filled(AppIcon::Flag).text_color(flag_color(color, cx))),
                    if color.is_some() { tr!("list.unflag") } else { tr!("list.flag") },
                    Box::new(keys::ToggleFlag),
                )
                .disabled(none),
            )
            .child(ui::icon_button("flag-colors", Variant::Ghost, IconName::ChevronDown, tr!("menu.flag")).w(px(16.)).px_0().disabled(none).dropdown_menu(move |menu, _, cx| {
                let reader = reader.clone();
                flags(menu.min_w(px(160.)), color, move |color, _, cx| drop(reader.update(cx, |reader, cx| reader.act(Act::Flag(color), cx))), cx)
            }));
        let reader = weak;
        let times = move |menu: PopupMenu| {
            let (reader, other) = (reader.clone(), reader.clone());
            reminders(
                menu.min_w(px(200.)),
                set,
                move |at, _, cx| drop(reader.update(cx, |reader, cx| reader.act(Act::Remind(at), cx))),
                move |_, cx| {
                    drop(other.update(cx, |reader, cx| {
                        let chosen = reader.chosen.clone();
                        cx.emit(ReaderEvent::Ask(Asking::Remind, chosen));
                    }))
                },
            )
        };
        let clock = if set.is_some() { AppIcon::AlarmClockCheck } else { AppIcon::AlarmClock };
        let remind = (away < 1).then(|| {
            ui::icon_button("remind", Variant::Ghost, IconName::Ellipsis, tr!("remind.name")).icon(clock).disabled(none).dropdown_menu({
                let times = times.clone();
                move |menu, _, _| times(menu)
            })
        });
        let (bell, mute) = if muted { (AppIcon::BellRing, tr!("list.unmute")) } else { (AppIcon::BellOff, tr!("list.mute")) };
        let junk = role != Some(Purpose::Junk);
        let single = this.key().is_some() && this.aim().is_some();
        // What was only opened from a file can be put into a mailbox; before that there is nothing to change.
        let opened = role == Some(Purpose::Opened);
        let bar = bar.child(if opened {
            h_flex().flex_1().child(command("move", AppIcon::FolderInput.into(), tr!("command.move"), Box::new(keys::MoveTo)))
        } else {
            h_flex()
                .flex_1()
                .gap_0p5()
                .child(shelf.disabled(none))
                .child(command("trash", AppIcon::Trash.into(), trash, Box::new(keys::Trash)).disabled(none))
                .when(junk && away < 4, |this| this.child(command("junk", AppIcon::OctagonAlert.into(), tr!("command.junk"), Box::new(keys::Junk)).disabled(none)))
                .when(away < 3, |this| this.child(command("move", AppIcon::FolderInput.into(), tr!("command.move"), Box::new(keys::MoveTo)).disabled(none)))
                .child(div().w_px().h_4().mx_1p5().bg(cx.theme().border))
                .child(
                    command(
                        "read",
                        if any(|line| line.unread) { AppIcon::MailOpen } else { AppIcon::Mail }.into(),
                        if any(|line| line.unread) { tr!("list.mark_read") } else { tr!("list.mark_unread") },
                        Box::new(keys::ToggleRead),
                    )
                    .disabled(none),
                )
                .child(flag)
                .when(away < 2, |this| this.child(command("mute", bell.into(), mute.clone(), Box::new(keys::ToggleMute)).disabled(none)))
                .children(remind)
        });
        bar.child(
            h_flex()
                .flex_none()
                .gap_0p5()
                // An answer may quote the words that are chosen.
                .keep_text_selection("words")
                .child(command("reply", AppIcon::Reply.into(), tr!("command.reply"), Box::new(keys::Reply)).disabled(!single))
                .child(command("reply-all", AppIcon::ReplyAll.into(), tr!("command.reply_all"), Box::new(keys::ReplyAll)).disabled(!single))
                .child(command("forward", AppIcon::Forward.into(), tr!("command.forward"), Box::new(keys::ForwardMessage)).disabled(!single))
                .child(ui::icon_button("more", Variant::Ghost, IconName::Ellipsis, tr!("reader.more")).disabled(!single && (none || away == 0)).dropdown_menu_with_anchor(
                    Anchor::TopRight,
                    move |menu, window, cx| {
                        let item = |name: SharedString, icon: Icon, action: Box<dyn Action>| PopupMenuItem::new(name).icon(ui::in_menu(icon)).action(action);
                        let mut menu = menu.min_w(px(240.)).max_h(ui::inside(window).height);
                        if away >= 4 && junk && !opened {
                            menu = menu.item(item(tr!("command.junk"), AppIcon::OctagonAlert.into(), Box::new(keys::Junk)));
                        }
                        if away >= 3 && !opened {
                            menu = menu.item(item(tr!("command.move"), AppIcon::FolderInput.into(), Box::new(keys::MoveTo)));
                        }
                        if away >= 2 && !opened {
                            menu = menu.item(item(mute.clone(), bell.into(), Box::new(keys::ToggleMute)));
                        }
                        if away >= 1 && !opened {
                            let times = times.clone();
                            menu = menu.inner(clock, tr!("remind.name"), window, cx, move |menu, _, _| times(menu)).separator();
                        }
                        if !single {
                            return menu;
                        }
                        menu = menu
                            .item(item(tr!("command.open"), AppIcon::PictureInPicture2.into(), Box::new(keys::OpenInWindow)))
                            .item(item(tr!("command.expand_all"), IconName::ChevronsUpDown.into(), Box::new(keys::ExpandAll)))
                            .item(item(tr!("command.collapse_all"), AppIcon::ChevronsDownUp.into(), Box::new(keys::CollapseAll)))
                            .item(item(tr!("command.pictures"), AppIcon::Image.into(), Box::new(keys::ShowPictures)))
                            .separator()
                            .item(item(tr!("command.redirect"), AppIcon::ArrowRightFromLine.into(), Box::new(keys::Redirect)))
                            .item(item(tr!("command.forward_file"), AppIcon::Paperclip.into(), Box::new(keys::ForwardAsFile)))
                            .separator()
                            .item(item(tr!("command.save_message"), AppIcon::Download.into(), Box::new(keys::SaveMessage)))
                            .item(item(tr!("command.export_pdf"), AppIcon::FileDown.into(), Box::new(keys::ExportPdf)));
                        if share::HERE {
                            menu = menu.item(item(tr!("command.share"), AppIcon::Share.into(), Box::new(keys::ShareConversation)));
                        }
                        menu.item(item(tr!("command.print"), AppIcon::Printer.into(), Box::new(keys::PrintConversation)))
                            .item(item(tr!("command.original"), AppIcon::AppWindow.into(), Box::new(keys::ShowOriginal)))
                            .item(item(tr!("command.source"), AppIcon::Code.into(), Box::new(keys::ShowSource)))
                    },
                )),
        )
    }

    /// The answers under the last message.
    fn render_answers(&self, cx: &mut Context<Reader>) -> impl IntoElement + use<> {
        let last = self.entries.iter().rev().find(|entry| !entry.is_draft()).map(|entry| entry.message.clone());
        let account = last.as_ref().and_then(|message| self.post.read(cx).account(message.account));
        let others =
            last.as_ref().zip(account).is_some_and(|(message, account)| message.to.iter().chain(&message.cc).any(|address| !account.is_me(&address.email) && !address.same(&message.from.email)));
        let waits = self.answering.is_some();
        let button = |id: &'static str, icon: AppIcon, label: SharedString, how: Answer, cx: &mut Context<Reader>| {
            ui::button(id, Variant::Secondary, label).icon(icon).disabled(waits).on_click(cx.listener(move |this, _, window, cx| {
                // These stand under the last message, whichever one the user went back to.
                this.current = None;
                this.answer(how, window, cx)
            }))
        };
        h_flex()
            .keep_text_selection("words")
            .flex_wrap()
            .gap_2()
            .pt_1()
            .child(button("answer", AppIcon::Reply, tr!("command.reply"), Answer::Reply, cx))
            .when(others, |this| this.child(button("answer-all", AppIcon::ReplyAll, tr!("command.reply_all"), Answer::All, cx)))
            .child(button("answer-forward", AppIcon::Forward, tr!("command.forward"), Answer::Forward, cx))
            .when(waits, |this| this.child(Spinner::new().xsmall()))
    }

    /// What the user should know of the conversation as a whole: why it is where it is.
    fn render_states(&self, now: &jiff::ZonedDateTime, window: &mut Window, cx: &mut Context<Reader>) -> Vec<ui::motion::Reveal> {
        let Some(shown) = self.shown().cloned() else { return Vec::new() };
        let act =
            |id: &'static str, label: SharedString, act: Act, cx: &mut Context<Reader>| Button::new(id).xsmall().outline().label(label).on_click(cx.listener(move |this, _, _, cx| this.act(act, cx)));
        let raised = shown.raised.map(|(at, why)| {
            let (icon, text, label) = match why {
                Raise::Reminder => (AppIcon::AlarmClockCheck, tr!("reader.reminded", time = dates::long(at, now)), tr!("list.lower")),
                Raise::FollowUp => (AppIcon::BellRing, tr!("reader.follow_up"), tr!("list.ignore_follow_up")),
            };
            note("raised", icon.into(), text, cx).mx_0().child(act("lower", label, Act::Lower, cx))
        });
        let reminder = shown
            .remind
            .map(|at| note("reminder", AppIcon::AlarmClock.into(), tr!("remind.set", time = dates::long(at, now)), cx).mx_0().child(act("forget", tr!("remind.forget"), Act::Remind(None), cx)));
        let muted = shown.muted.then(|| note("muted", AppIcon::BellOff.into(), tr!("reader.muted"), cx).mx_0().child(act("unmute", tr!("list.unmute"), Act::Mute(false), cx)));
        let opened = (self.role(cx) == Some(Purpose::Opened)).then(|| {
            let keep = Button::new("keep-opened").xsmall().outline().label(tr!("reader.keep_opened")).on_click(|_, window, cx| window.dispatch_action(Box::new(keys::MoveTo), cx));
            note("opened", IconName::File.into(), tr!("reader.opened"), cx).mx_0().child(keep)
        });
        [("opened-fold", opened), ("raised-fold", raised), ("reminder-fold", reminder), ("muted-fold", muted)]
            .into_iter()
            .filter_map(|(id, state)| ui::motion::at_times(id, state.map(|state| div().pt_2().child(state.mb_0())), window, cx))
            .collect()
    }

    /// What stands over the conversation. An answer that is only begun does not rename what it answers.
    pub(super) fn subject(&self) -> SharedString {
        let last = self.entries.iter().rfind(|entry| !entry.is_draft()).or_else(|| self.entries.last());
        let said = last.map(|entry| (entry.message.subject.as_str(), entry.message.seal)).or_else(|| self.shown().map(|shown| (shown.subject.as_str(), shown.seal)));
        let (subject, seal) = said.unwrap_or_default();
        subject_of(subject, seal)
    }

    pub(super) fn render_thread(&mut self, now: &jiff::ZonedDateTime, window: &mut Window, cx: &mut Context<Reader>) -> AnyElement {
        let subject = self.hits.title(("subject", self.key().unwrap_or_default() as u64).into(), self.subject(), cx);
        let count = self.entries.len();
        // A message that has the conversation to itself does not fold.
        let only = self.entries.iter().filter(|entry| !self.is_written(entry, cx)).count() == 1;
        let newest_first = cx.global::<Settings>().newest_first;
        let column = |element: AnyElement| div().w_full().max_w(COLUMN).mx_auto().px_4().pb_3().child(element).into_any_element();
        let heading = v_flex()
            .pt_2()
            .pb_1()
            .child(div().px_1().font_family(ui::DISPLAY_FONT).text_size(px(20.)).line_height(relative(1.25)).font_medium().child(subject))
            .children(self.render_states(now, window, cx))
            .into_any_element();
        let mut children = vec![column(heading)];
        // The middle of a long thread that has nothing new in it folds away.
        let hidden: Vec<usize> = if self.folded && count > LONG { (1..count - 2).filter(|at| !self.entries[*at].open).collect() } else { Vec::new() };
        let hides = hidden.len() > 2;
        let answers = (self.composer.is_none() && self.entries.iter().any(|entry| !entry.is_draft())).then(|| self.render_answers(cx).into_any_element());
        let answers = ui::motion::at_times("answers-fold", answers, window, cx).map(|answers| column(answers.into_any_element()));
        let (over, under) = if newest_first { (answers, None) } else { (None, answers) };
        children.extend(over);
        let mut held = None;
        let order: Vec<usize> = if newest_first { (0..count).rev().collect() } else { (0..count).collect() };
        let gap = if newest_first { hidden.last() } else { hidden.first() }.copied();
        // Newest first, what stood before a message is drawn after it.
        let gone = |before: Option<MessageId>, window: &mut Window, cx: &mut Context<Reader>| -> Vec<AnyElement> {
            let takes = cx.theme().motion_tokens().duration_normal;
            let mut leaves: Vec<&Gone> = self.gone.iter().filter(|gone| gone.before == before).collect();
            if newest_first {
                leaves.reverse();
            }
            leaves.into_iter().map(|gone| self.fold_entry(&gone.entry, 1. - ui::motion::come(gone.since, takes, window, cx), only, now, window, cx)).collect()
        };
        if newest_first {
            children.extend(gone(None, window, cx));
        }
        for at in order {
            let entry = &self.entries[at];
            if !newest_first {
                children.extend(gone(Some(entry.message.id), window, cx));
            }
            if hides && hidden.contains(&at) {
                if gap == Some(at) {
                    let more = ui::button("more-messages", Variant::Ghost, tr!("reader.more_messages", count = hidden.len())).icon(IconName::ChevronsUpDown).on_click(cx.listener(|this, _, _, cx| {
                        this.folded = false;
                        this.hold = None;
                        cx.notify();
                    }));
                    children.push(column(h_flex().justify_center().child(more).into_any_element()));
                }
                continue;
            }
            if self.hold == Some(entry.message.id) {
                held = Some(children.len());
            }
            let here = entry.came.map_or(1., |came| ui::motion::come(came, cx.theme().motion_tokens().duration_normal, window, cx));
            // The line of a draft gives way to the draft itself, and is back when that closes.
            let rests = if entry.draft == 0 { 1. } else { ui::motion::folding(("draft-rests", entry.draft as u64), !self.is_written(entry, cx), window, cx) };
            if rests > 0. {
                children.push(self.fold_entry(entry, here.min(rests), only, now, window, cx));
            }
            if newest_first {
                children.extend(gone(Some(entry.message.id), window, cx));
            }
        }
        if !newest_first {
            children.extend(gone(None, window, cx));
        }
        children.extend(under);
        // The first message to read stays at the top while those around it still find their height.
        if let Some(at) = held.filter(|at| *at > 1) {
            self.scroll.scroll_to_top_of_item(at);
        }
        if self.hold.is_some() && !self.sheets.are_coming() && !self.entries.iter().any(|entry| entry.open && matches!(entry.text, Text::Reading | Text::No)) {
            let reader = cx.weak_entity();
            window.on_next_frame(move |_, cx| drop(reader.update(cx, |reader, _| reader.hold = None)));
        }
        div()
            .id("conversation")
            .test_support()
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .on_scroll(cx.listener(|this, _, _, _| (this.hold, this.glide) = (None, None)))
            .pb_4()
            .children(children)
            .into_any_element()
    }

    /// A message as `here` as it is yet, or still.
    fn fold_entry(&self, entry: &Entry, here: f32, only: bool, now: &jiff::ZonedDateTime, window: &mut Window, cx: &mut Context<Reader>) -> AnyElement {
        let card = div().w_full().max_w(COLUMN).mx_auto().px_4().pb_3().child(self.render_entry(entry, only, now, window, cx));
        ui::motion::Reveal::fading(("entry", entry.message.id as u64), here, card).into_any_element()
    }

    /// What stands here when several conversations are chosen.
    pub(super) fn render_several(&self, cx: &mut Context<Reader>) -> AnyElement {
        let count = self.chosen.len();
        let any = |test: fn(&betterletter_core::Conversation) -> bool| self.chosen.iter().any(test);
        let (unread, flagged) = (any(|line| line.unread), any(|line| line.color.is_some()));
        let usual = cx.global::<Settings>().flag;
        let role = self.role(cx);
        let button = |id: &'static str, icon: Icon, label: SharedString, act: Act, cx: &mut Context<Reader>| {
            ui::button(id, Variant::Secondary, label).icon(icon).on_click(cx.listener(move |this, _, _, cx| this.act(act, cx)))
        };
        let shelf = if matches!(role, Some(Purpose::Archive | Purpose::All | Purpose::Trash | Purpose::Junk)) {
            button("several-inbox", IconName::Inbox.into(), tr!("list.to_inbox"), Act::Inbox, cx)
        } else {
            button("several-archive", AppIcon::Archive.into(), tr!("command.archive"), Act::Archive, cx)
        };
        let state = EmptyState::new("several", IconName::Inbox, tr!("list.conversations", count = count))
            .child(shelf)
            .child(button("several-read", if unread { AppIcon::MailOpen } else { AppIcon::Mail }.into(), if unread { tr!("list.mark_read") } else { tr!("list.mark_unread") }, Act::Read(unread), cx))
            .child(button(
                "several-flag",
                if flagged { AppIcon::FlagOff } else { AppIcon::Flag }.into(),
                if flagged { tr!("list.unflag") } else { tr!("list.flag") },
                Act::Flag((!flagged).then_some(usual)),
                cx,
            ))
            // Deleting for good asks first, so this one goes the way of the key.
            .child(
                ui::button("several-trash", Variant::Secondary, if role == Some(Purpose::Trash) { tr!("list.delete") } else { tr!("command.trash") })
                    .icon(AppIcon::Trash)
                    .on_click(|_, window, cx| window.dispatch_action(Box::new(keys::Trash), cx)),
            );
        v_flex().size_full().items_center().justify_center().pb(BAR).child(state).into_any_element()
    }
}
