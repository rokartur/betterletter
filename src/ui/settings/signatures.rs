//! The signatures of each account: their names, the text of the chosen one and how it will look.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use betterletter_core::{Account, AccountId, Signature, Signing, marks};
use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::input::{InputEvent, InputState, TextareaState};
use gpui_kit::component::text::TextView;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, IconName, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::accounts::change;
use crate::post::{Post, account_name};
use crate::spelling::Writing;
use crate::ui::choice::{Pick, choice};
use crate::ui::{self, BODY, TEXT, Variant};
use crate::{spelling, tr};

/// How long after the last letter a text is kept: each time the account is written and every window drawn anew.
const PAUSE: Duration = Duration::from_millis(600);

pub struct Signatures {
    post: Entity<Post>,
    account: Option<AccountId>,
    at: usize,
    name: Entity<InputState>,
    text: Entity<TextareaState>,
    /// Something was typed that is not kept yet.
    changed: bool,
    keeping: Task<()>,
    _events: Vec<Subscription>,
}

impl Signatures {
    pub fn new(window: &mut Window, cx: &mut Context<Signatures>) -> Signatures {
        let post = Post::of(cx);
        let name = cx.new(|cx| InputState::new(window, cx).placeholder(tr!("settings.signature_name")));
        let text = cx.new(|cx| spelling::checked(TextareaState::new(window, cx).rows(6).placeholder(tr!("settings.signature_text")), &Writing::marked(Rc::new(Cell::new(false))), cx));
        let events = vec![
            cx.subscribe(&name, |this: &mut Signatures, _, event: &InputEvent, cx| this.typed(event, cx)),
            cx.subscribe(&text, |this: &mut Signatures, _, event: &InputEvent, cx| this.typed(event, cx)),
            cx.observe(&post, |_, _, cx| cx.notify()),
        ];
        cx.on_release(|this: &mut Signatures, cx| this.keep(cx)).detach();
        let mut signatures = Signatures { post, account: None, at: 0, name, text, changed: false, keeping: Task::ready(()), _events: events };
        let first = signatures.post.read(cx).accounts.first().map(|account| account.id);
        signatures.show(first, 0, window, cx);
        signatures
    }

