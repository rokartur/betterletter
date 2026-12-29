//! Signed and encrypted mail in the settings: what is done without a word, and which certificates the user has.

use std::path::Path;
use std::rc::Rc;

use betterletter_core::x509::Cert;
use betterletter_core::{Error, oauth};
use gpui_kit::component::setting::{SettingGroup, SettingItem};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::*;

use super::fields::switch;
use crate::ui::icons::AppIcon;
use crate::ui::{self, TEXT, Variant};
use crate::{dates, errors, files, tr};

/// Those in the keychain; None while it is being looked through.
pub type Certificates = Option<Rc<Result<Vec<Cert>, Error>>>;

/// Where macOS has had the program that takes certificates in.
const PROGRAMS: [&str; 2] = ["/System/Library/CoreServices/Applications/Keychain Access.app", "/System/Applications/Utilities/Keychain Access.app"];

pub fn group(certificates: &Certificates) -> SettingGroup {
    let certificates = certificates.clone();
    let list = SettingItem::render(move |_, _, cx| render(&certificates, cx)).id("certificates").keywords([tr!("settings.certificates")]);
    SettingGroup::new()
        .title(tr!("settings.seals"))
        .item(switch("sign", tr!("settings.sign"), |settings| settings.sign, |settings, on| settings.sign = on).description(tr!("settings.sign_note")))
        .item(switch("encrypt", tr!("settings.encrypt"), |settings| settings.encrypt, |settings, on| settings.encrypt = on).description(tr!("settings.encrypt_note")))
        .item(list)
}

fn render(certificates: &Certificates, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let note = |text: SharedString| div().text_size(TEXT).text_color(theme.muted_foreground).child(text);
    let program = PROGRAMS.into_iter().map(Path::new).find(|path| path.exists());
    let open = program.map(|path| h_flex().child(ui::button("open-keychain", Variant::Secondary, tr!("settings.open_keychain")).h(px(28.)).on_click(move |_, _, cx| files::open(path, cx))));
    let content = match certificates.as_deref() {
        None => return h_flex().h(px(28.)).child(Spinner::new().small()).into_any_element(),
        Some(Err(error)) => note(errors::explain(error).into()),
        Some(Ok(own)) if own.is_empty() => note(tr!("settings.no_certificates")),
        Some(Ok(own)) => v_flex().gap_2().children(own.iter().map(|cert| row(cert, oauth::now(), cx))),
    };
    v_flex().w_full().gap_3().child(content).children(open).into_any_element()
}

fn row(cert: &Cert, now: i64, cx: &App) -> Div {
    let theme = cx.theme();
    let day = |at: i64| dates::on_paper(at, dates::now().time_zone());
    let term = match now {
        now if now < cert.starts => tr!("settings.valid_from", date = day(cert.starts)),
        now if now > cert.ends => tr!("settings.expired_on", date = day(cert.ends)),
        _ => tr!("settings.valid_until", date = day(cert.ends)),
    };
    let only = match (cert.signs(), cert.seals()) {
        (true, false) => tr!("settings.only_signs"),
        (false, true) => tr!("settings.only_seals"),
        _ => cert.issued_by().into(),
    };
    let good = cert.is_valid(now);
    let icon = if good { Icon::new(AppIcon::BadgeCheck).text_color(theme.success) } else { Icon::new(AppIcon::BadgeAlert).text_color(theme.warning) };
    let small = || div().text_xs().text_color(theme.muted_foreground).truncate();
    h_flex()
        .w_full()
        .gap_3()
        .child(icon.size_4().flex_none())
        .child(v_flex().flex_1().min_w_0().child(div().text_size(TEXT).truncate().child(cert.holder())).child(small().child(cert.emails.join(", "))))
        .child(
            v_flex()
                .min_w_0()
                .max_w(relative(0.5))
                .items_end()
                .child(small().max_w_full().text_color(if good { theme.muted_foreground } else { theme.warning }).child(term))
                .child(small().max_w_full().child(only)),
        )
}
