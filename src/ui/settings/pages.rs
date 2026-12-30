//! The pages about the app itself: general matters, looks, reading, writing and privacy.

use betterletter_core::engine::{Check, Muted};
use betterletter_core::store::Mark;
use gpui_kit::base::{Radio, RadioGroup};
use gpui_kit::component::button::Button;
use gpui_kit::component::menu::DropdownMenu as _;
use gpui_kit::component::setting::{SettingField, SettingGroup, SettingItem, SettingPage};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::SettingsWindow;
use super::certificates::{self, Certificates};
use super::fields::{addresses, font, pick, switch, words};
use crate::contacts::{Access, Contacts};
use crate::mailer::Mailers;
use crate::post::{Post, account_name};
use crate::settings::{
    self, Appearance, Badge, Column, Discard, LIST_SIZES, Language, Layout, Notify, PictureSize, Pictures, Previews, Reading, SIZES, SelfCopy, Settings, Spelling, Tidy, picture_size_name,
};
use crate::ui::choice::{Pick, choice};
use crate::ui::icons::{AppIcon, LOOKS};
use crate::ui::mail_list::choose_columns;
use crate::ui::{self, TEXT, Variant};
use crate::update::{self, CURRENT, Updates};
use crate::{files, notify, tr};

fn sizes(sizes: &[f32]) -> Vec<Pick<f32>> {
    sizes.iter().map(|size| Pick::new(*size, format!("{} %", (size * 100.).round()))).collect()
}

fn mailer(mailers: &Mailers, page: &WeakEntity<SettingsWindow>) -> SettingItem {
    let (mailers, page) = (mailers.clone(), page.clone());
    let field = SettingField::render(move |_, _, _| {
        let picks = mailers.all.iter().map(|program| Pick::new(program.path.clone(), program.name.clone())).collect();
        let page = page.clone();
        choice("mailer", tr!("settings.mailer"), &mailers.chosen.clone().unwrap_or_default(), picks, move |path, _, cx| drop(page.update(cx, |page, cx| page.choose_mailer(&path, cx))))
    });
    SettingItem::new(tr!("settings.mailer"), field).id("mailer").description(tr!("settings.mailer_note"))
}

/// The sound of new mail, played as it is chosen.
fn sound() -> SettingItem {
    let changed = |cx: &App| cx.global::<Settings>().sound != Settings::default().sound;
    let reset = |_: &mut Window, cx: &mut App| settings::change(cx, |settings| settings.sound = Settings::default().sound);
    let sounds = notify::sounds();
    let field = SettingField::render(move |_, _, cx| {
        let mut picks = vec![Pick::new(String::new(), tr!("settings.no_sound")), Pick::Line];
        picks.extend(sounds.iter().map(|name| Pick::new(name.clone(), name.clone())));
        choice("sound", tr!("settings.sound"), &cx.global::<Settings>().sound, picks, |name: String, _, cx| {
            notify::play(&name);
            settings::change(cx, |settings| settings.sound = name);
        })
    });
    SettingItem::new(tr!("settings.sound"), field.on_reset(changed, reset)).id("sound")
}

fn downloads() -> SettingItem {
    let field = SettingField::render(|_, _, cx| {
        let folder = files::downloads(cx);
        let name = folder.file_name().map_or_else(|| folder.display().to_string(), |name| name.to_string_lossy().into_owned());
        h_flex().gap_2().child(div().max_w(px(180.)).truncate().text_size(TEXT).text_color(cx.theme().muted_foreground).child(name)).child(
            ui::button("downloads", Variant::Secondary, tr!("settings.choose_folder")).h(px(28.)).on_click(|_, _, cx| {
                let picked = files::pick(files::Wanted::Folder, tr!("settings.use_folder"), cx);
                cx.spawn(async move |cx| {
                    if let Some(folder) = picked.await.into_iter().next() {
                        cx.update(|cx| settings::change(cx, |settings| settings.downloads = Some(folder)));
                    }
                })
                .detach();
            }),
        )
    });
    let changed = |cx: &App| cx.global::<Settings>().downloads.is_some();
    let reset = |_: &mut Window, cx: &mut App| settings::change(cx, |settings| settings.downloads = None);
    SettingItem::new(tr!("settings.downloads"), field.on_reset(changed, reset)).id("downloads-folder")
}