    fn own<'a>(&self, cx: &'a App) -> Option<&'a Account> {
        self.post.read(cx).account(self.account?)
    }

    fn typed(&mut self, event: &InputEvent, cx: &mut Context<Signatures>) {
        if !matches!(event, InputEvent::Change) {
            return;
        }
        self.changed = true;
        self.keeping = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PAUSE).await;
            let _ = this.update(cx, |this, cx| this.keep(cx));
        });
        cx.notify();
    }

    fn keep(&mut self, cx: &mut App) {
        let Some(id) = self.account.filter(|_| std::mem::take(&mut self.changed)) else { return };
        let (at, name, text) = (self.at, self.name.read(cx).value().trim().to_string(), self.text.read(cx).value().to_string());
        change(id, cx, |account| {
            if let Some(own) = account.signatures.get_mut(at) {
                *own = Signature { name: if name.is_empty() { own.name.clone() } else { name }, text };
            }
        });
    }

    fn show(&mut self, account: Option<AccountId>, at: usize, window: &mut Window, cx: &mut Context<Signatures>) {
        self.keep(cx);
        (self.account, self.at) = (account, at);
        let own = self.own(cx).and_then(|account| account.signatures.get(at)).cloned().unwrap_or_default();
        self.name.update(cx, |field, cx| field.set_value(own.name, window, cx));
        self.text.update(cx, |field, cx| field.set_value(own.text, window, cx));
        self.changed = false;
        cx.notify();
    }

    fn add(&mut self, window: &mut Window, cx: &mut Context<Signatures>) {
        self.keep(cx);
        let Some(account) = self.own(cx).cloned() else { return };
        let count = account.signatures.len();
        // The first one starts with the name, as most signatures do.
        let text = if count == 0 { account.name.clone() } else { String::new() };
        let name = tr!("settings.signature_new", count = count + 1).to_string();
        change(account.id, cx, |account| account.signatures.push(Signature { name, text }));
        self.show(Some(account.id), count, window, cx);
        self.text.update(cx, |field, cx| field.focus(window, cx));
    }

    fn remove(&mut self, window: &mut Window, cx: &mut Context<Signatures>) {
        let (Some(id), at) = (self.account, self.at) else { return };
        self.changed = false;
        change(id, cx, |account| {
            if at >= account.signatures.len() {
                return;
            }
            account.signatures.remove(at);
            // The chosen one stays chosen, unless it is the one that goes.
            account.signing = match account.signing {
                Signing::Fixed(own) if own == at && account.signatures.is_empty() => Signing::Fixed(0),
                Signing::Fixed(own) if own == at => Signing::Fixed(0),
                Signing::Fixed(own) if own > at => Signing::Fixed(own - 1),
                other => other,
            };
        });
        self.show(Some(id), at.saturating_sub(1), window, cx);
    }

    fn render_list(&self, account: &Account, cx: &mut Context<Signatures>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let (chosen, muted) = (theme.accent, theme.muted_foreground);
        let id = account.id;
        let rows: Vec<_> = account
            .signatures
            .iter()
            .enumerate()
            .map(|(at, signature)| {
                h_flex()
                    .id(("signature", at))
                    .test_support()
                    .h(px(30.))
                    .px_2()
                    .rounded(theme.radius)
                    .cursor_pointer()
                    .when(at == self.at, |this| this.bg(chosen).font_medium())
                    .child(div().flex_1().min_w_0().truncate().child(SharedString::from(signature.name.clone())))
                    .on_click(cx.listener(move |this, _, window, cx| this.show(Some(id), at, window, cx)))
            })
            .collect();
        let none = rows.is_empty().then(|| div().px_2().py_1().text_color(muted).child(tr!("settings.signatures_none")));
        let buttons = h_flex()
            .gap_1()
            .child(ui::icon_button("add-signature", Variant::Ghost, IconName::Plus, tr!("settings.signature_add")).on_click(cx.listener(|this, _, window, cx| this.add(window, cx))))
            .child(
                ui::icon_button("remove-signature", Variant::Ghost, IconName::Minus, tr!("settings.signature_remove"))
                    .disabled(account.signatures.is_empty())
                    .on_click(cx.listener(|this, _, window, cx| this.remove(window, cx))),
            );
        v_flex()
            .w(px(170.))
            .flex_none()
            .gap_2()
            .child(div().id("signatures").flex_1().min_h(px(200.)).max_h(px(320.)).overflow_y_scroll().child(v_flex().gap_0p5().children(rows).children(none)))
            .child(buttons)
    }

    fn render_text(&self, cx: &App) -> Div {
        let theme = cx.theme();
        let text = self.text.read(cx).value();
        let look = (!text.trim().is_empty()).then(|| {
            v_flex()
                .gap_1p5()
                .child(div().text_xs().font_medium().text_color(theme.muted_foreground).child(tr!("settings.signature_look")))
                .child(div().p_3().rounded(theme.radius).border_1().border_color(theme.border).text_size(BODY).child(TextView::html("signature-look", marks::rich(&text)).selectable(true)))
        });
        v_flex()
            .flex_1()
            .min_w_0()
            .gap_3()
            .child(ui::input(&self.name).h(px(30.)).aria_label(tr!("settings.signature_name")))
            .child(ui::textarea(&self.text).look(|text| text.aria_label(tr!("settings.signature_text"))))
            .child(div().text_xs().text_color(theme.muted_foreground).child(tr!("settings.signature_marks")))
            .children(look)
    }
}

impl Render for Signatures {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Signatures>) -> impl IntoElement {
        let Some(account) = self.own(cx).cloned() else {
            return div().text_size(TEXT).text_color(cx.theme().muted_foreground).child(tr!("settings.no_accounts")).into_any_element();
        };
        let id = account.id;
        let accounts: Vec<_> = self.post.read(cx).accounts.iter().map(|account| Pick::new(account.id, account_name(account))).collect();
        let several = accounts.len() > 1;
        let own = cx.weak_entity();
        let whose = choice("signature-account", tr!("settings.account"), &id, accounts, move |id, window, cx| drop(own.update(cx, |this, cx| this.show(Some(id), 0, window, cx))));
        let mut picks = vec![Pick::new(Signing::None, tr!("settings.signing_none"))];
        picks.extend(account.signatures.iter().enumerate().map(|(at, signature)| Pick::new(Signing::Fixed(at), signature.name.clone())));
        if account.signatures.len() > 1 {
            picks.extend([Pick::Line, Pick::new(Signing::InOrder(0), tr!("settings.signing_in_order")), Pick::new(Signing::Random, tr!("settings.signing_random"))]);
        }
        // Which one is next is not for the user to choose.
        let now = match account.signing {
            Signing::InOrder(_) => Signing::InOrder(0),
            Signing::Fixed(_) if account.signatures.is_empty() => Signing::None,
            other => other,
        };
        let signing = choice("signing", tr!("settings.signing"), &now, picks, move |signing, _, cx| change(id, cx, |account| account.signing = signing));
        v_flex()
            .w_full()
            .gap_4()
            .text_size(TEXT)
            .when(several, |this| this.child(h_flex().gap_3().child(div().flex_1().child(tr!("settings.account"))).child(whose)))
            .child(h_flex().items_start().gap_4().child(self.render_list(&account, cx)).when(!account.signatures.is_empty(), |this| this.child(self.render_text(cx))))
            .child(h_flex().gap_3().child(div().flex_1().child(tr!("settings.signing"))).child(signing))
            .into_any_element()
    }
}
