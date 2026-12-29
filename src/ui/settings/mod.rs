//! The settings window: a page for each part of the app, one for each account, and a search over all of them.

mod accounts;
mod certificates;
mod fields;
mod junk;
mod pages;
mod rules;
mod shortcuts;
mod signatures;

use std::path::Path;
use std::rc::Rc;

use betterletter_core::AccountId;
use gpui_kit::component::group_box::GroupBoxVariant;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::setting::{SelectIndex, SettingGroup, SettingItem, SettingPage, SettingSection, Settings as Panel, SettingsState};
use gpui_kit::component::{ActiveTheme as _, IconName, StyledExt as _, TitleBar, WindowExt as _, v_flex};
use gpui_kit::*;

use self::rules::RuleList;
use self::signatures::Signatures;
use crate::contacts::Contacts;
use crate::mailer::{self, Mailers};
use crate::post::Post;
use crate::settings::{self, Settings};
use crate::ui::conditions::Changed;
use crate::ui::icons::AppIcon;
use crate::ui::rules::ActionList;
use crate::ui::{self, BAR, TEXT, Variant};
use crate::update::Updates;
use crate::{keys, tr, windows};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    General,
    Looks,
    Reading,
    Writing,
    Signatures,
    Rules,
    Junk,
    Privacy,
    Shortcuts,
    Accounts,
    Account(AccountId),
}

impl Page {
    /// Those about the app, in the order of the sidebar.
    const OWN: [Page; 9] = [Page::General, Page::Looks, Page::Reading, Page::Writing, Page::Signatures, Page::Rules, Page::Junk, Page::Privacy, Page::Shortcuts];
}

pub struct SettingsWindow {
    post: Entity<Post>,
    /// The page it was opened at: the sidebar unfolds by itself only those chosen later.
    first: Page,
    state: Entity<SettingsState>,
    mailers: Mailers,
    certificates: certificates::Certificates,
    signatures: Entity<Signatures>,
    rules: Entity<RuleList>,
    /// What the user put together for junk mail, while that is chosen.
    junk_actions: Option<(Entity<ActionList>, Subscription)>,
    overrides: keys::Overrides,
    /// The command whose shortcut the next key press sets.
    recording: Option<&'static str>,
    _events: Vec<Subscription>,
}

impl SettingsWindow {
    fn new(page: Page, window: &mut Window, cx: &mut Context<SettingsWindow>) -> SettingsWindow {
        let post = Post::of(cx);
        let (own, here) = (cx.weak_entity(), window.window_handle());
        let events = vec![
            cx.observe(&post, |this: &mut SettingsWindow, _, cx| this.accounts_changed(cx)),
            cx.observe(&Contacts::of(cx), |_, _, cx| cx.notify()),
            cx.observe(&Updates::of(cx), |_, _, cx| cx.notify()),
            cx.observe_window_activation(window, |this, window, cx| {
                // The default app may have been changed in the system's settings meanwhile, and what this app may do.
                if window.is_window_active() {
                    this.mailers = mailer::known();
                    this.look_for_certificates(cx);
                    Contacts::of(cx).update(cx, |contacts, cx| contacts.ask_again(cx));
                }
                this.recording = None;
                cx.notify();
            }),
            cx.intercept_keystrokes(move |event, window, cx| {
                if window.window_handle() == here {
                    let _ = own.update(cx, |this, cx| this.recorded(&event.keystroke, window, cx));
                }
            }),
        ];
        let mut settings = SettingsWindow {
            first: page,
            state: cx.new(|cx| SettingsState::new(window, cx)),
            mailers: mailer::known(),
            certificates: None,
            signatures: cx.new(|cx| Signatures::new(window, cx)),
            rules: cx.new(RuleList::new),
            junk_actions: None,
            overrides: keys::read(&post.read(cx).home),
            recording: None,
            _events: events,
            post,
        };
        settings.make_junk_actions(window, cx);
        settings.look_for_certificates(cx);
        settings.show(page, cx);
        settings
    }

    /// The pages of the accounts, after `Page::OWN`.
    fn accounts(&self, cx: &App) -> Vec<AccountId> {
        self.post.read(cx).known.iter().filter(|account| !account.is_local()).map(|account| account.id).collect()
    }