/// Whether the app looks into the address book, what it found there, or what keeps it from that.
fn people(cx: &App) -> SettingGroup {
    let contacts = Contacts::of(cx).read(cx);
    let (access, on) = (contacts.access, cx.global::<Settings>().contacts == Some(true));
    let closed = on && access == Access::Closed;
    let note = match contacts.people {
        _ if access == Access::None => tr!("settings.contacts_none"),
        _ if closed => tr!("settings.contacts_closed"),
        Some(people) => tr!("settings.contacts_here", people = people, groups = contacts.groups.len()),
        None => tr!("settings.contacts_note"),
    };
    let field = SettingField::render(move |options, _, _| ui::switch("contacts", tr!("settings.contacts"), on, |on, _, cx| Contacts::turn(on, cx)).disabled(options.is_disabled()));
    let item = SettingItem::new(tr!("settings.contacts"), field).id("contacts").description(note).disabled(access == Access::None);
    let open = SettingItem::render(|_, _, _| {
        h_flex().child(
            ui::button("open-system-settings", Variant::Secondary, tr!("settings.contacts_open"))
                .h(px(28.))
                .on_click(|_, _, cx| files::browse("x-apple.systempreferences:com.apple.preference.security?Privacy_Contacts", cx)),
        )
    });
    let group = SettingGroup::new().title(tr!("settings.people")).item(item);
    if closed { group.item(open) } else { group }
}

/// The version of the app, and what is known of a newer one.
fn version(cx: &App) -> SettingItem {
    let updates = Updates::of(cx).read(cx);
    let (found, can_look) = (updates.release().is_some(), updates.can_look());
    let field = SettingField::render(move |_, _, _| {
        if found {
            return ui::button("show-version", Variant::Primary, tr!("update.show")).h(px(28.)).on_click(|_, _, cx| update::show_in_main(cx)).into_any_element();
        }
        if !cfg!(target_os = "macos") {
            return Empty.into_any_element();
        }
        let look = |_: &ClickEvent, _: &mut Window, cx: &mut App| Updates::of(cx).update(cx, |updates, cx| updates.look(false, cx));
        ui::button("look-for-version", Variant::Secondary, tr!("update.look")).h(px(28.)).disabled(!can_look).on_click(look).into_any_element()
    });
    SettingItem::new(tr!("settings.version", version = CURRENT), field).id("version").description(updates.status())
}

