use serde::{Deserialize, Serialize};

use crate::address;

/// Who runs the mailbox, as far as signing in and the names of folders differ.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    ICloud,
    Google,
    Microsoft,
    #[default]
    Other,
    /// No server at all: mailboxes on this computer.
    Local,
}

/// How mail comes from the server.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Protocol {
    /// The server keeps the mail, and every device sees the same.
    #[default]
    Imap,
    /// The server only hands new mail out; it lives on this computer.
    Pop,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Security {
    /// TLS from the first byte: ports 993 and 465.
    #[default]
    Tls,
    /// A plain connection that turns to TLS before the password: ports 143 and 587.
    StartTls,
    /// No encryption: only a server on this computer or in this network.
    Plain,
}

/// Where and as whom to sign in.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Server {
    pub host: String,
    pub port: u16,
    pub security: Security,
    pub user: String,
}

impl Server {
    pub fn new(host: impl Into<String>, port: u16, security: Security, user: impl Into<String>) -> Server {
        Server { host: host.into(), port, security, user: user.into() }
    }
}

/// How the user proves the mailbox is theirs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SignIn {
    #[default]
    Password,
    OAuth,
}

/// The servers of a mailbox and the ways to sign in there, the preferred first.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Servers {
    pub provider: Provider,
    /// The provider's own name, such as `Poczta WP`; empty for a custom domain.
    pub name: String,
    pub imap: Server,
    pub smtp: Server,
    pub sign_in: Vec<SignIn>,
}

/// Domains Microsoft serves to people without a company account. From Thunderbird's ISPDB, December 2026.
const MICROSOFT: &str = "hotmail.com live.com msn.com outlook.com windowslive.com passport.com outlook.at outlook.be outlook.cl outlook.cz outlook.de \
outlook.dk outlook.es outlook.fr outlook.hu outlook.ie outlook.in outlook.it outlook.jp outlook.kr outlook.lv outlook.my outlook.ph outlook.pt outlook.sa outlook.sg \
outlook.sk outlook.co.id outlook.co.il outlook.co.th outlook.com.ar outlook.com.au outlook.com.br outlook.com.gr outlook.com.tr outlook.com.vn hotmail.be hotmail.ca \
hotmail.cl hotmail.cz hotmail.de hotmail.dk hotmail.es hotmail.fi hotmail.fr hotmail.gr hotmail.hu hotmail.it hotmail.lt hotmail.lv hotmail.my hotmail.nl hotmail.no \
hotmail.ph hotmail.rs hotmail.se hotmail.sg hotmail.sk hotmail.co.id hotmail.co.il hotmail.co.in hotmail.co.jp hotmail.co.kr hotmail.co.th hotmail.co.uk hotmail.co.za \
hotmail.com.ar hotmail.com.au hotmail.com.br hotmail.com.hk hotmail.com.tr hotmail.com.tw hotmail.com.vn live.at live.be live.ca live.cl live.cn live.de live.dk live.fi \
live.fr live.hk live.ie live.in live.it live.jp live.nl live.no live.ru live.se live.co.jp live.co.kr live.co.uk live.co.za live.com.ar live.com.au live.com.mx \
live.com.my live.com.ph live.com.pt live.com.sg livemail.tw";

/// Providers people use that Thunderbird's database does not know: domains, name, IMAP host, SMTP host. All on 993 and 465
/// with the whole address as the user.
const OTHERS: [(&[&str], &str, &str, &str); 4] = [
    (&["fastmail.com", "fastmail.fm", "sent.com", "messagingengine.com"], "Fastmail", "imap.fastmail.com", "smtp.fastmail.com"),
    (&["interia.pl", "interia.eu", "poczta.fm", "intmail.pl"], "Interia", "poczta.interia.pl", "poczta.interia.pl"),
    (&["zoho.com", "zohomail.com"], "Zoho Mail", "imap.zoho.com", "smtp.zoho.com"),
    (&["zoho.eu", "zohomail.eu"], "Zoho Mail", "imap.zoho.eu", "smtp.zoho.eu"),
];

/// Proton has no IMAP of its own: Proton Mail Bridge on this computer serves it, with a certificate it made itself.
const PROTON: [&str; 4] = ["proton.me", "protonmail.com", "protonmail.ch", "pm.me"];

impl Provider {
    pub fn of_domain(domain: &str) -> Option<Provider> {
        let domain = domain.to_ascii_lowercase();
        match domain.as_str() {
            "icloud.com" | "me.com" | "mac.com" => Some(Provider::ICloud),
            "gmail.com" | "googlemail.com" => Some(Provider::Google),
            domain if MICROSOFT.split_whitespace().any(|known| known == domain) => Some(Provider::Microsoft),
            _ => None,
        }
    }

