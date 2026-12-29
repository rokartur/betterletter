//! What the seal of a message says: who signed it and whether that can be believed, and that others cannot read it.

use betterletter_core::store::{Opened, Signed, Standing};
use betterletter_core::x509::Cert;
use betterletter_core::{Distrust, Error, MessageId, Seal};
use gpui_kit::base::SelectableText;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::message::note;
use super::{Entry, Reader};
use crate::ui::icons::AppIcon;
use crate::ui::{self, TEXT};
use crate::{dates, errors, tr};

/// Whom a signature belongs to, as far as its certificate tells.
fn signer(signed: &Signed) -> SharedString {
    signed.certs.first().map(Cert::holder).filter(|name| !name.is_empty()).map_or_else(|| tr!("seal.somebody"), Into::into)
}

/// What is wrong with a signature, and whether that means the words may not be the sender's.
fn doubt(signed: &Signed, from: &str) -> Option<(SharedString, bool)> {
    let another = || tr!("seal.another", from = from, name = signer(signed));
    Some(match &signed.standing {
        Standing::Good => return None,
        Standing::Changed => (tr!("seal.changed"), true),
        Standing::Unknown => (tr!("seal.unknown"), false),
        Standing::Another | Standing::Distrusted(Distrust::Host) => (another(), true),
        Standing::Distrusted(Distrust::Expired) => (tr!("seal.expired"), false),
        Standing::Distrusted(Distrust::Early) => (tr!("seal.early"), false),
        Standing::Distrusted(Distrust::Revoked) => (tr!("seal.revoked"), true),
        Standing::Distrusted(Distrust::Issuer) => (tr!("seal.issuer_unknown"), false),
        Standing::Distrusted(Distrust::Else(said)) => (tr!("seal.distrusted", said = said), false),
    })
}

/// How the badge of a signature looks.
fn sign(signed: &Signed, from: &str, cx: &App) -> Icon {
    let theme = cx.theme();
    match doubt(signed, from) {
        None => Icon::new(AppIcon::BadgeCheck).text_color(theme.success),
        Some((_, grave)) => Icon::new(AppIcon::BadgeAlert).text_color(if grave { theme.danger } else { theme.warning }),
    }
}

/// Pairs of digits, eight to a row: easier to compare than one long line that breaks anywhere.
fn in_rows(pairs: &str) -> String {
    let pairs: Vec<&str> = pairs.split(':').collect();
    pairs.chunks(8).map(|row| row.join(":")).collect::<Vec<_>>().join("\n")
}

/// Everything there is to know about the seal of a message, for whoever wants to compare it by eye.
fn about(opened: &Opened, encrypted: bool, from: &str, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let muted = theme.muted_foreground;
    let title = |icon: Icon, title: SharedString, text: SharedString| {
        h_flex()
            .items_start()
            .gap_2()
            .child(icon.size_4().flex_none().mt_px())
            .child(v_flex().flex_1().min_w_0().gap_0p5().child(div().font_medium().child(title)).child(div().text_xs().text_color(muted).child(text)))
    };
    let row = |name: SharedString, value: Div| {
        h_flex().items_start().gap_2().text_xs().line_height(px(18.)).child(div().flex_none().w(px(104.)).text_color(muted).child(name)).child(value.flex_1().min_w_0())
    };
    let line = |name: SharedString, id: &'static str, value: String| row(name, div().child(SelectableText::new(id, value)));
    let digits = |name: SharedString, id: &'static str, pairs: String| row(name, div().font_family(theme.mono_font_family.clone()).child(SelectableText::new(id, in_rows(&pairs))));
    let signature = opened.signed.as_ref().map(|signed| {
        let icon = sign(signed, from, cx);
        let said = doubt(signed, from).map_or_else(|| tr!("seal.good"), |(text, _)| text);
        let day = |at: i64| dates::on_paper(at, dates::now().time_zone());
        let cert = signed.certs.first().map(|cert| {
            v_flex()
                .pl_6()
                .children((!cert.emails.is_empty()).then(|| line(tr!("seal.addresses"), "seal-addresses", cert.emails.join(", "))))
                .children(signed.at.map(|at| line(tr!("seal.on"), "seal-on", dates::full(at, dates::now().time_zone()))))
                .child(line(tr!("seal.issued_by"), "seal-issuer", cert.issued_by()))
                .child(line(tr!("seal.valid"), "seal-valid", format!("{} – {}", day(cert.starts), day(cert.ends))))
                .child(digits(tr!("seal.serial"), "seal-serial", cert.serial_text()))
                .child(digits(tr!("seal.fingerprint"), "seal-print", cert.fingerprint()))
        });
        v_flex().gap_2().child(title(icon, tr!("seal.signed_by", name = signer(signed)), said)).children(cert)
    });
    let secret = encrypted.then(|| {
        let text = if signature.is_some() { tr!("seal.encrypted_hint") } else { tr!("seal.encrypted_unsigned") };
        title(Icon::new(AppIcon::Lock).text_color(theme.foreground), tr!("seal.encrypted"), text)
    });
    v_flex().w(px(400.)).gap_3().text_size(TEXT).children(signature).children(secret).into_any_element()
}