pub fn general(mailers: &Mailers, page: &WeakEntity<SettingsWindow>, cx: &App) -> SettingPage {
    let checks = [Check::Always, Check::Every(1), Check::Every(5), Check::Every(15), Check::Every(30), Check::Every(60), Check::ByHand];
    let checks = checks.into_iter().map(|check| {
        let name = match check {
            Check::Always => tr!("settings.check_always"),
            Check::Every(1) => tr!("settings.check_minute"),
            Check::Every(60) => tr!("settings.check_hour"),
            Check::Every(minutes) => tr!("settings.check_minutes", count = minutes),
            Check::ByHand => tr!("settings.check_by_hand"),
        };
        Pick::new(check, name)
    });
    let notify = vec![
        Pick::new(Notify::Inbox, tr!("settings.notify_inbox")),
        Pick::new(Notify::Vips, tr!("settings.notify_vips")),
        Pick::new(Notify::Contacts, tr!("settings.notify_contacts")),
        Pick::new(Notify::All, tr!("settings.notify_all")),
        Pick::Line,
        Pick::new(Notify::Nothing, tr!("settings.notify_nothing")),
    ];
    let badge = vec![Pick::new(Badge::Inbox, tr!("settings.badge_inbox")), Pick::new(Badge::All, tr!("settings.badge_all")), Pick::new(Badge::Nothing, tr!("settings.badge_nothing"))];
    let tidy = vec![Pick::new(Tidy::Never, tr!("settings.tidy_never")), Pick::new(Tidy::WithMessage, tr!("settings.tidy_with_message")), Pick::new(Tidy::OnQuit, tr!("settings.tidy_on_quit"))];
    let muted = vec![
        Pick::new(Muted::Keep, tr!("settings.muted_keep")),
        Pick::new(Muted::Read, tr!("settings.muted_read")),
        Pick::new(Muted::Archive, tr!("settings.muted_archive")),
        Pick::new(Muted::Delete, tr!("settings.muted_delete")),
    ];
    let languages = vec![Pick::new(Language::System, tr!("settings.by_system")), Pick::new(Language::English, "English"), Pick::new(Language::Polish, "Polski")];
    let mut updates = SettingGroup::new().title(tr!("settings.updates_title")).item(version(cx));
    // Elsewhere what installed the app brings newer ones too.
    if cfg!(target_os = "macos") {
        updates = updates
            .item(switch("updates", tr!("settings.updates"), |settings| settings.updates, |settings, on| settings.updates = on).description(tr!("settings.updates_note")))
            .item(switch("betas", tr!("settings.betas"), |settings| settings.betas, |settings, on| settings.betas = on).description(tr!("settings.betas_note")));
    }
    let page = SettingPage::new(tr!("settings.general"))
        .icon(IconName::Settings)
        .group(SettingGroup::new().item(mailer(mailers, page)).item(pick(
            "language",
            tr!("settings.language"),
            languages,
            |settings| settings.language,
            |settings, language| settings.language = language,
        )))
        .group(updates)
        .group(
            SettingGroup::new()
                .title(tr!("settings.new_mail"))
                .item(pick("check", tr!("settings.check"), checks.collect(), |settings| settings.engine.check, |settings, check| settings.engine.check = check).description(tr!("settings.check_note")))
                .item(pick("notify", tr!("settings.notify"), notify, |settings| settings.notify, |settings, notify| settings.notify = notify))
                .item(sound())
                .item(switch("sounds", tr!("settings.sounds"), |settings| settings.sounds, |settings, on| settings.sounds = on))
                .item(pick("badge", tr!(crate::here_or("settings.badge", "settings.badge_here")), badge, |settings| settings.badge, |settings, badge| settings.badge = badge))
                .item(pick("muted", tr!("settings.muted"), muted, |settings| settings.engine.muted, |settings, muted| settings.engine.muted = muted).description(tr!("settings.muted_note"))),
        )
        .group(
            SettingGroup::new()
                .title(tr!("settings.files"))
                .item(downloads())
                .item(pick("tidy", tr!("settings.tidy"), tidy, |settings| settings.tidy, |settings, tidy| settings.tidy = tidy).description(tr!("settings.tidy_note"))),
        )
        .group(
            SettingGroup::new()
                .title(tr!("settings.search"))
                .item(switch("search-junk", tr!("settings.search_junk"), |settings| settings.search_junk, |settings, on| settings.search_junk = on))
                .item(switch("search-trash", tr!("settings.search_trash"), |settings| settings.search_trash, |settings, on| settings.search_trash = on))
                .item(
                    switch("search-sealed", tr!("settings.search_sealed"), |settings| settings.engine.search_sealed, |settings, on| settings.engine.search_sealed = on)
                        .description(tr!("settings.search_sealed_note")),
                ),
        );
    // Only macOS has an address book for all apps.
    if cfg!(target_os = "macos") { page.group(people(cx)) } else { page }
}

