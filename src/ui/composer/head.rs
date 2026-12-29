//! The head of a message being written: from whom, to whom, the subject.

use betterletter_core::Priority;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::Composer;
use crate::post::sign_of;
use crate::tr;
use crate::ui::recipients::{Recipients, label_width};
use crate::ui::{self, TEXT, motion};

impl Composer {
    pub(super) fn write_from(&mut self, account: i64, email: &str, window: &mut Window, cx: &mut Context<Composer>) {
        let post = self.post.read(cx);
        let Some(new) = post.account(account).cloned() else { return };
        let Some(from) = new.identities().into_iter().find(|own| own.same(email)) else { return };
        if account != self.draft.account {
            // The signature is the sender's, so it changes with them unless the user took it away.
            let next = post.next_signature(&new).map(|signature| signature.text).unwrap_or_default();
            let had_one = post.account(self.draft.account).is_some_and(|old| !old.signatures.is_empty());
            self.draft.account = account;
            if !self.signature.is_empty() || !had_one {
                self.sign(&next, window, cx);
            }
        }
        (self.draft.account, self.draft.from) = (account, from);
        self.touch(cx);
        self.follow_seals(cx);
    }

    pub(super) fn toggle_cc(&mut self, window: &mut Window, cx: &mut Context<Composer>) {
        self.has_cc = !self.has_cc || !self.cc.read(cx).addresses().is_empty();
        let field = if self.has_cc { &self.cc } else { &self.to };
        field.update(cx, |field, cx| field.focus(window, cx));
        cx.notify();
    }

    pub(super) fn toggle_bcc(&mut self, window: &mut Window, cx: &mut Context<Composer>) {
        self.has_bcc = !self.has_bcc || !self.bcc.read(cx).addresses().is_empty();
        let field = if self.has_bcc { &self.bcc } else { &self.to };
        field.update(cx, |field, cx| field.focus(window, cx));
        cx.notify();
    }

    pub(super) fn toggle_reply_to(&mut self, window: &mut Window, cx: &mut Context<Composer>) {
        self.has_reply_to = !self.has_reply_to || !self.reply_to.read(cx).addresses().is_empty();
        let field = if self.has_reply_to { &self.reply_to } else { &self.to };
        field.update(cx, |field, cx| field.focus(window, cx));
        cx.notify();
    }

    fn render_from(&self, window: &Window, cx: &mut Context<Composer>) -> Option<Div> {
        let post = self.post.read(cx);
        let choices: Vec<(i64, SharedString, String)> = post
            .accounts
            .iter()
            .flat_map(|account| account.identities().into_iter().map(|own| (account.id, own)))
            .map(|(account, own)| (account, if own.name.is_empty() { own.email.clone() } else { format!("{} <{}>", own.name, own.email) }.into(), own.email))
            .collect();
        let (account, from) = (self.draft.account, self.draft.from.email.clone());
        let signatures: Vec<(SharedString, String)> =
            post.account(account).map(|account| account.signatures.iter().map(|signature| (signature.name.clone().into(), signature.text.clone())).collect()).unwrap_or_default();
        let several = choices.len() > 1;
        if !several && signatures.is_empty() {
            return None;
        }
        let label = choices.iter().find(|(id, _, email)| *id == account && *email == from).map_or_else(|| from.clone().into(), |(_, label, _)| label.clone());
        let composer = cx.weak_entity();
        let picker = Button::new("from").ghost().small().max_w_full().label(label).dropdown_caret(several).when(!several, |button| button.tab_stop(false)).dropdown_menu(move |mut menu, _, _| {
            for (id, label, email) in choices.clone() {
                let composer = composer.clone();
                menu = menu.item(PopupMenuItem::new(label).checked(id == account && email == from).on_click(move |_, window, cx| {
                    let _ = composer.update(cx, |composer, cx| composer.write_from(id, &email, window, cx));
                }));
            }
            menu
        });
        let signature = (!signatures.is_empty() && !self.is_redirect()).then(|| {
            let (composer, now) = (cx.weak_entity(), self.signature.clone());
            Button::new("signature").ghost().small().text_color(cx.theme().muted_foreground).label(tr!("compose.signature")).dropdown_caret(true).dropdown_menu_with_anchor(
                Anchor::TopRight,
                move |mut menu, _, _| {
                    let choices = std::iter::once((tr!("compose.no_signature"), String::new())).chain(signatures.iter().cloned());
                    for (name, text) in choices {
                        let composer = composer.clone();
                        let on = sign_of(&text) == now;
                        menu = menu.item(PopupMenuItem::new(name).checked(on).on_click(move |_, window, cx| {
                            let _ = composer.update(cx, |composer, cx| composer.sign(&text, window, cx));
                        }));
                    }
                    menu
                },
            )
        });
        Some(self.row(tr!("compose.from"), window, cx).child(h_flex().flex_1().min_w_0().ml(px(-8.)).child(picker)).children(signature))
    }

