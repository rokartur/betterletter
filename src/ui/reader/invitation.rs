//! The event a message brings: an invitation with buttons for the answer, what a guest said, a cancellation, or an event
//! to keep.

use std::sync::Arc;

use betterletter_core::ics::{Answer, Calendar, Guest, Method, When};
use betterletter_core::store::Store;
use betterletter_core::{Address, AttachmentId, Draft, Error, File, Kind, Message, MessageId, oauth};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Selectable as _, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use rust_i18n::t;

use super::answers::file_name;
use super::{Entry, Reader, ReaderEvent};
use crate::settings::Settings;
use crate::ui::icons::AppIcon;
use crate::ui::{self, BODY, TEXT, Variant};
use crate::{dates, files, share, tr};

/// A calendar file is a few kilobytes; one with a picture in it still comes by itself.
const SMALL: u64 = 2_000_000;

/// The event of a message, and what the user has to do with it.
pub(super) struct Invited {
    calendar: Arc<Calendar>,
    /// What they said, here or in another program before this message was written.
    said: Option<Answer>,
    /// The user as a guest; None when nobody asked them.
    me: Option<Address>,
    /// The user asked the others.
    own: bool,
}

impl Invited {
    /// Reads the calendar file of a message, or wants it to be sent for.
    pub(super) fn read(store: &Store, message: &Message, files: &[File], wants: &mut Vec<AttachmentId>) -> Result<Option<Invited>, Error> {
        // Google adds the same file once more to be saved.
        let Some(file) = files.iter().filter(|file| file.is_calendar()).max_by_key(|file| file.mime == "text/calendar") else { return Ok(None) };
        let Some(path) = file.path.as_ref().filter(|path| path.exists()) else {
            wants.extend((file.size <= SMALL).then_some(file.id));
            return Ok(None);
        };
        let Some(calendar) = std::fs::read(path).ok().and_then(|bytes| Calendar::read(&bytes)) else { return Ok(None) };
        let account = store.account(message.account)?;
        let is_me = |email: &str| account.as_ref().is_some_and(|account| account.is_me(email));
        let event = calendar.event();
        let guest = event.guest(is_me);
        let said = store.said(&event.key())?.or_else(|| guest.and_then(|guest| guest.answer));
        let (me, own) = (guest.map(|guest| guest.address.clone()), event.organizer.as_ref().is_some_and(|organizer| is_me(&organizer.email)));
        Ok(Some(Invited { said, me, own, calendar: Arc::new(calendar) }))
    }
}

/// `Alicja accepted`, for what a guest said.
fn told(answer: Answer, name: &str) -> SharedString {
    match answer {
        Answer::Accepted => tr!("event.they_accept", name = name),
        Answer::Tentative => tr!("event.they_may", name = name),
        Answer::Declined => tr!("event.they_decline", name = name),
    }
}

fn sign(answer: Option<Answer>) -> Icon {
    match answer {
        Some(Answer::Accepted) => IconName::Check.into(),
        Some(Answer::Tentative) => AppIcon::CircleQuestionMark.into(),
        Some(Answer::Declined) => IconName::Close.into(),
        None => IconName::Minus.into(),
    }
}

fn tint(answer: Option<Answer>, cx: &App) -> Hsla {
    let theme = cx.theme();
    match answer {
        Some(Answer::Accepted) => theme.success,
        Some(Answer::Tentative) => theme.warning,
        Some(Answer::Declined) => theme.danger,
        None => theme.muted_foreground,
    }
}

