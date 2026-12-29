//! Finds the servers of a mailbox from its address alone: the known providers, the provider's own autoconfig file,
//! Thunderbird's database, the provider behind the domain's MX record, SRV records, and at last the usual host names.
//! Only the domain ever leaves this computer, never the address.

use std::sync::mpsc;
use std::time::{Duration, Instant};

use quick_xml::events::Event;

use crate::address::{ascii_domain, split};
use crate::error::{Error, Reason, Result};
use crate::net::{Accepted, Stream};
use crate::provider::{Provider, Security, Server, Servers, SignIn, known};
use crate::{dns, http, imap};

/// Where the servers were found; a guess deserves a look before a password goes there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Known,
    /// The mail provider publishes them.
    Provider,
    /// Thunderbird's database.
    Database,
    /// The domain's mail goes to a provider we know.
    MailHost,
    Dns,
    /// The usual names answered.
    Guess,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub servers: Servers,
    pub source: Source,
}

const DATABASE: &str = "https://autoconfig.thunderbird.net/v1.1/";

/// How long all the lookups together may take.
const PATIENCE: Duration = Duration::from_secs(10);

pub fn discover(email: &str) -> Result<Found> {
    let (_, domain) = split(email).ok_or_else(|| Error::Refused(Reason::NotAnAddress(email.to_string()).into()))?;
    if let Some(servers) = known(email) {
        return Ok(Found { servers, source: Source::Known });
    }
    let domain = ascii_domain(domain);
    let nobody = || Error::Offline(Reason::NoServer(domain.to_string()).into());
    if is_reserved(&domain) {
        return Err(nobody());
    }
    if let Some(found) = published(email, &domain) {
        return Ok(found);
    }
    guess(email, &domain).map(|servers| Found { servers, source: Source::Guess }).ok_or_else(nobody)
}

/// Whether a domain is one that nobody can have (RFC 6761), so that there is nobody to ask about it.
fn is_reserved(domain: &str) -> bool {
    matches!(domain.rsplit('.').next(), Some("example" | "test" | "invalid" | "localhost"))
}

/// Asks everyone who may know at once and takes the most trusted answer.
fn published(email: &str, domain: &str) -> Option<Found> {
    type Ask = Box<dyn FnOnce() -> Option<Servers> + Send>;
    let (own, at_domain) = (email.to_string(), domain.to_string());
    let asks: Vec<(Source, Ask)> = vec![
        // The provider's own word comes first, then what the MX record says about who runs the mail.
        (Source::Provider, {
            let (email, domain) = (own.clone(), at_domain.clone());
            Box::new(move || {
                [format!("https://autoconfig.{domain}/mail/config-v1.1.xml"), format!("https://{domain}/.well-known/autoconfig/mail/config-v1.1.xml")]
                    .iter()
                    .find_map(|url| config(&http::get(url).ok()?, &email))
            })
        }),
        (Source::Database, {
            let (email, domain) = (own.clone(), at_domain.clone());
            Box::new(move || config(&http::get(&format!("{DATABASE}{domain}")).ok()?, &email))
        }),
        (Source::MailHost, {
            let (email, domain) = (own.clone(), at_domain.clone());
            Box::new(move || by_mail_host(&email, &domain))
        }),
        (Source::Dns, Box::new(move || by_service(&own, &at_domain))),
    ];
    let (sender, answers) = mpsc::channel();
    let mut order: Vec<(Source, Option<Option<Servers>>)> = Vec::new();
    for (at, (source, ask)) in asks.into_iter().enumerate() {
        order.push((source, None));
        let sender = sender.clone();
        std::thread::spawn(move || {
            let _ = sender.send((at, ask()));
        });
    }
    let deadline = Instant::now() + PATIENCE;
    loop {
        // An answer counts once everything more trusted has said no.
        for (source, answer) in &order {
            match answer {
                Some(Some(servers)) => return Some(Found { servers: servers.clone(), source: *source }),
                Some(None) => {}
                None => break,
            }
        }
        if order.iter().all(|(_, answer)| answer.is_some()) {
            return None;
        }
        match answers.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok((at, answer)) => order[at].1 = Some(answer),
            // Out of time: the best of what came.
            Err(_) => return order.into_iter().find_map(|(source, answer)| Some(Found { servers: answer??, source })),
        }
    }
}