    pub fn show(&mut self, page: Page, cx: &mut Context<SettingsWindow>) {
        let after = Page::OWN.len();
        let page_ix = match page {
            Page::Accounts => after,
            Page::Account(id) => self.accounts(cx).iter().position(|own| *own == id).map_or(after, |at| after + 1 + at),
            page => Page::OWN.iter().position(|own| *own == page).unwrap_or_default(),
        };
        self.state.update(cx, |state, cx| state.set_selected_index(SelectIndex { page_ix, group_ix: None }, cx));
        cx.notify();
    }

    /// One less, and the last page is no more.
    fn accounts_changed(&mut self, cx: &mut Context<SettingsWindow>) {
        let last = Page::OWN.len() + self.accounts(cx).len();
        if self.state.read(cx).selected_index().page_ix > last {
            self.show(Page::Accounts, cx);
        }
        cx.notify();
    }

    fn choose_mailer(&mut self, path: &Path, cx: &mut Context<SettingsWindow>) {
        // The answer comes on a thread of the system's.
        let (sender, answer) = async_channel::bounded(1);
        mailer::choose(path, move || {
            let _ = sender.try_send(());
        });
        cx.spawn(async move |this, cx| {
            let _ = answer.recv().await;
            let _ = this.update(cx, |this, cx| {
                this.mailers = mailer::known();
                cx.notify();
            });
        })
        .detach();
    }

    /// Looks through the user's keychain, which takes a moment.
    fn look_for_certificates(&mut self, cx: &mut Context<SettingsWindow>) {
        let engine = self.post.read(cx).engine.clone();
        let found = cx.background_spawn(async move { engine.certificates() });
        cx.spawn(async move |this, cx| {
            let found = found.await;
            let _ = this.update(cx, |this, cx| {
                this.certificates = Some(Rc::new(found));
                cx.notify();
            });
        })
        .detach();
    }

    /// The actions for junk are there while the user has some of their own.
    fn make_junk_actions(&mut self, window: &mut Window, cx: &mut Context<SettingsWindow>) {
        let custom = cx.global::<Settings>().engine.junk.custom.clone();
        if custom.is_empty() {
            self.junk_actions = None;
        } else if self.junk_actions.is_none() {
            let list = cx.new(|cx| ActionList::new(&custom, window, cx));
            let changes = cx.subscribe(&list, |_, list, _: &Changed, cx| {
                // What lacks something yet waits; the line says so.
                if let Some(actions) = list.update(cx, |list, cx| list.read(cx)) {
                    settings::change(cx, |settings| settings.engine.junk.custom = actions);
                }
            });
            self.junk_actions = Some((list, changes));
        }
        cx.notify();
    }

    fn record(&mut self, id: &'static str, cx: &mut Context<SettingsWindow>) {
        self.recording = if self.recording == Some(id) { None } else { Some(id) };
        cx.notify();
    }

    /// The key press that ends a recording: escape cancels, a modifier alone waits for the key it modifies.
    fn recorded(&mut self, keystroke: &Keystroke, window: &mut Window, cx: &mut Context<SettingsWindow>) {
        let Some(id) = self.recording else { return };
        if keystroke.is_modifier_key() {
            return;
        }
        cx.stop_propagation();
        self.recording = None;
        let key = keystroke.unparse(cx.platform_info().os);
        if key != "escape" {
            self.bind(id, Some(&key), window, cx);
        }
        cx.notify();
    }

    fn bind(&mut self, id: &str, key: Option<&str>, window: &mut Window, cx: &mut Context<SettingsWindow>) {
        struct Refused;
        let taken = key.and_then(|key| Some((key, keys::taken(key, id, &self.overrides, cx)?)));
        let home = self.post.read(cx).home.clone();
        let failure = match taken {
            Some((key, other)) => Some(tr!("settings.shortcut_taken", keys = keys::shown(key, cx), name = other.name())),
            None => keys::write_binding(&home, id, key, cx).err().map(Into::into),
        };
        match failure {
            Some(failure) => window.push_notification(Notification::error(failure).id::<Refused>(), cx),
            None => window.remove_notification::<Refused>(cx),
        }
        self.overrides = keys::read(&home);
        crate::menus::renew(cx);
        cx.notify();
    }

