//! One message of the conversation: its head, the people in it, what stands over the text, and the text itself.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use betterletter_core::store::Mark;
use betterletter_core::{Address, Flags, Message, MessageId, Priority, Role as Purpose, Seal, find, html};
use gpui_kit::base::{ElementExt as _, TestSupportExt as _};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::text::{TextView, TextViewStyle};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use rust_i18n::t;

use super::find::Spot;
use super::menu::person_button;
use super::{Entry, Pieces, Reader, ReaderEvent, Text};
use crate::acts::Act;
use crate::pictures::{self, Picture, Pictures};
use crate::post::{folder_name, set_offline, start_of};
use crate::settings::Settings;
use crate::ui::icons::{AppIcon, filled};
use crate::ui::{self, BODY, TEXT, Variant, flag_color};
use crate::{dates, tr};

/// The name a person is shown by, with the address where the settings ask for it.
fn shown(address: &Address, cx: &App) -> String {
    if cx.global::<Settings>().short_names || address.name.is_empty() { address.display().to_string() } else { format!("{} <{}>", address.name, address.email) }
}

impl Reader {
    /// `to me, Anna and 3 others`.
    fn recipients(&self, message: &Message, cx: &App) -> String {
        let post = self.post.read(cx);
        let all: Vec<&Address> = message.to.iter().chain(&message.cc).chain(&message.bcc).collect();
        let name = |address: &Address| if cx.global::<Settings>().short_names { address.short().to_string() } else { shown(address, cx) };
        let names: Vec<String> = all.iter().take(3).map(|address| if post.is_me(address) { t!("reader.to_me").to_string() } else { name(address) }).collect();
        match all.len() {
            0 => t!("list.no_recipients").to_string(),
            1..=3 => t!("reader.to", names = names.join(", ")).to_string(),
            more => t!("reader.to_more", names = names.join(", "), count = more - 3).to_string(),
        }
    }