/// The provider behind a custom domain: Google Workspace, Microsoft 365, iCloud+, or one Thunderbird knows by the
/// domain of the mail host.
fn by_mail_host(email: &str, domain: &str) -> Option<Servers> {
    let host = dns::mx(domain).into_iter().next()?.host.to_ascii_lowercase();
    if let Some(provider) = Provider::of_mx(&host) {
        return provider.servers(email);
    }
    // `mx1.mail.example.net`: `mail.example.net`, then `example.net`.
    let labels: Vec<&str> = host.trim_end_matches('.').split('.').collect();
    (1..labels.len().saturating_sub(1)).take(3).map(|skip| labels[skip..].join(".")).filter(|base| base != domain).find_map(|base| config(&http::get(&format!("{DATABASE}{base}")).ok()?, email))
}

/// RFC 6186: `_imaps._tcp` and its relatives.
fn by_service(email: &str, domain: &str) -> Option<Servers> {
    let find = |services: [(&str, Security); 2]| {
        services.into_iter().find_map(|(service, security)| dns::srv(service, domain).into_iter().next().map(|srv| Server::new(srv.host.to_ascii_lowercase(), srv.port, security, email)))
    };
    let imap = find([("_imaps._tcp", Security::Tls), ("_imap._tcp", Security::StartTls)])?;
    let smtp = find([("_submissions._tcp", Security::Tls), ("_submission._tcp", Security::StartTls)])?;
    Some(described(imap, smtp, String::new()))
}

fn described(imap: Server, smtp: Server, name: String) -> Servers {
    let provider = Provider::of_host(&imap.host);
    let sign_in = match provider {
        Provider::Google => vec![SignIn::OAuth, SignIn::Password],
        Provider::Microsoft => vec![SignIn::OAuth],
        _ => vec![SignIn::Password],
    };
    Servers { provider, name, imap, smtp, sign_in }
}

/// Reads Thunderbird's autoconfig format: the first IMAP and the first SMTP server with a kind of connection and
/// sign-in this app has.
pub fn config(xml: &str, email: &str) -> Option<Servers> {
    #[derive(Default)]
    struct Entry {
        host: String,
        port: String,
        socket: String,
        user: String,
        sign_in: Vec<String>,
    }
    let (local, domain) = split(email)?;
    let mut reader = quick_xml::Reader::from_str(xml);
    let (mut entry, mut kind, mut text, mut name) = (None::<Entry>, String::new(), String::new(), String::new());
    let (mut imap, mut smtp) = (None, None);
    let server = |entry: Entry| {
        let security = match entry.socket.to_ascii_uppercase().as_str() {
            "SSL" => Security::Tls,
            "STARTTLS" => Security::StartTls,
            _ => return None,
        };
        let provider = Provider::of_host(&entry.host);
        // OAuth needs an app registered with that provider, and those are Google and Microsoft only.
        let usable = entry.sign_in.is_empty() || entry.sign_in.iter().any(|way| way.starts_with("password") || way == "plain" || way == "OAuth2" && provider != Provider::Other);
        let user = if entry.user.is_empty() { "%EMAILADDRESS%" } else { &entry.user };
        let user = user.replace("%EMAILADDRESS%", email).replace("%EMAILLOCALPART%", local).replace("%EMAILDOMAIN%", domain);
        let host = entry.host.replace("%EMAILDOMAIN%", domain);
        (usable && !host.is_empty()).then(|| Some(Server::new(host.to_ascii_lowercase(), entry.port.parse().ok()?, security, user))).flatten()
    };
    loop {
        match reader.read_event() {
            Ok(Event::Start(start)) => {
                text.clear();
                let tag = start.local_name().as_ref().to_string();
                if tag == "incomingServer" || tag == "outgoingServer" {
                    kind = start.attributes().flatten().find(|attribute| attribute.key.as_ref() == "type").map(|attribute| attribute.value.to_string()).unwrap_or_default();
                    entry = Some(Entry::default());
                }
            }
            Ok(Event::Text(piece)) => text.push_str(&piece),
            Ok(Event::GeneralRef(entity)) => text.push(match entity.as_ref() {
                "amp" => '&',
                "lt" => '<',
                "gt" => '>',
                _ => ' ',
            }),
            Ok(Event::End(end)) => {
                let value = text.trim().to_string();
                match (end.local_name().as_ref(), entry.as_mut()) {
                    ("incomingServer", _) => {
                        if let Some(entry) = entry.take().filter(|_| kind == "imap" && imap.is_none()) {
                            imap = server(entry);
                        }
                    }
                    ("outgoingServer", _) => {
                        if let Some(entry) = entry.take().filter(|_| kind == "smtp" && smtp.is_none()) {
                            smtp = server(entry);
                        }
                    }
                    ("hostname", Some(entry)) => entry.host = value,
                    ("port", Some(entry)) => entry.port = value,
                    ("socketType", Some(entry)) => entry.socket = value,
                    ("username", Some(entry)) => entry.user = value,
                    ("authentication", Some(entry)) => entry.sign_in.push(value),
                    ("displayShortName", None) => name = value,
                    ("displayName", None) if name.is_empty() => name = value,
                    _ => {}
                }
                text.clear();
            }
            Ok(Event::Eof) | Err(_) => break,
            Ok(_) => {}
        }
    }
    Some(described(imap?, smtp?, name))
}