/// Everyone who was asked, and what they said.
fn guests(list: Vec<Guest>, cx: &App) -> impl IntoElement + use<> {
    let theme = cx.theme();
    let lines = list.into_iter().map(|guest| {
        let icon = if guest.answer.is_none() && guest.thing { AppIcon::MapPin.into() } else { sign(guest.answer) };
        h_flex()
            .gap_2()
            .py_1()
            .child(icon.size_3p5().flex_none().text_color(tint(guest.answer, cx)))
            .child(div().min_w_0().truncate().child(guest.address.display().to_string()))
            .when(guest.optional, |this| this.child(div().flex_none().text_xs().text_color(theme.muted_foreground).child(tr!("event.optional"))))
    });
    v_flex().id("guests").min_w(px(200.)).max_w(px(320.)).max_h(px(280.)).overflow_y_scroll().text_size(TEXT).children(lines)
}

impl Reader {
    /// The outbox changed: an answer may have been taken back.
    pub(super) fn hear_answers(&mut self, cx: &mut Context<Reader>) {
        let engine = self.post.read(cx).engine.clone();
        for invited in self.entries.iter_mut().filter_map(|entry| entry.invitation.as_mut()) {
            let event = invited.calendar.event();
            let asked = event.guests.iter().find(|guest| invited.me.as_ref().is_some_and(|me| guest.address.same(&me.email))).and_then(|guest| guest.answer);
            invited.said = engine.store().said(&event.key()).ok().flatten().or(asked);
        }
        cx.notify();
    }

    /// Tells the organizer whether the user comes.
    fn say(&mut self, id: MessageId, answer: Answer, cx: &mut Context<Reader>) {
        let post = self.post.read(cx);
        let Some(entry) = self.entries.iter().find(|entry| entry.message.id == id) else { return };
        let (Some(invited), Some(account)) = (&entry.invitation, post.account(entry.message.account)) else { return };
        let event = invited.calendar.event();
        let Some(organizer) = event.organizer.clone().filter(|_| invited.said != Some(answer)) else { return };
        // Who was asked answers; a server takes the message only from an address of the account.
        let identities = account.identities();
        let from = identities.iter().find(|own| invited.me.as_ref().is_some_and(|me| own.same(&me.email))).or(identities.first()).cloned().unwrap_or_default();
        let (subject, text) = match answer {
            Answer::Accepted => ("event.subject_accept", "event.text_accept"),
            Answer::Tentative => ("event.subject_may", "event.text_may"),
            Answer::Declined => ("event.subject_decline", "event.text_decline"),
        };
        let now = oauth::now();
        let mut draft = Draft {
            account: account.id,
            to: vec![organizer],
            subject: t!(subject, title = event.title).to_string(),
            text: t!(text, name = from.display(), title = event.title).to_string(),
            plain: true,
            kind: Kind::Reply,
            source: Some(id),
            in_reply_to: Some(entry.message.message_id.clone()).filter(|id| !id.is_empty()),
            references: entry.message.references.iter().cloned().chain([entry.message.message_id.clone()]).filter(|id| !id.is_empty()).collect(),
            calendar: Some(invited.calendar.answer(&from, answer, now)),
            from,
            ..Draft::default()
        };
        let sent = post.engine.send(&mut draft, now + i64::from(cx.global::<Settings>().undo_send));
        match sent {
            Ok(()) => {
                if let Some(invited) = self.entry(id).and_then(|entry| entry.invitation.as_mut()) {
                    invited.said = Some(answer);
                }
                cx.emit(ReaderEvent::Sending(draft.id));
            }
            Err(error) => cx.emit(ReaderEvent::Failed(error)),
        }
        cx.notify();
    }

    /// Hands the event to the system's calendar, which asks where to put it.
    fn keep_event(&mut self, id: MessageId, cx: &mut Context<Reader>) {
        let Some(invited) = self.entry(id).and_then(|entry| entry.invitation.as_ref()) else { return };
        let file = invited.calendar.kept(invited.me.as_ref().zip(invited.said));
        let name = format!("{}.ics", file_name(&invited.calendar.event().title));
        match share::place(&name).and_then(|path| std::fs::write(&path, file).map(|()| path)) {
            Ok(path) => files::open(&path, cx),
            Err(error) => cx.emit(ReaderEvent::Failed(Error::file(name.as_ref(), error))),
        }
    }

