//! What each provider wants from someone who signs in with a mail app, and where to get it.

use betterletter_core::Provider;
use gpui_kit::SharedString;

use crate::tr;

/// How to get a password a mail app can use, where the usual one does not work.
pub struct Help {
    /// What the provider calls such a password.
    pub password: SharedString,
    pub steps: Vec<SharedString>,
    /// Where it is made.
    pub link: &'static str,
}

/// The host of a link, which is how people know a place on the web.
pub fn place(link: &'static str) -> &'static str {
    link.split('/').nth(2).unwrap_or(link)
}

fn under(host: &str, domains: &[&str]) -> bool {
    domains.iter().any(|domain| host == *domain || host.strip_suffix(domain).is_some_and(|rest| rest.ends_with('.')))
}

/// Help for the server at `host` and `port`; None where the usual password does.
pub fn password(provider: Provider, host: &str, port: u16) -> Option<Help> {
    let host = host.to_ascii_lowercase();
    let help = |password: SharedString, steps: Vec<SharedString>, link| Some(Help { password, steps, link });
    match provider {
        Provider::ICloud => help(tr!("account.icloud_password"), vec![tr!("account.icloud_1"), tr!("account.icloud_2"), tr!("account.icloud_3")], "https://account.apple.com/account/manage"),
        Provider::Google => help(tr!("account.app_password"), vec![tr!("account.google_1"), tr!("account.google_2"), tr!("account.google_3")], "https://myaccount.google.com/apppasswords"),
        _ if under(&host, &["yahoo.com", "yahoo.co.jp"]) => {
            help(tr!("account.app_password"), vec![tr!("account.yahoo_1"), tr!("account.yahoo_2"), tr!("account.yahoo_3")], "https://login.yahoo.com/account/security")
        }
        _ if under(&host, &["aol.com"]) => help(tr!("account.app_password"), vec![tr!("account.yahoo_1"), tr!("account.yahoo_2"), tr!("account.yahoo_3")], "https://login.aol.com/account/security"),
        _ if under(&host, &["fastmail.com", "messagingengine.com"]) => {
            help(tr!("account.app_password"), vec![tr!("account.fastmail_1"), tr!("account.fastmail_2")], "https://app.fastmail.com/settings/security")
        }
        // Any other port here may be a server of the user's own.
        _ if host == "127.0.0.1" && port == 1143 => help(tr!("account.bridge_password"), vec![tr!("account.proton_1"), tr!("account.proton_2")], "https://proton.me/mail/bridge"),
        _ => None,
    }
}

/// How to register this app with a provider that lets only registered ones in, and what the fields for it are called.
pub struct Program {
    pub why: SharedString,
    pub steps: Vec<SharedString>,
    pub link: &'static str,
    /// The provider gives a secret along with the ID.
    pub secret: bool,
}

pub fn program(provider: Provider) -> Option<Program> {
    match provider {
        Provider::Microsoft => Some(Program {
            why: tr!("account.microsoft_why"),
            steps: vec![tr!("account.microsoft_1"), tr!("account.microsoft_2"), tr!("account.microsoft_3"), tr!("account.microsoft_4")],
            link: "https://entra.microsoft.com/#view/Microsoft_AAD_RegisteredApps/ApplicationsListBlade",
            secret: false,
        }),
        Provider::Google => Some(Program {
            why: tr!("account.google_why"),
            steps: vec![tr!("account.program_google_1"), tr!("account.program_google_2"), tr!("account.program_google_3")],
            link: "https://console.cloud.google.com/auth/clients",
            secret: true,
        }),
        _ => None,
    }
}

/// A password as the provider takes it: Google shows its own in four groups with spaces between them.
pub fn tidy(provider: Provider, typed: &str) -> String {
    let trimmed = typed.trim_matches(['\r', '\n', '\t']).trim();
    let whole: String = trimmed.split_whitespace().collect();
    if provider == Provider::Google && whole.len() == 16 && whole.chars().all(|c| c.is_ascii_lowercase()) { whole } else { trimmed.to_string() }
}

#[cfg(test)]
mod tests {
    use betterletter_core::Provider;

    use super::{password, place, tidy};

    #[test]
    fn an_app_password_of_google_loses_its_spaces_and_others_keep_theirs() {
        assert_eq!(tidy(Provider::Google, " abcd efgh ijkl mnop\n"), "abcdefghijklmnop");
        assert_eq!(tidy(Provider::Google, "my own pass phrase"), "my own pass phrase");
        assert_eq!(tidy(Provider::Other, "abcd efgh ijkl mnop"), "abcd efgh ijkl mnop");
    }

    #[test]
    fn help_is_there_for_those_who_want_a_password_of_their_own_kind() {
        let _language = crate::tests::language("en");
        assert!(password(Provider::ICloud, "imap.mail.me.com", 993).is_some_and(|help| place(help.link).ends_with(".apple.com")));
        assert!(password(Provider::Other, "imap.mail.yahoo.com", 993).is_some_and(|help| help.link.contains("yahoo")));
        assert!(password(Provider::Other, "127.0.0.1", 1143).is_some_and(|help| help.link.contains("proton")));
        for (host, port) in [("imap.notyahoo.com", 993), ("imap.example.org", 993), ("127.0.0.1", 993)] {
            assert!(password(Provider::Other, host, port).is_none(), "{host}");
        }
    }
}