    /// The provider behind a custom domain, by the host its mail goes to.
    pub fn of_mx(host: &str) -> Option<Provider> {
        let host = host.trim_end_matches('.').to_ascii_lowercase();
        let under = |domain: &str| host == domain || host.strip_suffix(domain).is_some_and(|rest| rest.ends_with('.'));
        if under("google.com") || under("googlemail.com") {
            Some(Provider::Google)
        } else if under("mail.protection.outlook.com") || under("olc.protection.outlook.com") || under("mx.microsoft") {
            Some(Provider::Microsoft)
        } else if under("mail.icloud.com") {
            Some(Provider::ICloud)
        } else {
            None
        }
    }

    pub fn of_host(host: &str) -> Provider {
        match host.to_ascii_lowercase().as_str() {
            "imap.gmail.com" | "imap.googlemail.com" => Provider::Google,
            "outlook.office365.com" | "imap-mail.outlook.com" | "imap.outlook.com" => Provider::Microsoft,
            host if host.ends_with("mail.me.com") => Provider::ICloud,
            _ => Provider::Other,
        }
    }

    /// The servers for `email`, for the providers whose addresses are fixed.
    pub fn servers(self, email: &str) -> Option<Servers> {
        let domain = address::split(email)?.1.to_ascii_lowercase();
        let (name, imap, smtp, sign_in) = match self {
            Provider::ICloud => ("iCloud", ("imap.mail.me.com", 993, Security::Tls), ("smtp.mail.me.com", 587, Security::StartTls), vec![SignIn::Password]),
            Provider::Google => ("Google", ("imap.gmail.com", 993, Security::Tls), ("smtp.gmail.com", 465, Security::Tls), vec![SignIn::OAuth, SignIn::Password]),
            Provider::Microsoft => {
                // Accounts of a company send through the Office host, personal ones through Outlook's.
                let smtp = if Provider::of_domain(&domain).is_some() { "smtp-mail.outlook.com" } else { "smtp.office365.com" };
                ("Microsoft", ("outlook.office365.com", 993, Security::Tls), (smtp, 587, Security::StartTls), vec![SignIn::OAuth])
            }
            Provider::Other | Provider::Local => return None,
        };
        let server = |(host, port, security): (&str, u16, Security)| Server::new(host, port, security, email);
        Some(Servers { provider: self, name: name.into(), imap: server(imap), smtp: server(smtp), sign_in })
    }

    /// Whether the server files a copy of each sent message by itself; appending another would show it twice.
    pub fn files_sent_mail(self) -> bool {
        matches!(self, Provider::Google | Provider::Microsoft)
    }
}

/// The servers known without asking anyone.
pub fn known(email: &str) -> Option<Servers> {
    let domain = address::split(email)?.1.to_ascii_lowercase();
    if let Some(provider) = Provider::of_domain(&domain) {
        return provider.servers(email);
    }
    if PROTON.contains(&domain.as_str()) {
        let server = |port| Server::new("127.0.0.1", port, Security::StartTls, email);
        return Some(Servers { provider: Provider::Other, name: "Proton Mail Bridge".into(), imap: server(1143), smtp: server(1025), sign_in: vec![SignIn::Password] });
    }
    let (_, name, imap, smtp) = OTHERS.iter().find(|(domains, ..)| domains.contains(&domain.as_str()))?;
    let server = |host: &str, port| Server::new(host, port, Security::Tls, email);
    Some(Servers { provider: Provider::Other, name: name.to_string(), imap: server(imap, 993), smtp: server(smtp, 465), sign_in: vec![SignIn::Password] })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_the_big_providers_by_domain() {
        let servers = known("jan@icloud.com").unwrap();
        assert_eq!((servers.provider, servers.imap.host.as_str(), servers.smtp.port, servers.smtp.security), (Provider::ICloud, "imap.mail.me.com", 587, Security::StartTls));
        assert_eq!(known("jan@Gmail.com").unwrap().sign_in, [SignIn::OAuth, SignIn::Password]);
        let outlook = known("jan@hotmail.co.uk").unwrap();
        assert_eq!((outlook.provider, outlook.smtp.host.as_str()), (Provider::Microsoft, "smtp-mail.outlook.com"));
        assert_eq!(known("jan@proton.me").unwrap().imap.host, "127.0.0.1");
        assert_eq!(known("jan@example.com"), None);
        assert_eq!(known("jan"), None);
    }

    #[test]
    fn knows_who_serves_a_custom_domain_by_its_mail_host() {
        assert_eq!(Provider::of_mx("ASPMX.L.GOOGLE.COM."), Some(Provider::Google));
        assert_eq!(Provider::of_mx("example-com.mail.protection.outlook.com"), Some(Provider::Microsoft));
        assert_eq!(Provider::of_mx("example-com.p-v1.mx.microsoft"), Some(Provider::Microsoft));
        assert_eq!(Provider::of_mx("mx01.mail.icloud.com"), Some(Provider::ICloud));
        assert_eq!(Provider::of_mx("mx.notgoogle.com"), None);
        // A company's own domain sends through the Office host.
        assert_eq!(Provider::Microsoft.servers("jan@example.com").unwrap().smtp.host, "smtp.office365.com");
    }
}