/// The look of the Dock icon: the chosen one large, and all of them beside it.
fn icon() -> SettingItem {
    let changed = |cx: &App| cx.global::<Settings>().icon != Settings::default().icon;
    let reset = |_: &mut Window, cx: &mut App| settings::change(cx, |settings| settings.icon = Settings::default().icon);
    let picker = SettingItem::render(|options, _, cx| {
        let narrow = options.layout() == Axis::Vertical;
        let kept = &cx.global::<Settings>().icon;
        let chosen = LOOKS.iter().find(|(look, _)| look == kept).unwrap_or(&LOOKS[0]).0;
        let theme = cx.theme();
        let looks = LOOKS.iter().map(|&(look, _)| {
            let name = tr!(look);
            Radio::new(look)
                .checked(look == chosen)
                .accessibility_label(name.clone())
                .tooltip(move |window, cx| Tooltip::new(name.clone()).build(window, cx))
                .on_change(move |_, _, _, cx| settings::change(cx, |settings| settings.icon = look.into()))
                .aspect_square()
                .rounded(theme.radius_lg)
                .border_2()
                .border_color(if look == chosen { theme.foreground } else { transparent_black() })
                .when(look != chosen, |this| this.hover(|this| this.bg(theme.secondary_hover)))
                .focus_visible(|this| {
                    this.bg(theme.background).shadow(vec![BoxShadow { color: theme.ring.opacity(0.5), offset: point(px(0.), px(0.)), blur_radius: px(0.), spread_radius: px(3.), inset: false }])
                })
                .child(img(look).size_full())
        });
        h_flex()
            .when(narrow, |this| this.flex_col())
            .gap_4()
            .child(v_flex().flex_none().w(px(148.)).items_center().text_sm().child(img(chosen).size(px(128.))).child(tr!(chosen)))
            .child(RadioGroup::new("icon-looks").aria_label(tr!("settings.icon")).w_full().min_w_0().grid().grid_cols(if narrow { 5 } else { 7 }).gap(px(6.)).children(looks))
    });
    picker.on_reset(changed, reset).id("icon").keywords([tr!("settings.icon")])
}

pub fn looks() -> SettingPage {
    let appearance = vec![Pick::new(Appearance::System, tr!("settings.by_system")), Pick::new(Appearance::Light, tr!("settings.light")), Pick::new(Appearance::Dark, tr!("settings.dark"))];
    SettingPage::new(tr!("settings.looks"))
        .icon(IconName::Palette)
        .group(
            SettingGroup::new()
                .item(pick("appearance", tr!("settings.appearance"), appearance, |settings| settings.appearance, |settings, appearance| settings.appearance = appearance))
                // Elsewhere an app cannot change its icon while it runs.
                .items(cfg!(target_os = "macos").then(icon)),
        )
        .group(
            SettingGroup::new()
                .title(tr!("settings.in_list"))
                .item(pick("list-text", tr!("settings.list_text"), sizes(LIST_SIZES), |settings| settings.list_text, |settings, size| settings.list_text = size))
                .item(font("list-font", tr!("settings.list_font"), |settings| settings.list_font.clone(), |settings, font| settings.list_font = font)),
        )
        .group(
            SettingGroup::new()
                .title(tr!("settings.in_messages"))
                .item(
                    pick("zoom", tr!("settings.text_size"), sizes(&SIZES), |settings| settings.zoom, |settings, size| settings.zoom = size)
                        .description(tr!(crate::here_or("settings.text_size_note", "settings.text_size_note_here"))),
                )
                .item(font("text-font", tr!("settings.text_font"), |settings| settings.text_font.clone(), |settings, font| settings.text_font = font))
                .item(font("fixed-font", tr!("settings.fixed_font"), |settings| settings.fixed_font.clone(), |settings, font| settings.fixed_font = font))
                .item(switch("fixed-plain", tr!("settings.fixed_plain"), |settings| settings.fixed_plain, |settings, on| settings.fixed_plain = on))
                .item(switch("quote-colors", tr!("settings.quote_colors"), |settings| settings.quote_colors, |settings, on| settings.quote_colors = on)),
        )
}

/// Which columns the compact list has; they are moved and pulled in the list itself.
fn columns(cx: &App) -> SettingItem {
    let field = SettingField::render(|_, _, cx| {
        let label = tr!("columns.count", count = cx.global::<Settings>().columns.len(), all = Column::ALL.len());
        let button = Button::new("columns").small().outline().h(px(28.)).text_size(TEXT).label(label.clone()).dropdown_caret(true).accessibility_label(format!("{}: {label}", tr!("columns.name")));
        button.dropdown_menu_with_anchor(Anchor::TopRight, |menu, _, cx| choose_columns(menu.min_w(px(160.)), cx))
    });
    SettingItem::new(tr!("columns.name"), field).id("columns").description(tr!("settings.columns_note")).disabled(!cx.global::<Settings>().compact)
}