/// Tries the names mail servers usually have and takes the first that speaks the right protocol.
fn guess(email: &str, domain: &str) -> Option<Servers> {
    let mail_host = dns::mx(domain).into_iter().next().map(|mx| mx.host.to_ascii_lowercase());
    let hosts = |first: &str| {
        let mut hosts = vec![format!("{first}.{domain}"), format!("mail.{domain}"), domain.to_string()];
        hosts.extend(mail_host.clone());
        hosts.dedup();
        hosts
    };
    let candidates = |first: &str, ports: [(u16, Security); 2]| {
        ports
            .into_iter()
            .flat_map(|(port, security)| hosts(first).into_iter().map(move |host| (host, port, security)))
            .map(|(host, port, security)| Server::new(host, port, security, email))
            .collect::<Vec<_>>()
    };
    let imap = candidates("imap", [(993, Security::Tls), (143, Security::StartTls)]);
    let smtp = candidates("smtp", [(465, Security::Tls), (587, Security::StartTls)]);
    let imap = std::thread::spawn(move || first_that(imap, speaks_imap));
    let smtp = first_that(smtp, speaks_smtp);
    Some(described(imap.join().ok()??, smtp?, String::new()))
}

/// The first of `candidates` that `answers`, in their order, all asked at once.
fn first_that(candidates: Vec<Server>, answers: fn(&Server) -> bool) -> Option<Server> {
    let (sender, results) = mpsc::channel();
    for (at, server) in candidates.iter().cloned().enumerate() {
        let sender = sender.clone();
        std::thread::spawn(move || {
            let _ = sender.send((at, answers(&server)));
        });
    }
    let mut known: Vec<Option<bool>> = vec![None; candidates.len()];
    let deadline = Instant::now() + PATIENCE;
    loop {
        for (at, answer) in known.iter().enumerate() {
            match answer {
                Some(true) => return Some(candidates[at].clone()),
                Some(false) => {}
                None => break,
            }
        }
        if known.iter().all(Option::is_some) {
            return None;
        }
        match results.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok((at, answer)) => known[at] = Some(answer),
            Err(_) => return known.iter().position(|answer| *answer == Some(true)).map(|at| candidates[at].clone()),
        }
    }
}

