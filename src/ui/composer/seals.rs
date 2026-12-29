//! Signing and encrypting what is written: who has a certificate for that, the two buttons beside the subject, and what
//! stands in the way.

use std::time::Duration;

use betterletter_core::engine::Means;
use betterletter_core::{Address, Draft, Error};
use gpui_kit::component::button::Button;
use gpui_kit::component::{ActiveTheme as _, Icon, Selectable as _, Sizable as _, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::Composer;
use crate::settings::Settings;
use crate::ui::icons::AppIcon;
use crate::ui::motion::{self, Reveal};
use crate::ui::{self, Variant};
use crate::{errors, tr};

/// Addresses that come one right after the other are looked up together.
const REST: Duration = Duration::from_millis(250);

/// What is known of the certificates for a message.
#[derive(Default)]
pub(super) struct Seals {
    /// None until it was found out for the first time.
    means: Option<Result<Means, Error>>,
    /// From whom and to whom the message went when that was asked last.
    asked: Option<(String, Vec<String>)>,
    finding: Option<Task<()>>,
}

impl Seals {
    /// Whether it is still being found out who has a certificate.
    pub(super) fn is_busy(&self) -> bool {
        self.finding.is_some()
    }

    fn means(&self) -> Option<&Means> {
        self.means.as_ref()?.as_ref().ok()
    }
}

/// Why a message from this address cannot be encrypted for everyone it goes to.
fn obstacle(means: &Result<Means, Error>, from: &str) -> Option<SharedString> {
    match means {
        Err(error) => Some(errors::explain(error).into()),
        Ok(means) if means.reader.is_none() => Some(tr!("compose.no_own_certificate", address = from)),
        Ok(means) if means.missing.is_empty() => None,
        Ok(means) => Some(tr!("compose.no_certificate", names = means.missing.iter().map(Address::display).collect::<Vec<_>>().join(", "))),
    }
}

impl Composer {
    /// Finds out with which certificates the message can leave, the way it is addressed now.
    pub(super) fn follow_seals(&mut self, cx: &mut Context<Composer>) {
        if self.is_redirect() {
            return;
        }
        let people: Vec<Address> = [&self.to, &self.cc, &self.bcc].iter().flat_map(|field| field.read(cx).addresses().to_vec()).collect();
        let asked = (self.draft.from.email.clone(), people.iter().map(|person| person.email.to_lowercase()).collect());
        if self.seals.asked.as_ref() == Some(&asked) {
            return;
        }
        let (engine, from) = (self.post.read(cx).engine.clone(), asked.0.clone());
        let rest = self.seals.means.as_ref().map(|_| REST);
        self.seals.asked = Some(asked);
        self.seals.finding = Some(cx.spawn(async move |this, cx| {
            if let Some(rest) = rest {
                cx.background_executor().timer(rest).await;
            }
            let means = cx.background_spawn(async move { engine.means(&from, &people) }).await;
            let _ = this.update(cx, |this, cx| {
                this.seals.means = Some(means);
                this.seals.finding = None;
                cx.notify();
            });
        }));
    }

    /// Somebody who went to get a certificate comes back here.
    pub(super) fn look_for_certificates(&mut self, cx: &mut Context<Composer>) {
        self.seals.asked = None;
        self.follow_seals(cx);
    }

    /// Whether the message leaves signed.
    fn signs(&self, cx: &App) -> bool {
        self.draft.sign.unwrap_or(cx.global::<Settings>().sign) && self.seals.means().is_some_and(Means::can_sign)
    }

    /// Whether it leaves encrypted.
    fn encrypts(&self, cx: &App) -> bool {
        self.draft.encrypt.unwrap_or(cx.global::<Settings>().encrypt) && self.seals.means().is_some_and(Means::can_encrypt)
    }

    /// Why it cannot leave encrypted although the user, or the message it answers, wants that.
    pub(super) fn stays_open(&self) -> Option<SharedString> {
        obstacle(self.seals.means.as_ref().filter(|_| self.draft.encrypt == Some(true))?, &self.draft.from.email)
    }

    /// Writes down what comes of the settings and the certificates of now: all of it in a message that leaves. A draft
    /// only learns that it is not to lie open anywhere.
    pub(super) fn settle_seals(&self, draft: &mut Draft, leaves: bool, cx: &App) {
        if leaves {
            (draft.sign, draft.encrypt) = (Some(self.signs(cx)), Some(self.encrypts(cx)));
        } else if draft.encrypt.is_none() && self.encrypts(cx) {
            draft.encrypt = Some(true);
        }
    }

    pub(super) fn can_sign(&self) -> bool {
        !self.is_redirect() && self.seals.means().is_some_and(Means::can_sign)
    }

    pub(super) fn can_encrypt(&self) -> bool {
        !self.is_redirect() && (self.draft.encrypt == Some(true) || self.seals.means().is_some_and(|means| means.reader.is_some()))
    }

    pub(super) fn toggle_sign(&mut self, cx: &mut Context<Composer>) {
        self.draft.sign = Some(!self.signs(cx));
        self.touch(cx);
    }

    pub(super) fn toggle_encrypt(&mut self, cx: &mut Context<Composer>) {
        self.draft.encrypt = Some(!(self.draft.encrypt == Some(true) || self.encrypts(cx)));
        self.touch(cx);
    }

    /// The two buttons, each where there is a certificate for it.
    pub(super) fn render_seals(&self, cx: &mut Context<Composer>) -> Option<AnyElement> {
        let (can_sign, can_encrypt) = (self.can_sign(), self.can_encrypt());
        if !can_sign && !can_encrypt {
            return None;
        }
        let (signs, encrypts, stays_open) = (self.signs(cx), self.encrypts(cx), self.stays_open().is_some());
        let missing = self.seals.means.as_ref().and_then(|means| obstacle(means, &self.draft.from.email));
        let theme = cx.theme();
        let look = |icon: AppIcon, on: bool| Icon::new(icon).text_color(if on { theme.foreground } else { theme.muted_foreground });
        let button = |id: &'static str, icon: Icon, name: SharedString, on: bool| ui::icon_button(id, Variant::Ghost, icon, name).small().size(px(24.)).tab_stop(false).selected(on);
        let sign = can_sign.then(|| button("seal-sign", look(AppIcon::BadgeCheck, signs), tr!("command.sign"), signs).tooltip(tr!("compose.sign_note")));
        let encrypt = can_encrypt.then(|| {
            let icon = if stays_open { Icon::new(AppIcon::LockOpen).text_color(theme.warning) } else { look(if encrypts { AppIcon::Lock } else { AppIcon::LockOpen }, encrypts) };
            button("seal-encrypt", icon, tr!("command.encrypt"), encrypts || stays_open).tooltip(missing.unwrap_or_else(|| tr!("compose.encrypt_note")))
        });
        let buttons = h_flex()
            .flex_none()
            .gap_0p5()
            .children(sign.map(|sign: Button| sign.on_click(cx.listener(|this, _, _, cx| this.toggle_sign(cx)))))
            .children(encrypt.map(|encrypt: Button| encrypt.on_click(cx.listener(|this, _, _, cx| this.toggle_encrypt(cx)))));
        // They come once the certificates were looked up.
        Some(ui::appear("seals-come", buttons, cx))
    }

    /// What keeps the message from being encrypted, for as long as somebody wants that.
    pub(super) fn render_obstacle(&self, window: &mut Window, cx: &mut Context<Composer>) -> Option<Reveal> {
        let why = self.stays_open();
        let there = why.is_some();
        let words = motion::last("last-obstacle", why, window, cx).unwrap_or_default();
        let theme = cx.theme();
        let give_up = Button::new("send-open").xsmall().outline().flex_none().label(tr!("compose.not_encrypted")).on_click(cx.listener(|this, _, _, cx| this.toggle_encrypt(cx)));
        let note = h_flex()
            .id("obstacle")
            .py_1p5()
            .gap_2()
            .text_xs()
            .border_b_1()
            .border_color(theme.border)
            .child(Icon::new(AppIcon::LockOpen).size_3p5().flex_none().text_color(theme.warning))
            .child(div().flex_1().min_w_0().child(words))
            .child(give_up)
            .when(there, |this| this.role(gpui_kit::Role::Alert));
        motion::folded("obstacle-fold", there, note, window, cx)
    }
}

#[cfg(test)]
mod tests {
    use betterletter_core::engine::Means;
    use betterletter_core::fake::Ring;
    use betterletter_core::{Address, Error, Reason};

    use super::obstacle;

    #[test]
    fn whoever_has_no_certificate_is_named() {
        let _language = crate::tests::language("en");
        let own = Ring::new().add("Me", "me@example.com", true);
        let means =
            |missing: &[&str]| Ok(Means { signer: None, reader: Some(own.clone()), missing: missing.iter().map(|name| Address::new(*name, format!("{}@example.com", name.to_lowercase()))).collect() });
        assert_eq!(obstacle(&means(&[]), "me@example.com"), None);
        assert!(obstacle(&means(&["Jan", "Ola"]), "me@example.com").unwrap().contains("Jan, Ola"));
        assert!(obstacle(&Ok(Means::default()), "me@example.com").unwrap().contains("me@example.com"));
        assert!(obstacle(&Err(Error::Refused(Reason::Keychain("locked".into()).into())), "me@example.com").unwrap().contains("locked"));
    }
}