pub fn reading(cx: &App) -> SettingPage {
    let density = vec![Pick::With(false, tr!("settings.comfortable"), AppIcon::LayoutList.into()), Pick::With(true, tr!("settings.compact"), AppIcon::Table2.into())];
    let layout = vec![
        Pick::With(Layout::Side, tr!("settings.layout_side"), IconName::PanelRight.into()),
        Pick::With(Layout::Below, tr!("settings.layout_below"), IconName::PanelBottom.into()),
        Pick::With(Layout::Hidden, tr!("settings.layout_hidden"), AppIcon::AppWindow.into()),
    ];
    let preview = (0..=5).map(|lines| Pick::new(lines, if lines == 0 { tr!("settings.preview_none") } else { tr!("settings.preview_lines", count = lines) }));
    let read = [(Reading::Soon, tr!("settings.read_soon"))]
        .into_iter()
        .chain([10, 20, 30, 50].map(|tenths| (Reading::After(tenths), tr!("settings.read_after", count = tenths / 10))))
        .chain([(Reading::ByHand, tr!("settings.read_by_hand"))])
        .map(|(reading, name)| Pick::new(reading, name));
    // Of these a compact list has columns, or no room for them.
    let compact = cx.global::<Settings>().compact;
    let discard = vec![Pick::With(Discard::Trash, tr!("settings.discard_trash"), AppIcon::Trash.into()), Pick::With(Discard::Archive, tr!("settings.discard_archive"), AppIcon::Archive.into())];
    SettingPage::new(tr!("settings.reading"))
        .icon(AppIcon::MailOpen)
        .group(
            SettingGroup::new()
                .title(tr!("settings.list"))
                .item(pick("density", tr!("settings.density"), density, |settings| settings.compact, |settings, compact| settings.compact = compact))
                .item(columns(cx))
                .item(pick("layout", tr!("settings.layout"), layout, |settings| settings.layout, |settings, layout| settings.layout = layout))
                .item(pick("preview", tr!("settings.preview"), preview.collect(), |settings| settings.preview, |settings, lines| settings.preview = lines))
                .item(switch("conversations", tr!("settings.conversations"), |settings| settings.conversations, |settings, on| settings.conversations = on))
                .item(switch("categories", tr!("settings.categories"), |settings| settings.categories, |settings, on| settings.categories = on).description(tr!("settings.categories_note")))
                .item(
                    switch("addressed", tr!("settings.addressed"), |settings| settings.addressed, |settings, on| settings.addressed = on).description(tr!("settings.addressed_note")).disabled(compact),
                )
                .item(switch("avatars", tr!("settings.avatars"), |settings| settings.avatars, |settings, on| settings.avatars = on).disabled(compact))
                .item(switch("sizes", tr!("settings.sizes"), |settings| settings.sizes, |settings, on| settings.sizes = on).disabled(compact))
                .item(switch("bold-unread", tr!("settings.bold_unread"), |settings| settings.bold_unread, |settings, on| settings.bold_unread = on))
                .item(pick("discard", tr!("settings.discard"), discard, |settings| settings.discard, |settings, discard| settings.discard = discard).description(tr!("settings.discard_note"))),
        )
        .group(
            SettingGroup::new()
                .title(tr!("settings.conversation"))
                .item(pick("read", tr!("settings.read"), read.collect(), |settings| settings.reading, |settings, reading| settings.reading = reading))
                .item(switch("related", tr!("settings.related"), |settings| settings.related, |settings, on| settings.related = on).description(tr!("settings.related_note")))
                .item(switch("newest-first", tr!("settings.newest_first"), |settings| settings.newest_first, |settings, on| settings.newest_first = on))
                .item(switch("short-names", tr!("settings.short_names"), |settings| settings.short_names, |settings, on| settings.short_names = on))
                .item(
                    words("headers", tr!("settings.headers"), "X-Mailer, List-Id".into(), |settings| settings.headers.join(", "), |settings, text| settings.headers = listed(&text))
                        .description(tr!("settings.headers_note")),
                ),
        )
}