    pub(super) fn render_entry(&self, entry: &Entry, only: bool, now: &jiff::ZonedDateTime, window: &mut Window, cx: &mut Context<Reader>) -> AnyElement {
        if entry.is_draft() {
            return self.render_draft(entry, now, cx);
        }
        let theme = cx.theme().clone();
        let (id, muted) = (entry.message.id, theme.muted_foreground);
        let message = &entry.message;
        let post = self.post.read(cx);
        let mine = post.is_me(&message.from);
        let vip = post.sender(&message.from.email).is_some_and(|sender| sender.vip);
        let name: SharedString = if mine { tr!("list.me") } else { shown(&message.from, cx).into() };
        let avatar = ui::face(message.from.display().to_string(), &message.from.email, px(32.), cx);
        let flag = message.flags.color().map(|color| filled(AppIcon::Flag).size_3p5().flex_none().text_color(flag_color(color, cx)));
        let clip = (message.attachments > 0 && !entry.open).then(|| Icon::new(AppIcon::Paperclip).size_3p5().flex_none().text_color(muted));
        let locked = message.seal == Seal::Encrypted && !entry.open;
        let unread = !message.flags.has(Flags::SEEN);
        let priority = match message.priority {
            Priority::High => Some(
                div()
                    .id(("priority", id as u64))
                    .flex_none()
                    .text_xs()
                    .font_semibold()
                    .text_color(theme.danger)
                    .child("!!")
                    .tooltip(|window, cx| Tooltip::new(tr!("list.important")).build(window, cx)),
            ),
            _ => None,
        };
        let long = entry.open && !self.is_narrow();
        let when = div().id(("date", id as u64)).flex_none().text_xs().text_color(muted).child(if long { dates::long(message.date, now) } else { dates::short(message.date, now) }).tooltip({
            let full = dates::full(message.date, now.time_zone());
            move |window, cx| Tooltip::new(full.clone()).build(window, cx)
        });
        // The name of an open message is a button of its own, with what can be done about the person.
        let person_name = if entry.open && !mine {
            let button = Button::new(("person", id as u64)).ghost().h(px(22.)).px_1().max_w(px(420.)).text_size(BODY).text_color(theme.foreground).font_semibold().label(name);
            div().flex().flex_none().max_w(relative(0.8)).child(person_button(("person-box", id as u64), button, &message.from, &cx.weak_entity())).into_any_element()
        } else {
            div().flex_none().max_w(relative(0.7)).truncate().text_size(BODY).font_semibold().child(name).into_any_element()
        };
        let names = h_flex()
            .gap_1p5()
            .min_w_0()
            .child(person_name)
            .children(entry.open.then(|| self.render_seal(entry, cx)).flatten())
            .when(vip, |this| this.child(filled(IconName::Star).size_3().flex_none().text_color(theme.warning)))
            .children(priority)
            .when(long && !mine && !message.from.name.is_empty() && cx.global::<Settings>().short_names, |this| {
                this.child(div().min_w_0().truncate().text_xs().text_color(muted).child(message.from.email.clone()))
            });
        let under = if entry.open {
            let to = self.recipients(message, cx);
            h_flex()
                .id(("recipients", id as u64))
                .test_support()
                .role(gpui_kit::Role::Button)
                .aria_label(tr!("reader.details"))
                .aria_expanded(entry.details)
                .min_w_0()
                .gap_0p5()
                .text_xs()
                .text_color(muted)
                .hover(|this| this.text_color(theme.foreground))
                .child(div().min_w_0().truncate().child(to))
                .child(ui::chevron(("details", id as u64), entry.details).small())
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.toggle_details(id, cx);
                }))
                .into_any_element()
        } else {
            let start = start_of(&message.snippet, message.seal);
            h_flex().min_w_0().gap_1().text_xs().text_color(muted).when(locked, |this| this.child(super::seals::locked(cx))).child(div().min_w_0().truncate().child(start)).into_any_element()
        };
        let (menu, reader) = (self.message_menu(entry, cx), cx.weak_entity());
        let more = entry.open.then(|| {
            let fill = menu.clone();
            let button = ui::icon_button(("message-menu", id as u64), Variant::Ghost, IconName::Ellipsis, tr!("reader.message_menu"))
                .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, window, cx| fill(menu, window, cx));
            // Words that are chosen stay so for the answer that quotes them.
            div().keep_text_selection("words").child(button)
        });
        let head = h_flex()
            .id(("head", id as u64))
            .test_support()
            .w_full()
            .gap_3()
            .px_4()
            .py_3()
            .child(avatar)
            .child(v_flex().flex_1().min_w_0().gap_0p5().child(names).child(under))
            .child(h_flex().flex_none().gap_2().children(clip).children(flag).when(unread, |this| this.child(div().size_2().rounded_full().bg(theme.info))).child(when).children(more))
            .when(!only, |this| {
                this.role(gpui_kit::Role::Button)
                    .aria_label(tr!("reader.message_of", name = message.from.display()))
                    .aria_expanded(entry.open)
                    .on_click(cx.listener(move |this, _, window, cx| this.toggle(id, window, cx)))
            });
        // It opens under its head, and the details inside it do the same.
        let open = ui::motion::folding(("message-opens", id as u64), entry.open, window, cx);
        let inside = (open > 0.).then(|| {
            let shown = ui::motion::folding(("details-open", id as u64), entry.details, window, cx);
            let details = (shown > 0.).then(|| ui::motion::Reveal::fading(("details-fold", id as u64), shown, div().pb_3().child(self.render_details(entry, cx))));
            // The fields the user chose are always there; the details show them in their own place.
            let chosen = chosen_headers(entry, cx).filter(|_| !entry.details).map(|lines| v_flex().px_4().pb_3().gap_0p5().text_xs().children(lines));
            let chosen = ui::motion::at_times(("chosen-headers", id as u64), chosen, window, cx);
            let inside = v_flex().w_full().children(chosen).children(details).children(self.render_notes(entry, window, cx)).child(self.render_body(entry, now, window, cx));
            ui::motion::Reveal::fading(("message-fold", id as u64), open, inside)
        });
        ui::card(cx)
            .id(("message", id as u64))
            .test_support()
            .w_full()
            .overflow_hidden()
            .when(!entry.open, |this| this.hover(|this| this.bg(theme.foreground.opacity(0.02))))
            .when(self.current == Some(id) && self.entries.len() > 1, |this| this.border_color(theme.ring))
            .child(head)
            .children(inside)
            .context_menu(move |own, window, cx| Reader::pointed_menu(own, id, &menu, &reader, window, cx))
            .into_any_element()
    }

    /// Every address of a message, where it is, and the header fields the user wants to see.
    fn render_details(&self, entry: &Entry, cx: &mut Context<Reader>) -> impl IntoElement + use<> {
        let message = &entry.message;
        let theme = cx.theme().clone();
        let id = message.id;
        let reader = cx.weak_entity();
        let people = |name: &'static str, addresses: &[Address]| {
            let reader = reader.clone();
            let own = addresses.to_vec();
            h_flex().flex_1().min_w_0().flex_wrap().gap_x_2().children(own.into_iter().enumerate().map(move |(at, address)| {
                let label = if address.name.is_empty() { address.email.clone() } else { format!("{} <{}>", address.name, address.email) };
                let key = format!("{name}-{id}-{at}");
                let button = Button::new(SharedString::from(key.clone())).ghost().xsmall().px_1().max_w(px(520.)).label(label);
                person_button(SharedString::from(key + "-box"), button, &address, &reader)
            }))
        };
        let line = |name: SharedString, value: AnyElement| header_line(name, value, cx);
        let lists: [(&'static str, &[Address]); 5] =
            [("reader.from", std::slice::from_ref(&message.from)), ("reader.reply_to", &message.reply_to), ("compose.to", &message.to), ("compose.cc", &message.cc), ("compose.bcc", &message.bcc)];
        let people: Vec<Div> = lists.into_iter().filter(|(_, addresses)| !addresses.is_empty()).map(|(name, addresses)| line(tr!(name), people(name, addresses).into_any_element())).collect();
        let post = self.post.read(cx);
        let folder = post.folder(message.folder).map(|folder| match post.account(folder.account) {
            Some(account) if post.known.len() > 1 => format!("{} · {}", folder_name(folder), crate::post::account_name(account)),
            _ => folder_name(folder),
        });
        let extra = chosen_headers(entry, cx).filter(|_| !entry.all_headers).unwrap_or_default();
        let all = entry.all_headers.then(|| match &entry.headers {
            Some(headers) => div()
                .id(("headers", id as u64))
                .max_h(px(320.))
                .overflow_y_scroll()
                .pt_1()
                .font_family(theme.mono_font_family.clone())
                .child(TextView::html(("header-text", id as u64), format!("<p>{}</p>", html::escape(headers).replace('\n', "<br>"))).selectable(true))
                .into_any_element(),
            None => h_flex().gap_2().py_1().text_color(theme.muted_foreground).child(Spinner::new().xsmall()).child(tr!("reader.coming")).into_any_element(),
        });
        v_flex()
            .mx_4()
            .px_3()
            .py_2()
            .gap_0p5()
            .rounded(theme.radius)
            .bg(theme.muted)
            .text_xs()
            .children(people)
            .child(line(tr!("reader.date"), plain(dates::full(message.date, dates::now().time_zone()))))
            .children(folder.map(|folder| line(tr!("reader.mailbox"), plain(folder))))
            .children(extra)
            .children(all)
            .child(
                h_flex().pt_1().child(
                    Button::new(("all-headers", id as u64))
                        .xsmall()
                        .ghost()
                        .px_1()
                        .ml(px(-4.))
                        .label(if entry.all_headers { tr!("reader.fewer_headers") } else { tr!("command.headers") })
                        .on_click(cx.listener(move |this, _, _, cx| this.toggle_headers(id, cx))),
                ),
            )
    }

    /// What the user should know of the message before reading it.
    fn render_notes(&self, entry: &Entry, window: &mut Window, cx: &mut Context<Reader>) -> Vec<ui::motion::Reveal> {
        let (id, from) = (entry.message.id, entry.message.from.clone());
        let post = self.post.read(cx);
        let role = post.folder(entry.message.folder).and_then(|folder| folder.role);
        let blocked = post.sender(&from.email).is_some_and(|sender| sender.blocked);
        let blocked = blocked.then(|| {
            let unblock = from.clone();
            let button = Button::new(("unblock", id as u64))
                .xsmall()
                .outline()
                .label(tr!("sender.unblock"))
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(ReaderEvent::Mark(Mark::Blocked(false), unblock.clone()))));
            note(("blocked", id as u64), IconName::Ban.into(), tr!("reader.blocked"), cx).child(button)
        });
        let junk = if role == Some(Purpose::Junk) {
            let button = Button::new(("not-junk", id as u64)).xsmall().outline().label(tr!("list.not_junk")).on_click(cx.listener(move |this, _, _, cx| {
                let alone = this.alone(id);
                cx.emit(ReaderEvent::Act(Act::Inbox, alone));
            }));
            Some(note(("junk", id as u64), AppIcon::OctagonAlert.into(), tr!("reader.junk"), cx).child(button))
        } else if entry.message.flags.has(Flags::JUNK) && !entry.message.flags.has(Flags::NOT_JUNK) {
            let junk = Button::new(("is-junk", id as u64)).xsmall().ghost().label(tr!("reader.move_to_junk")).on_click(cx.listener(move |this, _, _, cx| {
                let alone = this.alone(id);
                cx.emit(ReaderEvent::Act(Act::Junk, alone));
            }));
            let button = Button::new(("not-junk", id as u64)).xsmall().outline().label(tr!("list.not_junk")).on_click(cx.listener(move |this, _, _, cx| {
                let alone = this.alone(id);
                cx.emit(ReaderEvent::Act(Act::Inbox, alone));
            }));
            Some(note(("junk", id as u64), AppIcon::OctagonAlert.into(), tr!("reader.looks_junk"), cx).child(junk).child(button))
        } else {
            None
        };
        let doubts = self.doubts(entry, cx);
        let withheld = matches!(&entry.text, Text::Here(shown) if shown.withheld).then(|| {
            let (trusted, secret) = (from.clone(), entry.message.seal == Seal::Encrypted);
            let always = (!secret).then(|| {
                Button::new(("pictures-always", id as u64)).xsmall().ghost().label(tr!("reader.pictures_always")).tooltip(from.email.clone()).on_click(cx.listener(move |this, _, _, cx| {
                    cx.emit(ReaderEvent::Mark(Mark::Trusted(true), trusted.clone()));
                    this.show_pictures(cx);
                }))
            });
            let once = Button::new(("pictures", id as u64)).xsmall().outline().label(tr!("reader.show_pictures")).on_click(cx.listener(move |this, _, _, cx| {
                if let Some(entry) = this.entry(id) {
                    entry.pictures = true;
                }
                this.read(id, cx);
            }));
            let text = if secret { tr!("reader.pictures_sealed") } else { tr!("reader.pictures_withheld") };
            note(("withheld", id as u64), AppIcon::Image.into(), text, cx).children(always).child(once)
        });
        [("seal-fold", doubts), ("blocked-fold", blocked), ("junk-fold", junk), ("withheld-fold", withheld)]
            .into_iter()
            .filter_map(|(name, note)| ui::motion::at_times((name, id as u64), note.map(|note| div().pb_3().child(note.mb_0())), window, cx))
            .collect()
    }

    /// A draft among the messages: a line that goes on with it.
    fn render_draft(&self, entry: &Entry, now: &jiff::ZonedDateTime, cx: &mut Context<Reader>) -> AnyElement {
        let theme = cx.theme();
        let (id, reader) = (entry.message.id, cx.weak_entity());
        let start = start_of(&entry.message.snippet, entry.message.seal);
        let text = if start.is_empty() { tr!("reader.empty_draft") } else { start };
        let lock = (entry.message.seal == Seal::Encrypted).then(|| super::seals::locked(cx));
        h_flex()
            .id(("message", id as u64))
            .test_support()
            .w_full()
            .gap_3()
            .px_4()
            .py_3()
            .rounded(theme.radius_lg)
            .border_1()
            .border_dashed()
            .border_color(theme.border)
            .child(Icon::new(AppIcon::FilePenLine).size_4().text_color(theme.muted_foreground))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_0p5()
                    .child(
                        h_flex()
                            .gap_2()
                            .text_size(TEXT)
                            .child(div().text_color(theme.danger).font_medium().child(tr!("list.draft")))
                            .child(div().text_xs().text_color(theme.muted_foreground).child(dates::short(entry.message.date, now))),
                    )
                    .child(h_flex().min_w_0().gap_1().text_xs().text_color(theme.muted_foreground).children(lock).child(div().min_w_0().truncate().child(text))),
            )
            .child(
                ui::button(("continue", id as u64), Variant::Secondary, tr!("reader.continue_draft"))
                    .h(px(28.))
                    .loading(self.editing == Some(id))
                    .on_click(cx.listener(move |this, _, window, cx| this.edit(id, window, cx))),
            )
            .context_menu(move |menu, _, _| Reader::draft_menu(menu, id, &reader))
            .into_any_element()
    }

    fn render_body(&self, entry: &Entry, now: &jiff::ZonedDateTime, window: &mut Window, cx: &mut Context<Reader>) -> AnyElement {
        let theme = cx.theme().clone();
        let id = entry.message.id;
        let state = |icon: AnyElement, text: SharedString| h_flex().px_4().pb_4().gap_2().text_size(TEXT).text_color(theme.muted_foreground).child(icon).child(text);
        let shown = match &entry.text {
            Text::Here(shown) => shown,
            Text::Failed => {
                return state(Icon::new(IconName::TriangleAlert).size_4().into_any_element(), tr!("reader.failed"))
                    .child(Button::new(("again", id as u64)).xsmall().label(tr!("reader.try_again")).on_click(cx.listener(move |this, _, _, cx| this.read_again(id, cx))))
                    .into_any_element();
            }
            Text::Closed(why) => return self.render_closed(id, why, cx),
            Text::Opening => return ui::patiently(("opening", id as u64), state(Spinner::new().small().into_any_element(), tr!("seal.opening"))),
            // A text that is here takes a few milliseconds: a spinner would only flicker.
            Text::No | Text::Reading => return div().h(px(64.)).into_any_element(),
            Text::Coming if self.post.read(cx).is_offline() => {
                return state(Icon::new(AppIcon::WifiOff).size_4().flex_none().into_any_element(), tr!("reader.offline"))
                    .child(Button::new(("online", id as u64)).xsmall().label(tr!("status.go_online")).on_click(|_, _, cx| set_offline(false, cx)))
                    .into_any_element();
            }
            Text::Coming => {
                let bars = div().px_4().pt_1().pb_5().child(ui::text_bars(&[0.92, 0.97, 0.88, 0.45]).id("bars").aria_label(tr!("reader.coming")));
                return ui::patiently(("coming", id as u64), bars);
            }
        };
        let text = match self.render_sheet(entry, false, &shown.own, window, cx) {
            Some(page) => page,
            None => div().px_4().pb_4().child(self.render_pieces("body", &shown.own, entry, cx)).into_any_element(),
        };
        let quote = (!shown.quote.is_empty()).then(|| {
            let open = entry.quoted;
            let unfolds = ui::motion::folding(("quote-opens", id as u64), open, window, cx);
            let quoted = (unfolds > 0.).then(|| {
                let text = match self.render_sheet(entry, true, &shown.quote, window, cx) {
                    // It has edges of its own.
                    Some(page) => div().pt_3().mx(px(-16.)).child(page),
                    None => div().pt_3().text_color(theme.muted_foreground).child(self.render_pieces("quote", &shown.quote, entry, cx)),
                };
                ui::motion::Reveal::fading(("quote-fold", id as u64), unfolds, text)
            });
            v_flex()
                .px_4()
                .pb_4()
                .child(h_flex().child(
                    Button::new(("quoted", id as u64)).xsmall().ghost().bg(theme.muted).icon(IconName::Ellipsis).tooltip(if open { tr!("reader.hide_quoted") } else { tr!("reader.quoted") }).on_click(
                        cx.listener(move |this, _, _, cx| {
                            this.hold = None;
                            if let Some(entry) = this.entry(id) {
                                entry.quoted = !entry.quoted;
                            }
                            cx.notify();
                        }),
                    ),
                ))
                .children(quoted)
        });
        let solid = entry.arrived.map_or(1., |arrived| ui::motion::come(arrived, cx.theme().motion_tokens().duration_normal, window, cx));
        v_flex()
            .w_full()
            .opacity(solid)
            .children(self.render_invitation(entry, now, cx))
            .child(text)
            .children(self.render_found(entry, window, cx))
            .children(quote)
            .children(self.render_files(entry, now, cx))
            .into_any_element()
    }

    pub(super) fn read_again(&mut self, id: MessageId, cx: &mut Context<Reader>) {
        if let Err(error) = self.post.read(cx).engine.fetch_body(id) {
            return cx.emit(ReaderEvent::Failed(error));
        }
        if let Some(entry) = self.entry(id) {
            entry.text = if matches!(entry.text, Text::Closed(_)) { Text::Opening } else { Text::Coming };
        }
        cx.notify();
    }

    /// A text with an edge for each level of quotes in it.
    fn render_pieces(&self, name: &'static str, pieces: &Pieces, entry: &Entry, cx: &mut Context<Reader>) -> Div {
        let sources = Arc::new(Sources::of(pieces, entry, cx));
        let id = entry.message.id;
        let drawn: Vec<(u8, AnyElement)> = pieces
            .iter()
            .enumerate()
            .map(|(at, (depth, html))| {
                let spot = Spot { message: id, quote: name == "quote", piece: at };
                let text = self.text_view(format!("{name}-{id}-{at}"), self.hits.marked(spot).unwrap_or(html).clone(), &sources, cx);
                // The words being looked for stand somewhere in it: as deep as the text before them is high.
                let sought = self.hits.sought(spot).map(|at| self.text_view(format!("{name}-{id}-sought"), find::up_to(html, at).into(), &sources, cx));
                let (drawn, reader) = (self.hits.drawn(), cx.weak_entity());
                let size = BODY * cx.global::<Settings>().zoom;
                let place = div().text_size(size).line_height(relative(1.55)).child(text).on_prepaint(move |bounds, window, cx| {
                    drawn.borrow_mut().insert(spot, bounds);
                    let Some(above) = &sought else { return };
                    let height = above.measure(bounds.size.width, window, cx).map_or(bounds.size.height, |size| size.height);
                    let _ = reader.update(cx, |reader, cx| reader.bring(bounds.top() + height, cx));
                });
                (*depth, place.into_any_element())
            })
            .collect();
        let plain = matches!(&entry.text, Text::Here(shown) if shown.plain);
        nest(drawn, 0, cx).font_family(ui::text_font(plain, cx))
    }

    fn text_view(&self, id: String, html: SharedString, sources: &Arc<Sources>, cx: &mut Context<Reader>) -> TextView {
        let zoom = cx.global::<Settings>().zoom;
        let html = if sources.missing.is_empty() { html } else { pictures::described(&html, &sources.missing).into() };
        let sources = sources.clone();
        let (clicked, hovered) = (cx.weak_entity(), cx.weak_entity());
        let dark = cx.theme().is_dark();
        let mut style = TextViewStyle { heading_base_font_size: BODY * zoom, is_dark: dark, ..TextViewStyle::default() };
        // A wide table scrolls in its frame; the message does not.
        style.table.overflow.x = Some(Overflow::Scroll);
        TextView::html(SharedString::from(id), html)
            .style(style)
            .selectable(true)
            .image_source(move |address| match sources.here.get(address.as_ref()) {
                Some(path) => path.clone().into(),
                // `data:` pictures are in the text itself.
                None if address.starts_with("data:") => address.clone().into(),
                _ => pictures::nothing(),
            })
            .on_link_click(move |address, click, window, cx| {
                // The right button has a menu for it.
                if !click.is_right_click() {
                    let _ = clicked.update(cx, |reader, cx| reader.follow(address, window, cx));
                }
            })
            .on_link_hover(move |address, _, cx| {
                let _ = hovered.update(cx, |reader, cx| {
                    let address = address.cloned();
                    if reader.over != address {
                        reader.over = address;
                        cx.notify();
                    }
                });
            })
    }
}