    pub(super) fn render_invitation(&self, entry: &Entry, now: &jiff::ZonedDateTime, cx: &mut Context<Reader>) -> Option<AnyElement> {
        let invited = entry.invitation.as_ref()?;
        let theme = cx.theme().clone();
        let (id, muted) = (entry.message.id, theme.muted_foreground);
        let (method, event) = (invited.calendar.method, invited.calendar.event().clone());
        let cancelled = method == Method::Cancel || event.cancelled;
        let over = event.end.or(event.start).is_some_and(|end| end.is_past(now.timestamp().as_second(), now.time_zone()));
        let guest = event.guests.first();
        // What the message is for, where that is not an invitation.
        let news = match (method, guest) {
            _ if cancelled => Some((Icon::new(IconName::Ban), theme.danger, tr!("event.cancelled"))),
            (Method::Reply, Some(guest)) => guest.answer.map(|answer| (sign(Some(answer)), tint(Some(answer), cx), told(answer, guest.address.display()))),
            (Method::Counter, Some(guest)) => Some((Icon::new(AppIcon::CalendarClock), theme.warning, tr!("event.counter", name = guest.address.display()))),
            (Method::Request, _) if over => Some((Icon::new(AppIcon::Clock), muted, tr!("event.over"))),
            _ => None,
        };
        let news = news.map(|(icon, color, text)| h_flex().gap_1p5().text_xs().font_medium().text_color(color).child(icon.size_3p5().flex_none()).child(text));
        let comment = (!event.comment.is_empty()).then(|| div().text_size(TEXT).text_color(theme.secondary_foreground).child(format!("„{}”", event.comment)));
        let day = event.start.map(|start| match start {
            When::Day(day) => day,
            When::At(at) => jiff::Timestamp::from_second(at).unwrap_or_default().to_zoned_datetime(now.time_zone().clone()).date(),
        });
        // A leaf of a calendar.
        let leaf = day.map(|day| {
            v_flex()
                .flex_none()
                .size(px(48.))
                .items_center()
                .justify_center()
                .rounded(theme.radius)
                .border_1()
                .border_color(theme.border)
                .bg(theme.background)
                .child(div().text_size(px(11.)).line_height(px(13.)).font_medium().text_color(if cancelled { muted } else { theme.danger }).child(dates::month(day)))
                .child(div().text_size(px(20.)).line_height(px(22.)).font_semibold().child(day.day().to_string()))
        });
        let small = |icon: Icon, text: SharedString| h_flex().gap_1p5().text_xs().text_color(muted).child(icon.size_3p5().flex_none()).child(div().min_w_0().truncate().child(text));
        let when = event.start.map(|start| div().text_size(TEXT).child(dates::span(start, event.end, now)));
        let repeat = event.repeat.as_ref().map(|repeat| small(IconName::RefreshCw.into(), dates::repeat(repeat, now).into()));
        let place = (!event.place.is_empty()).then(|| small(AppIcon::MapPin.into(), event.place.clone().into()));
        let mut people: Vec<Guest> = event.guests.iter().filter(|_| method != Method::Reply).cloned().collect();
        if let Some(me) = invited.me.as_ref().and_then(|me| people.iter_mut().find(|guest| guest.address.same(&me.email))) {
            me.answer = invited.said;
        }
        let asks = event.organizer.as_ref().filter(|_| !invited.own && method == Method::Request).map(|organizer| tr!("event.from", name = organizer.display()));
        let people = (asks.is_some() || !people.is_empty()).then(|| {
            let coming = people.iter().filter(|guest| guest.answer == Some(Answer::Accepted)).count();
            let count = if coming > 0 { tr!("event.guests_coming", count = people.len(), coming = coming) } else { tr!("event.guests", count = people.len()) };
            let listed = (!people.is_empty()).then(|| {
                Popover::new(("guests", id as u64))
                    .trigger(Button::new(("show-guests", id as u64)).ghost().xsmall().px_1().ml(px(-4.)).text_color(muted).label(count).dropdown_caret(true))
                    .content(move |_, _, cx| guests(people.clone(), cx))
            });
            let two = asks.is_some() && listed.is_some();
            h_flex()
                .gap_1p5()
                .text_xs()
                .text_color(muted)
                .child(Icon::new(AppIcon::Users).size_3p5().flex_none())
                .children(asks.map(|asks| div().min_w_0().truncate().child(asks)))
                .when(two, |this| this.child("·"))
                .children(listed)
        });
        let asked = method == Method::Request && !cancelled && !over && !invited.own && event.organizer.is_some();
        let say = |answer: Answer, name: &'static str, label: SharedString, cx: &mut Context<Reader>| {
            let chosen = invited.said == Some(answer);
            let icon = if chosen { sign(Some(answer)).text_color(tint(Some(answer), cx)) } else { sign(Some(answer)) };
            ui::button((name, id as u64), Variant::Secondary, label).h(px(28.)).icon(icon).selected(chosen).on_click(cx.listener(move |this, _, _, cx| this.say(id, answer, cx)))
        };
        let answers = asked.then(|| {
            h_flex().flex_none().gap_1p5().child(say(Answer::Accepted, "accept", tr!("event.accept"), cx)).child(say(Answer::Tentative, "maybe", tr!("event.maybe"), cx)).child(say(
                Answer::Declined,
                "decline",
                tr!("event.decline"),
                cx,
            ))
        });
        let link = event.link.clone().filter(|_| !cancelled && !over);
        let join = link.map(|link| {
            ui::button(("join", id as u64), Variant::Secondary, tr!("event.join")).h(px(28.)).icon(AppIcon::Video).tooltip(link.clone()).on_click(move |_, _, cx| files::browse(&link, cx))
        });
        let keep = (method != Method::Reply && !cancelled).then(|| {
            ui::button(("keep-event", id as u64), Variant::Secondary, tr!("event.keep")).h(px(28.)).icon(AppIcon::CalendarPlus).on_click(cx.listener(move |this, _, _, cx| this.keep_event(id, cx)))
        });
        let file = entry.files.iter().find(|file| file.is_calendar()).cloned();
        let more = file.map(|file| {
            let reader = cx.weak_entity();
            ui::icon_button(("event-menu", id as u64), Variant::Ghost, IconName::Ellipsis, tr!("event.menu")).flex_none().dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                let (reader, file) = (reader.clone(), file.clone());
                menu.item(
                    PopupMenuItem::new(tr!("file.save_as"))
                        .icon(ui::in_menu(AppIcon::FileDown))
                        .on_click(move |_, window, cx| drop(reader.update(cx, |reader, cx| reader.save_as(file.clone(), window, cx)))),
                )
            })
        });
        let title = div().text_size(BODY).font_semibold().when(cancelled, |this| this.line_through().text_color(muted)).child(if event.title.is_empty() {
            tr!("event.untitled")
        } else {
            event.title.clone().into()
        });
        let buttons = (answers.is_some() || join.is_some() || keep.is_some())
            .then(|| h_flex().flex_wrap().gap_1p5().children(answers).child(div().flex_1()).child(h_flex().flex_none().gap_1p5().children(join).children(keep)));
        Some(
            v_flex()
                .id(("event", id as u64))
                .aria_label(tr!("event.name", title = event.title))
                .mx_4()
                .mb_4()
                .p_3()
                .gap_3()
                .rounded(theme.radius)
                .border_1()
                .border_color(theme.border)
                .bg(theme.muted.opacity(0.5))
                .child(
                    h_flex()
                        .items_start()
                        .gap_3()
                        .children(leaf)
                        .child(v_flex().flex_1().min_w_0().gap_1().children(news).child(title).children(when).children(repeat).children(place).children(people).children(comment))
                        .children(more),
                )
                .children(buttons)
                .into_any_element(),
        )
    }
}