    /// A line of the head: its label takes the width of the longest.
    fn row(&self, label: SharedString, window: &Window, cx: &App) -> Div {
        h_flex().w_full().min_h(px(32.)).child(div().flex_none().w(label_width(window, cx)).text_size(TEXT).text_color(cx.theme().muted_foreground).child(label))
    }

    pub(super) fn render_head(&self, window: &mut Window, cx: &mut Context<Composer>) -> impl IntoElement + use<> {
        let from = if self.all_rows { self.render_from(window, cx) } else { None };
        let line = cx.theme().border;
        let has_subject = (self.all_rows || self.draft.priority != Priority::Normal) && !self.is_redirect();
        // They stand at the end of the subject, or of the first line when that is the only one.
        let (beside, seals) = match self.render_seals(cx) {
            seals if has_subject => (None, seals),
            seals => (seals, None),
        };
        // Tab goes from the addresses to the subject and the text; these rows have commands of their own.
        let show = |id: &'static str, label: SharedString| Button::new(id).xsmall().ghost().tab_stop(false).text_color(cx.theme().muted_foreground).label(label);
        let more = h_flex()
            .flex_none()
            .h(px(24.))
            .when(!self.has_cc, |this| this.child(show("show-cc", tr!("compose.cc")).on_click(cx.listener(|this, _, window, cx| this.toggle_cc(window, cx)))))
            .when(!self.has_bcc, |this| this.child(show("show-bcc", tr!("compose.bcc")).on_click(cx.listener(|this, _, window, cx| this.toggle_bcc(window, cx)))))
            .when(!self.all_rows && !self.is_redirect(), |this| {
                this.child(show("all-rows", tr!("compose.subject")).on_click(cx.listener(|this, _, window, cx| {
                    this.all_rows = true;
                    this.subject.update(cx, |subject, cx| subject.focus(window, cx));
                    cx.notify();
                })))
            })
            .children(beside.map(|seals| div().pl_1().child(seals)));
        let people = |field: &Entity<Recipients>| h_flex().items_start().py_1().border_b_1().border_color(line).child(field.clone());
        let priority = match self.draft.priority {
            Priority::High => Some((tr!("compose.priority_high"), cx.theme().danger)),
            Priority::Low => Some((tr!("compose.priority_low"), cx.theme().muted_foreground)),
            Priority::Normal => None,
        };
        let subject = self
            .row(tr!("compose.subject"), window, cx)
            .border_b_1()
            .border_color(line)
            .child(div().flex_1().min_w_0().child(ui::input(&self.subject).bare().small().px_0().font_medium().writing(self.writing.beside()).aria_label(tr!("compose.subject"))))
            .children(priority.map(|(name, color)| div().flex_none().text_xs().font_medium().text_color(color).child(name)))
            .children(seals.map(|seals| div().flex_none().pl_1().child(seals)));
        let obstacle = self.render_obstacle(window, cx);
        v_flex()
            .flex_none()
            .px(px(14.))
            .pt_2()
            .children(motion::at_times("from-fold", from.map(|from| from.border_b_1().border_color(line)), window, cx))
            .child(people(&self.to).child(more))
            .children(motion::folded("cc-fold", self.has_cc, people(&self.cc), window, cx))
            .children(motion::folded("bcc-fold", self.has_bcc, people(&self.bcc), window, cx))
            .children(motion::folded("reply-to-fold", self.has_reply_to, people(&self.reply_to), window, cx))
            .children(motion::folded("subject-fold", has_subject, subject, window, cx))
            .children(obstacle)
    }
}
