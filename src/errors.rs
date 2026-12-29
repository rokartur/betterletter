//! What went wrong, in the user's language.

use betterletter_core::{Distrust, Error, Reason, Said, Trouble};
use rust_i18n::t;

/// What went wrong, and what the user can do about it.
pub fn explain(error: &Error) -> String {
    match error {
        Error::Offline(_) => t!("error.offline").to_string(),
        Error::SignInAgain(_) => t!("error.sign_in_again").to_string(),
        Error::Certificate(certificate) => t!("error.certificate", host = certificate.host).to_string(),
        Error::Unconfirmed(_) => t!("error.unconfirmed").to_string(),
        Error::Paused => t!("error.paused").to_string(),
        // The app's own words need no others around them.
        Error::SignIn(Said::Own(reason)) | Error::Refused(Said::Own(reason)) | Error::Protocol(Said::Own(reason)) | Error::Store(Said::Own(reason)) => why(reason),
        Error::SignIn(Said::Theirs(said)) => t!("error.sign_in", said = said).to_string(),
        Error::Refused(Said::Theirs(said)) => t!("error.refused", said = said).to_string(),
        Error::Protocol(Said::Theirs(said)) => t!("error.protocol", said = said).to_string(),
        Error::Store(Said::Theirs(said)) => t!("error.store", said = said).to_string(),
    }
}

/// The reason alone, for a place that says already what it is about.
pub fn in_short(error: &Error) -> String {
    if matches!(error, Error::Certificate(_) | Error::Paused) { explain(error) } else { words(&error.said()) }
}

pub fn words(said: &Said) -> String {
    match said {
        Said::Theirs(text) => text.clone(),
        Said::Own(reason) => why(reason),
    }
}

/// Why a certificate is not trusted, as a sentence.
pub fn distrust(reason: &Distrust) -> String {
    match reason {
        Distrust::Expired => t!("account.distrust_expired"),
        Distrust::Early => t!("account.distrust_early"),
        Distrust::Revoked => t!("account.distrust_revoked"),
        Distrust::Issuer => t!("account.distrust_issuer"),
        Distrust::Host => t!("account.distrust_host"),
        Distrust::Else(said) => t!("account.distrust_else", said = said),
    }
    .to_string()
}

fn why(reason: &Reason) -> String {
    match reason {
        Reason::NoNetwork => t!("why.no_network"),
        Reason::NoHost(host) => t!("why.no_host", host = host),
        Reason::NoAnswer(host) => t!("why.no_answer", host = host),
        Reason::NobodyIn(host, port) => t!("why.nobody_in", host = host, port = port),
        Reason::Slow => t!("why.slow"),
        Reason::HungUp => t!("why.hung_up"),
        Reason::NoServer(domain) => t!("why.no_server", domain = domain),
        Reason::NotMail(protocol) => t!("why.not_mail", protocol = protocol),
        Reason::NoEncryption(host, port) => t!("why.no_encryption", host = host, port = port),
        Reason::Insecure(host, why) => t!("why.insecure", host = host, why = why),
        Reason::Garbled(_) => t!("why.garbled"),
        Reason::Silent => t!("why.silent"),
        Reason::Status(status) => t!("why.status", status = status),
        Reason::NoPasswords => t!("why.no_passwords"),
        Reason::Cancelled => t!("why.cancelled"),
        Reason::NoBrowser => t!("why.no_browser"),
        Reason::NoPermission => t!("why.no_permission"),
        Reason::NothingKept => t!("why.nothing_kept"),
        Reason::NoClient => t!("why.no_client"),
        Reason::Keychain(why) => t!("why.keychain", why = why),
        Reason::AccountTwice(email) => t!("why.account_twice", email = email),
        Reason::AccountGone => t!("why.account_gone"),
        Reason::FolderGone => t!("why.folder_gone"),
        Reason::NoFolder => t!("why.no_folder"),
        Reason::Taken(name) => t!("why.taken", name = name),
        Reason::NoName => t!("why.no_name"),
        Reason::Splits(sign) => t!("why.splits", sign = sign),
        Reason::NotThere => t!("why.not_there"),
        Reason::MessageGone => t!("why.message_gone"),
        Reason::MessageBroken => t!("why.message_broken"),
        Reason::NotHere => t!("why.not_here"),
        Reason::NoAttachments => t!("why.no_attachments"),
        Reason::NoMail => t!("why.no_mail"),
        Reason::NoRecipients => t!("why.no_recipients"),
        Reason::NotAnAddress(text) => t!("why.not_an_address", text = text),
        Reason::NoKey => t!("why.no_key"),
        Reason::BadSeal => t!("why.bad_seal"),
        Reason::NoCertificate(email) => t!("why.no_certificate", email = email),
        Reason::Letters => t!("why.letters"),
        Reason::TooLarge(size, limit) => t!("why.too_large", size = size, limit = limit),
        Reason::File(name, Trouble::Gone) => t!("why.file_gone", name = name),
        Reason::File(name, Trouble::Forbidden) => t!("why.file_forbidden", name = name),
        Reason::File(name, Trouble::Full) => t!("why.file_full", name = name),
        Reason::File(name, Trouble::Else(why)) => t!("why.file_else", name = name, why = why),
        Reason::NotMade => t!("why.not_made"),
        Reason::Script(name, why) => t!("why.script", name = name, why = why),
        Reason::Newer => t!("why.newer"),
        Reason::MacOnly => t!("why.mac_only"),
        Reason::Bug => t!("why.bug"),
    }
    .to_string()
}