/// A header field with its name; as high as the small buttons, so that the words of a line stand on one line.
fn header_line(name: SharedString, value: AnyElement, cx: &App) -> Div {
    // `List-Unsubscribe` is wider than the names the app itself knows.
    let longest = cx.global::<Settings>().headers.iter().map(|name| name.len()).max().unwrap_or_default();
    let name = div().flex_none().w(px((longest as f32 * 6.6).clamp(92., 180.))).text_color(cx.theme().muted_foreground).child(name);
    h_flex().items_start().gap_2().line_height(px(20.)).child(name).child(value)
}

fn plain(text: String) -> AnyElement {
    div().flex_1().min_w_0().child(text).into_any_element()
}

/// The header fields the user added in the settings, as the server sent them; None while there is nothing to show.
fn chosen_headers(entry: &Entry, cx: &App) -> Option<Vec<Div>> {
    let headers = entry.headers.as_ref()?;
    let names = &cx.global::<Settings>().headers;
    let lines: Vec<Div> = names.iter().filter_map(|name| Some(header_line(name.clone().into(), plain(betterletter_core::mime::header(headers, name)?), cx))).collect();
    (!lines.is_empty()).then_some(lines)
}

/// Where the pictures of a text are on this computer, and those that do not come: their descriptions stand in for them.
#[derive(Default)]
struct Sources {
    here: HashMap<SharedString, PathBuf>,
    missing: Vec<SharedString>,
}