/// A certificate the system does not trust still shows that a server is there; the user decides about it on sign-in.
fn speaks_imap(server: &Server) -> bool {
    matches!(imap::Client::connect(server, &Accepted::new()), Ok(_) | Err(Error::Certificate(_)))
}

fn speaks_smtp(server: &Server) -> bool {
    use std::io::Read as _;
    let hello = |stream: &mut Stream| {
        let mut start = [0; 3];
        stream.read_exact(&mut start).is_ok() && &start == b"220"
    };
    match Stream::connect(server, &Accepted::new()) {
        Ok(mut stream) => hello(&mut stream),
        Err(error) => matches!(error, Error::Certificate(_)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WP: &str = r#"<clientConfig version="1.1"><emailProvider id="wp.pl"><domain>wp.pl</domain><displayName>Poczta Wirtualna Polska</displayName><displayShortName>Poczta WP</displayShortName>
        <incomingServer type="pop3"><hostname>pop3.wp.pl</hostname><port>995</port><socketType>SSL</socketType><authentication>password-cleartext</authentication><username>%EMAILLOCALPART%</username></incomingServer>
        <incomingServer type="imap"><hostname>imap.wp.pl</hostname><port>993</port><socketType>SSL</socketType><authentication>password-cleartext</authentication><username>%EMAILLOCALPART%</username></incomingServer>
        <outgoingServer type="smtp"><hostname>smtp.%EMAILDOMAIN%</hostname><port>587</port><socketType>STARTTLS</socketType><authentication>password-cleartext</authentication><username>%EMAILADDRESS%</username></outgoingServer>
        <documentation url="http://x/?a=1&amp;b=2"><descr lang="pl">konfiguracja</descr></documentation></emailProvider></clientConfig>"#;

    #[test]
    fn nobody_is_asked_about_a_domain_nobody_can_have() {
        assert!(["nowak.example", "example", "a.b.test", "x.invalid", "localhost"].into_iter().all(is_reserved));
        assert!(!["example.org", "test.pl", "example.pl", "latest"].into_iter().any(is_reserved));
        assert_eq!(discover("jan@nowak.example").unwrap_err(), Error::Offline(Reason::NoServer("nowak.example".into()).into()));
    }

    #[test]
    fn reads_a_thunderbird_config() {
        let servers = config(WP, "jan@wp.pl").unwrap();
        assert_eq!(servers.name, "Poczta WP");
        assert_eq!(servers.imap, Server::new("imap.wp.pl", 993, Security::Tls, "jan"));
        assert_eq!(servers.smtp, Server::new("smtp.wp.pl", 587, Security::StartTls, "jan@wp.pl"));
        assert_eq!((servers.provider, servers.sign_in), (Provider::Other, vec![SignIn::Password]));
    }

    #[test]
    fn a_custom_domain_at_google_or_microsoft_signs_in_the_providers_way() {
        let google = WP.replace("imap.wp.pl", "imap.gmail.com").replace("password-cleartext", "OAuth2");
        assert_eq!(config(&google, "jan@example.com").map(|servers| (servers.provider, servers.sign_in)), None, "the SMTP host has no OAuth client");
        let google = google.replace("smtp.%EMAILDOMAIN%", "smtp.gmail.com");
        assert!(config(&google, "jan@example.com").is_none_or(|servers| servers.provider == Provider::Google));
        let microsoft = WP.replace("imap.wp.pl", "outlook.office365.com");
        assert_eq!(config(&microsoft, "jan@example.com").unwrap().sign_in, [SignIn::OAuth]);
    }

    #[test]
    fn skips_servers_without_encryption_and_survives_junk() {
        assert_eq!(config(&WP.replace(">SSL<", ">plain<"), "jan@wp.pl"), None);
        assert_eq!(config("<html><body>404</body></html>", "jan@wp.pl"), None);
        assert_eq!(config("<clientConfig><incomingServer type=\"imap\"><hostname>", "jan@wp.pl"), None);
        assert_eq!(config("", "jan@wp.pl"), None);
    }
}