    fn own_page(&self, page: Page, cx: &mut Context<SettingsWindow>) -> SettingPage {
        let own = cx.weak_entity();
        match page {
            Page::General => pages::general(&self.mailers, &own, cx),
            Page::Looks => pages::looks(),
            Page::Reading => pages::reading(cx),
            Page::Writing => pages::writing(cx),
            Page::Privacy => pages::privacy(&self.certificates),
            Page::Junk => junk::page(self.junk_actions.as_ref().map(|(list, _)| list), &own, cx),
            Page::Shortcuts => shortcuts::page(&self.overrides, self.recording, &own, cx),
            Page::Signatures => {
                let list = self.signatures.clone();
                let above = fields::switch("signature-above", tr!("settings.signature_above"), |settings| settings.signature_above, |settings, on| settings.signature_above = on);
                SettingPage::new(tr!("settings.signatures"))
                    .icon(AppIcon::Signature)
                    .group(SettingGroup::new().item(SettingItem::render(move |_, _, _| list.clone()).id("signature-list").keywords([tr!("settings.signatures")])))
                    .group(SettingGroup::new().item(above))
            }
            Page::Rules => {
                let list = self.rules.clone();
                let add = |_: &mut Window, _: &mut App| {
                    div().pl_2().child(ui::button("add-rule", Variant::Secondary, tr!("settings.rule_add")).h(px(28.)).icon(IconName::Plus).on_click(|_, window, cx| ui::rules::edit(None, window, cx)))
                };
                SettingPage::new(tr!("settings.rules"))
                    .icon(AppIcon::ListChecks)
                    .description(tr!("settings.rules_note"))
                    .title_suffix(add)
                    .group(SettingGroup::new().item(SettingItem::render(move |_, _, _| list.clone()).id("rule-list").keywords([tr!("settings.rules")])))
            }
            Page::Accounts | Page::Account(_) => unreachable!("they have a section of their own"),
        }
    }
}

impl Render for SettingsWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<SettingsWindow>) -> impl IntoElement {
        let own = cx.weak_entity();
        let post = self.post.read(cx);
        let accounts: Vec<_> = post.known.iter().filter(|account| !account.is_local()).cloned().collect();
        let accounts: Vec<SettingPage> = std::iter::once(accounts::all(&own).default_open(self.first == Page::Accounts))
            .chain(accounts.iter().map(|account| accounts::one(account, cx).default_open(self.first == Page::Account(account.id))))
            .collect();
        let pages: Vec<SettingPage> = Page::OWN.into_iter().map(|page| self.own_page(page, cx).default_open(self.first == page)).collect();
        let panel = Panel::new("settings")
            .with_group_variant(GroupBoxVariant::Outline)
            .sidebar_width(px(220.))
            // Resizing the window scales its parts: never below the longest names.
            .sidebar_size_range(px(200.)..px(360.))
            .state(&self.state)
            .pages(pages)
            .section(SettingSection::new(tr!("settings.accounts")).pages(accounts));
        let theme = cx.theme();
        v_flex()
            .size_full()
            .bg(theme.background)
            .on_action(|_: &keys::CloseWindow, window, _| window.remove_window())
            .child(TitleBar::new().h(BAR).pr(ui::bar_end(cx)).border_0().bg(theme.background).child(div().flex_1().truncate().text_size(TEXT).font_semibold().child(tr!("settings.title"))))
            .child(div().flex_1().min_h_0().border_t_1().border_color(theme.border).child(panel))
    }
}

/// Opens the settings at `page`, or turns the open window to it.
pub fn open(page: Page, cx: &mut App) {
    windows::open_one(
        "settings",
        tr!("settings.title"),
        size(px(980.), px(700.)),
        cx,
        move |window, cx| cx.new(|cx| SettingsWindow::new(page, window, cx)),
        move |settings, _, cx| settings.show(page, cx),
    );
}