/// What stands between commas, without empty places.
fn listed(text: &str) -> Vec<String> {
    text.split([',', ';', '\n']).map(str::trim).filter(|part| !part.is_empty()).map(str::to_string).collect()
}

/// Endings of addresses, as `example.com`, however they were typed.
fn domains(text: &str) -> Vec<String> {
    listed(text).iter().map(|domain| domain.rsplit('@').next().unwrap_or_default().trim_start_matches("*.").to_lowercase()).filter(|domain| !domain.is_empty()).collect()
}

pub fn writing(cx: &App) -> SettingPage {
    let format = vec![Pick::new(false, tr!("settings.format_rich")), Pick::new(true, tr!("settings.format_plain"))];
    let spelling =
        vec![Pick::new(Spelling::Typing, tr!("settings.spelling_typing")), Pick::new(Spelling::Sending, tr!("settings.spelling_sending")), Pick::new(Spelling::Never, tr!("settings.spelling_never"))];
    let previews =
        vec![Pick::new(Previews::Asked, tr!("settings.previews_asked")), Pick::new(Previews::Always, tr!("settings.previews_always")), Pick::new(Previews::Never, tr!("settings.previews_never"))];
    let copy = vec![Pick::new(SelfCopy::No, tr!("settings.copy_no")), Pick::new(SelfCopy::Cc, tr!("settings.copy_cc")), Pick::new(SelfCopy::Bcc, tr!("settings.copy_bcc"))];
    let mut from = vec![Pick::new(None, tr!("settings.from_open")), Pick::Line];
    from.extend(Post::of(cx).read(cx).accounts.iter().map(|account| Pick::new(Some(account.id), account_name(account))));
    let undo = [0u32, 5, 10, 20, 30, 60].into_iter().map(|seconds| Pick::new(seconds, if seconds == 0 { tr!("settings.undo_off") } else { tr!("settings.undo_seconds", count = seconds) }));
    let pictures = PictureSize::ALL.into_iter().map(|size| Pick::new(size, picture_size_name(size)));
    let mut first = SettingGroup::new()
        .title(tr!("settings.new_messages"))
        .item(pick("format", tr!("settings.format"), format, |settings| settings.plain, |settings, plain| settings.plain = plain))
        .item(pick("writes-from", tr!("settings.writes_from"), from, |settings| settings.writes_from, |settings, account| settings.writes_from = account));
    // The words are checked by macOS.
    if cfg!(target_os = "macos") {
        first = first.item(pick("spelling", tr!("settings.spelling"), spelling, |settings| settings.spelling, |settings, spelling| settings.spelling = spelling)).item(
            switch("grammar", tr!("settings.grammar"), |settings| settings.grammar, |settings, on| settings.grammar = on)
                .description(tr!("settings.grammar_note"))
                .disabled(cx.global::<Settings>().spelling != Spelling::Typing),
        );
    }
    SettingPage::new(tr!("settings.writing"))
        .icon(AppIcon::SquarePen)
        .group(
            first
                .item(
                    switch("open-groups", tr!("settings.open_groups"), |settings| settings.open_groups, |settings, on| settings.open_groups = on)
                        .description(tr!("settings.open_groups_note"))
                        .disabled(Contacts::of(cx).read(cx).groups.is_empty()),
                )
                .item(pick("self-copy", tr!("settings.self_copy"), copy, |settings| settings.self_copy, |settings, copy| settings.self_copy = copy))
                .item(
                    words("own-domains", tr!("settings.own_domains"), "example.com".into(), |settings| settings.own_domains.join(", "), |settings, text| settings.own_domains = domains(&text))
                        .description(tr!("settings.own_domains_note")),
                )
                .item(pick("picture-size", tr!("settings.picture_size"), pictures.collect(), |settings| settings.picture_size, |settings, size| settings.picture_size = size))
                .item(
                    pick("link-previews", tr!("settings.link_previews"), previews, |settings| settings.link_previews, |settings, previews| settings.link_previews = previews)
                        .description(tr!("settings.link_previews_note")),
                ),
        )
        .group(
            SettingGroup::new()
                .title(tr!("settings.sending"))
                .item(
                    pick("undo-send", tr!("settings.undo_send"), undo.collect(), |settings| settings.undo_send, |settings, seconds| settings.undo_send = seconds)
                        .description(tr!("settings.undo_send_note")),
                )
                .item(switch("retry", tr!("settings.retry"), |settings| settings.engine.retry, |settings, on| settings.engine.retry = on))
                .item(switch("follow-up", tr!("settings.follow_up"), |settings| settings.engine.follow_up, |settings, on| settings.engine.follow_up = on).description(tr!("settings.follow_up_note"))),
        )
        .group(
            SettingGroup::new()
                .title(tr!("settings.answers"))
                .item(switch("same-format", tr!("settings.same_format"), |settings| settings.same_format, |settings, on| settings.same_format = on))
                .item(switch("quote", tr!("settings.quote"), |settings| settings.quote, |settings, on| settings.quote = on))
                .item(
                    switch("quote-selected", tr!("settings.quote_selected"), |settings| settings.quote_selected, |settings, on| settings.quote_selected = on).disabled(!cx.global::<Settings>().quote),
                )
                .item(switch("quote-level", tr!("settings.quote_level"), |settings| settings.quote_level, |settings, on| settings.quote_level = on).disabled(!cx.global::<Settings>().quote)),
        )
}

