//! Dates, places, phone numbers, flights and parcels a message names, each with what can be done about it.

use betterletter_core::ics::{self, When};
use betterletter_core::{Error, MessageId, compose, html, oauth};
use gpui_kit::component::button::Button;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _, StyledExt as _, h_flex};
use gpui_kit::*;

use super::answers::file_name;
use super::{Entry, Reader, ReaderEvent, Text};
use crate::acts::Act;
use crate::detect::{self, Found, What};
use crate::ui::icons::AppIcon;
use crate::{dates, files, share, tr, ui};

fn icon(what: &What) -> Icon {
    match what {
        What::Date(..) => IconName::Calendar.into(),
        What::Place => AppIcon::MapPin.into(),
        What::Phone => AppIcon::Phone.into(),
        What::Flight(_) => AppIcon::Plane.into(),
        What::Parcel(..) => AppIcon::Package.into(),
    }
}

impl Reader {
    /// Looks through what the sender wrote, once its text is here.
    pub(super) fn find_things(&mut self, id: MessageId, cx: &mut Context<Reader>) {
        let Some(entry) = self.entry(id) else { return };
        let Text::Here(shown) = &entry.text else { return };
        if entry.looked || entry.is_draft() {
            return;
        }
        entry.looked = true;
        let text = shown.own.iter().filter(|(depth, _)| *depth == 0).map(|(_, text)| html::to_text(text)).collect::<Vec<_>>().join("\n");
        let by_machine = !entry.message.list.is_empty() || entry.message.unsubscribe.is_some();
        let sent = entry.message.date;
        let found = detect::look(text, sent, by_machine, cx);
        cx.spawn(async move |this, cx| {
            let found = found.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(entry) = this.entry(id).filter(|_| !found.is_empty()) {
                    entry.found = found;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Hands a date to the system's calendar as an event named like the message.
    fn keep_date(&mut self, id: MessageId, start: When, end: Option<When>, line: &str, cx: &mut Context<Reader>) {
        let Some(entry) = self.entry(id) else { return };
        let title = compose::bare(&entry.message.subject).to_string();
        // One place in the message is the place of the event.
        let mut places = entry.found.iter().filter(|found| found.what == What::Place);
        let place = places.next().filter(|_| places.next().is_none()).map(|found| found.text.clone()).unwrap_or_default();
        let name = format!("{}.ics", file_name(&title));
        let made = share::place(&name).and_then(|path| std::fs::write(&path, ics::made(&title, &place, line, start, end, oauth::now())).map(|()| path));
        match made {
            Ok(path) => files::open(&path, cx),
            Err(error) => cx.emit(ReaderEvent::Failed(Error::file(name.as_ref(), error))),
        }
    }

    fn found_menu(menu: PopupMenu, reader: &WeakEntity<Reader>, id: MessageId, found: &Found) -> PopupMenu {
        let item = |label: SharedString, icon: Icon| PopupMenuItem::new(label).icon(ui::in_menu(icon));
        let browse = |label: SharedString, icon: Icon, address: String| item(label, icon).on_click(move |_, _, cx| files::browse(&address, cx));
        let menu = match &found.what {
            What::Date(start, end) => {
                let (start, end, line, now) = (*start, *end, found.line.clone(), dates::now());
                let (keeps, reminds) = (reader.clone(), reader.clone());
                let at = dates::morning(start, &now);
                let menu = menu
                    .label(dates::span(start, end, &now))
                    .item(item(tr!("found.keep"), AppIcon::CalendarPlus.into()).on_click(move |_, _, cx| drop(keeps.update(cx, |reader, cx| reader.keep_date(id, start, end, &line, cx)))));
                match at.filter(|at| *at > now.timestamp().as_second()) {
                    Some(at) => menu.item(
                        item(tr!("found.remind"), AppIcon::AlarmClock.into())
                            .on_click(move |_, _, cx| drop(reminds.update(cx, |reader, cx| cx.emit(ReaderEvent::Act(Act::Remind(Some(at)), reader.alone(id)))))),
                    ),
                    None => menu,
                }
            }
            What::Phone => menu.item(browse(tr!("found.call"), AppIcon::Phone.into(), format!("tel:{}", found.number()))).item(browse(
                tr!("found.text"),
                AppIcon::MessageCircle.into(),
                format!("sms:{}", found.number()),
            )),
            What::Place => menu.item(browse(tr!("found.map"), AppIcon::MapPin.into(), found.address().unwrap_or_default())),
            What::Flight(_) => menu.item(browse(tr!("found.flight"), AppIcon::Plane.into(), found.address().unwrap_or_default())),
            What::Parcel(..) => menu.item(browse(tr!("found.track"), AppIcon::Package.into(), found.address().unwrap_or_default())),
        };
        let words = found.text.clone();
        menu.item(item(tr!("menu.copy"), IconName::Copy.into()).on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(words.clone()))))
    }

    /// What the message names, in a row under its text.
    pub(super) fn render_found(&self, entry: &Entry, window: &mut Window, cx: &mut Context<Reader>) -> Option<AnyElement> {
        let id = entry.message.id;
        // The card of an invitation says when and where.
        let shown = entry.invitation.is_none() && !entry.found.is_empty();
        let muted = cx.theme().muted_foreground;
        let reader = cx.weak_entity();
        let now = dates::now();
        let chips = entry.found.iter().enumerate().map(|(at, found)| {
            let label = match &found.what {
                What::Date(start, _) => dates::brief(*start, &now),
                What::Parcel(carrier, _) => format!("{} {}", carrier.name(), found.text),
                _ => found.text.clone(),
            };
            let (reader, found) = (reader.clone(), found.clone());
            Button::new(("found", at))
                .outline()
                .xsmall()
                .h(px(26.))
                .px_2()
                .max_w(px(300.))
                .child(h_flex().min_w_0().gap_1p5().text_xs().font_normal().child(icon(&found.what).size_3p5().flex_none().text_color(muted)).child(div().min_w_0().truncate().child(label.clone())))
                .accessibility_label(label)
                .dropdown_menu(move |menu, _, _| Reader::found_menu(menu, &reader, id, &found))
        });
        let row = h_flex().id(("things", id as u64)).aria_label(tr!("found.name")).flex_wrap().gap_1p5().px_4().pb_4().children(chips);
        Some(ui::motion::folded(("found-fold", id as u64), shown, row, window, cx)?.into_any_element())
    }
}