impl Reader {
    /// The badges beside the sender's name. Nothing is claimed about a signature before it was checked.
    pub(super) fn render_seal(&self, entry: &Entry, cx: &mut Context<Reader>) -> Option<AnyElement> {
        let (id, encrypted, opened) = (entry.message.id, entry.message.seal == Seal::Encrypted, entry.opened.clone().unwrap_or_default());
        if !encrypted && opened.signed.is_none() {
            return None;
        }
        let from: SharedString = entry.message.from.email.clone().into();
        let name = match &opened.signed {
            Some(signed) if encrypted => tr!("seal.both", name = signer(signed)),
            Some(signed) => tr!("seal.signed_by", name = signer(signed)),
            None => tr!("seal.encrypted"),
        };
        let marks = h_flex()
            .gap_1()
            .children(opened.signed.as_ref().map(|signed| sign(signed, &from, cx).size_3p5()))
            .when(encrypted, |this| this.child(Icon::new(AppIcon::Lock).size_3p5().text_color(cx.theme().muted_foreground)));
        let button = Button::new(("seal", id as u64)).ghost().xsmall().flex_none().px_1().child(marks).accessibility_label(name.clone()).tooltip(name);
        let badge = Popover::new(("seal-about", id as u64)).trigger(button).content(move |_, _, cx| about(&opened, encrypted, &from, cx));
        // It comes when the seal was looked at.
        let signed = entry.opened.as_ref().is_some_and(|opened| opened.signed.is_some());
        Some(ui::appear(("seal-comes", id as u64 * 2 + u64::from(signed)), div().flex_none().child(badge), cx))
    }

    /// What is wrong with a signature, over the text it is about.
    pub(super) fn doubts(&self, entry: &Entry, cx: &mut Context<Reader>) -> Option<Stateful<Div>> {
        let id = entry.message.id;
        let opened = entry.opened.as_ref()?;
        if let Some(signed) = &opened.signed {
            let from: SharedString = entry.message.from.email.clone().into();
            let (text, grave) = doubt(signed, &from)?;
            let color = if grave { cx.theme().danger } else { cx.theme().warning };
            let (opened, encrypted) = (opened.clone(), entry.message.seal == Seal::Encrypted);
            let show = (!signed.certs.is_empty()).then(|| {
                Popover::new(("doubt-about", id as u64))
                    .anchor(Anchor::TopRight)
                    .trigger(Button::new(("doubt", id as u64)).xsmall().outline().label(tr!("seal.show")))
                    .content(move |_, _, cx| about(&opened, encrypted, &from, cx))
            });
            return Some(note(("seal-note", id as u64), Icon::new(AppIcon::BadgeAlert).text_color(color), text, cx).children(show));
        }
        // An encrypted message that stays closed says so in place of its text.
        let failure = opened.failure.as_ref().filter(|_| entry.message.seal != Seal::Encrypted)?;
        let waits = matches!(failure, Error::Paused) || failure.is_on_the_way();
        let text = if waits { tr!("seal.unchecked_offline") } else { tr!("seal.unchecked", why = errors::explain(failure)) };
        let again = (!matches!(failure, Error::Paused))
            .then(|| Button::new(("check-again", id as u64)).xsmall().outline().label(tr!("reader.try_again")).on_click(cx.listener(move |this, _, _, cx| this.look_again(id, cx))));
        Some(note(("seal-note", id as u64), AppIcon::BadgeAlert.into(), text, cx).children(again))
    }

    /// Looks under a seal once more, as when a certificate was added meanwhile.
    fn look_again(&mut self, id: MessageId, cx: &mut Context<Reader>) {
        self.post.read(cx).engine.unseal(id);
        if let Some(entry) = self.entry(id) {
            entry.opened = None;
        }
        cx.notify();
    }

    /// Why an encrypted message stays closed, in place of its text.
    pub(super) fn render_closed(&self, id: MessageId, why: &Error, cx: &mut Context<Reader>) -> AnyElement {
        let theme = cx.theme();
        h_flex()
            .px_4()
            .pb_4()
            .gap_2()
            .text_size(TEXT)
            .text_color(theme.muted_foreground)
            .child(Icon::new(AppIcon::Lock).size_4().flex_none())
            .child(div().min_w_0().child(errors::explain(why)))
            .child(Button::new(("again", id as u64)).xsmall().flex_none().label(tr!("reader.try_again")).on_click(cx.listener(move |this, _, _, cx| this.read_again(id, cx))))
            .into_any_element()
    }
}

/// Whether what `opened` says is a reason to give up on the words of a message.
pub(super) fn stays_closed(opened: Option<&Opened>) -> Option<Error> {
    opened.filter(|opened| !opened.is_open()).and_then(|opened| opened.failure.clone())
}

/// The mark of a folded message whose text takes a key.
pub(super) fn locked(cx: &App) -> Icon {
    Icon::new(AppIcon::Lock).size_3().flex_none().text_color(cx.theme().muted_foreground)
}

#[cfg(test)]
mod tests {
    use betterletter_core::store::{Opened, Signed, Standing};
    use betterletter_core::{Distrust, Error, Reason};

    use super::{doubt, stays_closed};

    #[test]
    fn a_doubt_says_whether_the_words_may_be_somebody_elses() {
        let grave = |standing: Standing| doubt(&Signed { certs: Vec::new(), at: None, standing }, "jan@example.org").map(|(_, grave)| grave);
        assert_eq!(grave(Standing::Good), None);
        assert_eq!([Standing::Changed, Standing::Another, Standing::Distrusted(Distrust::Revoked)].map(grave), [Some(true); 3]);
        assert_eq!([Standing::Unknown, Standing::Distrusted(Distrust::Issuer), Standing::Distrusted(Distrust::Expired)].map(grave), [Some(false); 3]);
    }

    #[test]
    fn only_a_failure_keeps_a_message_closed() {
        let failure = Error::Refused(Reason::NoKey.into());
        assert_eq!(stays_closed(Some(&Opened::failed(failure.clone()))), Some(failure));
        assert_eq!((stays_closed(None), stays_closed(Some(&Opened::default()))), (None, None));
    }
}