pub fn privacy(certificates: &Certificates) -> SettingPage {
    let pictures =
        vec![Pick::new(Pictures::Ask, tr!("settings.pictures_ask")), Pick::new(Pictures::Known, tr!("settings.pictures_known")), Pick::new(Pictures::Always, tr!("settings.pictures_always"))];
    let trusted = SettingItem::render(|_, window, cx| {
        let list = Post::of(cx).read(cx).senders.iter().filter(|sender| sender.trusted).map(|sender| sender.address.clone()).collect();
        let mark = |on: bool| {
            move |address: &betterletter_core::Address, cx: &mut App| {
                let engine = Post::of(cx).read(cx).engine.clone();
                if let Err(error) = engine.mark_sender(address, Mark::Trusted(on)) {
                    eprintln!("betterletter: {error}");
                }
            }
        };
        let (add, remove) = (mark(true), mark(false));
        addresses("trusted", tr!("settings.trusted"), tr!("settings.trusted_none"), list, move |address, cx| add(&address, cx), remove, window, cx)
    });
    let facts = SettingItem::render(|_, _, cx| div().text_size(TEXT).text_color(cx.theme().muted_foreground).child(tr!("settings.privacy_facts")));
    let page = SettingPage::new(tr!("settings.privacy"))
        .icon(AppIcon::ShieldCheck)
        .group(
            SettingGroup::new()
                .title(tr!("settings.pictures_title"))
                .item(pick("pictures", tr!("settings.pictures"), pictures, |settings| settings.pictures, |settings, pictures| settings.pictures = pictures).description(tr!("settings.pictures_note"))),
        )
        .group(SettingGroup::new().title(tr!("settings.trusted")).description(tr!("settings.trusted_note")).item(trusted.id("trusted").keywords([tr!("settings.trusted")])))
        .group(SettingGroup::new().title(tr!("settings.privacy_title")).item(facts.keywords([tr!("settings.privacy_facts")])));
    // Only the keychain of macOS is asked for certificates.
    if cfg!(target_os = "macos") { page.group(certificates::group(certificates)) } else { page }
}

#[cfg(test)]
mod tests {
    use super::{domains, listed};

    #[test]
    fn lists_are_read_however_they_are_typed() {
        assert_eq!(listed(" X-Mailer,, List-Id ;Sender\n"), ["X-Mailer", "List-Id", "Sender"]);
        assert_eq!(domains("@Example.com, *.work.example, anna@home.example"), ["example.com", "work.example", "home.example"]);
    }
}