impl Sources {
    fn of(pieces: &Pieces, entry: &Entry, cx: &mut Context<Reader>) -> Sources {
        let mut sources = Sources::default();
        let known = Pictures::of(cx);
        for address in pieces.iter().flat_map(|(_, html)| pictures::addresses(html)) {
            if let Some(cid) = address.strip_prefix("cid:") {
                match entry.files.iter().find(|file| file.cid.as_deref() == Some(cid)) {
                    Some(file) => sources.here.extend(file.path.clone().map(|path| (address, path))),
                    None => sources.missing.push(address),
                }
            } else if pictures::is_from_network(&address) {
                match known.update(cx, |known, cx| known.want(&address, cx)) {
                    Picture::Here(path) => sources.here.extend([(address, path)]),
                    Picture::Failed => sources.missing.push(address),
                    Picture::Coming => {}
                }
            }
        }
        sources
    }
}

/// Puts what is deeper in quotes than `level` behind an edge, and what is deeper still behind one more.
fn nest(pieces: Vec<(u8, AnyElement)>, level: u8, cx: &App) -> Div {
    let mut out = v_flex().w_full().gap_2();
    let mut deeper: Vec<(u8, AnyElement)> = Vec::new();
    let theme = cx.theme();
    // Real mail does not go deeper than this, and one made to does not get a stack to break.
    let last = level >= 8;
    let wrap = |deeper: Vec<(u8, AnyElement)>| {
        let edge = if !cx.global::<Settings>().quote_colors { theme.border } else { [theme.blue, theme.green, theme.magenta, theme.yellow, theme.cyan][usize::from(level) % 5].opacity(0.7) };
        div().pl_3().border_l_2().border_color(edge).text_color(theme.muted_foreground).child(nest(deeper, level + 1, cx))
    };
    for (depth, element) in pieces {
        if depth > level && !last {
            deeper.push((depth, element));
            continue;
        }
        if !deeper.is_empty() {
            out = out.child(wrap(std::mem::take(&mut deeper)));
        }
        out = out.child(element);
    }
    if !deeper.is_empty() {
        out = out.child(wrap(deeper));
    }
    out
}

/// A line over a text, for its buttons to follow.
pub(super) fn note(id: impl Into<ElementId>, icon: Icon, text: SharedString, cx: &App) -> Stateful<Div> {
    let theme = cx.theme();
    h_flex()
        .id(id)
        .mx_4()
        .mb_3()
        .pl_3()
        .pr_1p5()
        .py_1p5()
        .gap_2()
        .rounded(theme.radius)
        .bg(theme.muted)
        .text_xs()
        .text_color(theme.secondary_foreground)
        // Without room for the text beside them the buttons go under it.
        .flex_wrap()
        .child(icon.size_4().flex_none())
        .child(div().flex_1().min_w(px(150.)).child(text))
}
