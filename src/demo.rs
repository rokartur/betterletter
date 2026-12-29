//! A mailbox to try the app with: four accounts on servers inside the app itself, with mail in Polish and English.
//! Nothing leaves this computer.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use betterletter_core::engine::{Engine, Event, Kept};
use betterletter_core::fake::ring::{Kind, Wish};
use betterletter_core::fake::{EVERYTHING, Fake, Ring};
use betterletter_core::x509::{Cert, Curve};
use betterletter_core::{Account, Provider, Signature, marks, secrets, smime};

use crate::settings::Settings;

/// A folder of its own for each run, unless `BETTERLETTER_HOME` names the one to use. `BETTERLETTER_DEMO_SETTINGS` holds the settings
/// it starts with, as the JSON of `settings.json`.
#[cfg(feature = "demo")]
pub fn home() -> Option<std::path::PathBuf> {
    if std::env::var_os("BETTERLETTER_HOME").is_some() {
        return None;
    }
    let home = std::env::temp_dir().join(format!("betterletter-demo-{}", std::process::id()));
    if let Some(settings) = std::env::var_os("BETTERLETTER_DEMO_SETTINGS") {
        let written = std::fs::create_dir_all(&home).and_then(|()| std::fs::write(home.join("settings.json"), settings.as_encoded_bytes()));
        written.unwrap_or_else(|error| eprintln!("betterletter: {error}"));
    }
    Some(home)
}

/// A sample message; the builder fills in what mail has around its text.
struct Mail<'a> {
    from: &'a str,
    to: &'a str,
    subject: &'a str,
    /// Minutes before now.
    ago: i64,
    id: &'a str,
    /// The message it answers.
    re: &'a str,
    text: &'a str,
    html: &'a str,
    files: &'a [(&'a str, &'a str, &'a [u8])],
    extra: &'a str,
}

const PLAIN: Mail<'static> = Mail { from: "", to: "", subject: "", ago: 0, id: "", re: "", text: "", html: "", files: &[], extra: "" };

fn word(text: &str) -> String {
    if text.is_ascii() { text.to_string() } else { format!("=?utf-8?B?{}?=", BASE64.encode(text)) }
}

/// `Name <address>` with the name encoded for a header.
fn person(text: &str) -> String {
    match text.split_once(" <") {
        Some((name, address)) => format!("{} <{address}", word(name)),
        None => text.to_string(),
    }
}

fn part(mime: &str, more: &str, bytes: &[u8]) -> String {
    let lines: Vec<String> = BASE64.encode(bytes).as_bytes().chunks(76).map(|line| String::from_utf8_lossy(line).into_owned()).collect();
    format!("Content-Type: {mime}\r\nContent-Transfer-Encoding: base64\r\n{more}\r\n{}\r\n", lines.join("\r\n"))
}

impl Mail<'_> {
    fn date(&self) -> i64 {
        betterletter_core::oauth::now() - self.ago * 60
    }

    fn raw(&self) -> Vec<u8> {
        let zone = jiff::tz::TimeZone::system();
        let date = jiff::Timestamp::from_second(self.date()).unwrap_or_default().to_zoned_datetime(zone).strftime("%a, %d %b %Y %H:%M:%S %z").to_string();
        let to = self.to.split(", ").map(person).collect::<Vec<_>>().join(", ");
        let re = if self.re.is_empty() { String::new() } else { format!("In-Reply-To: <{0}@example.com>\r\nReferences: <{0}@example.com>\r\n", self.re) };
        let head =
            format!("From: {}\r\nTo: {to}\r\nSubject: {}\r\nDate: {date}\r\nMessage-ID: <{}@example.com>\r\n{re}{}MIME-Version: 1.0\r\n", person(self.from), word(self.subject), self.id, self.extra);
        let html = if self.html.is_empty() { marks::rich(&marks::typed(self.text)) } else { self.html.to_string() };
        let body = format!(
            "Content-Type: multipart/alternative; boundary=alt\r\n\r\n--alt\r\n{}--alt\r\n{}--alt--\r\n",
            part("text/plain; charset=utf-8", "", marks::bare(&marks::typed(self.text)).as_bytes()),
            part("text/html; charset=utf-8", "", html.as_bytes())
        );
        if self.files.is_empty() {
            return format!("{head}{body}").into_bytes();
        }
        let files: String = self
            .files
            .iter()
            .map(|(name, mime, bytes)| {
                // A picture the text shows is named `cid:`.
                let more = match name.strip_prefix("cid:") {
                    Some(name) => format!("Content-ID: <{name}>\r\nContent-Disposition: inline; filename=\"{name}\"\r\n"),
                    None => format!("Content-Disposition: attachment; filename=\"{}\"\r\n", word(name)),
                };
                format!("--mix\r\n{}", part(mime, &more, bytes))
            })
            .collect();
        format!("{head}Content-Type: multipart/related; boundary=mix\r\n\r\n--mix\r\n{body}{files}--mix--\r\n")
            .replace("multipart/related", if self.files.iter().any(|(name, ..)| name.starts_with("cid:")) { "multipart/related" } else { "multipart/mixed" })
            .into_bytes()
    }
}

const LAKE: &[u8] = include_bytes!("../assets/demo/lake.png");
const PLAN: &[u8] = include_bytes!("../assets/demo/plan.png");
/// The smallest PDF with a page.
const PDF: &[u8] = b"%PDF-1.4\n1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj\n2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1>>endobj\n3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 595 842]>>endobj\ntrailer<</Root 1 0 R>>\n%%EOF\n";

const NEWSLETTER: &str = r##"<html><head><style>.x{color:#111}</style></head><body bgcolor="#f2f2f2">
<div style="display:none;max-height:0;overflow:hidden">Cisza w dolinach, śnieg powyżej 1200 m i trzy trasy na krótki dzień.</div>
<table width="100%" cellpadding="0" cellspacing="0"><tr><td align="center">
<table width="600" cellpadding="0" cellspacing="0" style="background:#fff"><tr><td style="padding:24px">
<img src="https://pictures.example.net/logo.png" width="120" alt="Szlak"><br>
<h1 style="font-size:26px">Trzy zimowe trasy na krótki dzień</h1>
<p>Zmierzch przychodzi przed szesnastą, więc wybraliśmy pętle, które da się zamknąć w pięć godzin. Wszystkie zaczynają się przy stacji kolejowej.</p>
<img src="https://pictures.example.net/valley.jpg" width="552" alt="Dolina o świcie">
<h2>1. Pętla przez Trzy Kopce</h2>
<p>14 km, 620 m podejścia. Najładniejszy odcinek prowadzi grzbietem, <b>rano bywa oblodzony</b>.</p>
<h2>2. Dookoła jeziora</h2>
<p>Płaska i dostępna z wózkiem. Po drodze dwie kawiarnie.</p>
<ul><li>początek: przystanek Zapora,</li><li>długość: 11 km,</li><li>pies: na smyczy.</li></ul>
<p><a href="https://szlak.example.net/trasy">Zobacz mapy wszystkich tras</a></p>
<table width="100%"><tr><th>Dzień</th><th>Wschód</th><th>Zachód</th></tr><tr><td>29 grudnia</td><td>7:44</td><td>15:31</td></tr><tr><td>31 grudnia</td><td>7:44</td><td>15:33</td></tr></table>
<p style="font-size:11px;color:#888">Dostajesz ten list, bo zapisałaś się na szlak.example.net. <a href="https://szlak.example.net/wypisz">Wypisz się</a></p>
<img src="https://pictures.example.net/open.gif?u=1" width="1" height="1">
</td></tr></table></td></tr></table></body></html>"##;

const PARCEL: &str = r##"<html><body><table width="100%"><tr><td align="center"><table width="560"><tr><td>
<h2>Paczka czeka w automacie</h2>
<p>Numer przesyłki: <b>RR 473 124 829 PL</b><br>Automat: ul. Lipowa 14, Kraków</p>
<table border="1"><tr><td>Kod odbioru</td><td><b>482 913</b></td></tr><tr><td>Odbierz do</td><td>30 grudnia, 18:20</td></tr></table>
<p><a href="https://paczki.example.org/6810">Śledź przesyłkę</a></p>
</td></tr></table></td></tr></table></body></html>"##;

const ANNA_ICLOUD: &str = "anna.nowak@example.com";
const ANNA_OUTLOOK: &str = "anna.nowak@example.org";
const ANNA_GMAIL: &str = "anna.nowak.dev@example.net";
const ANNA: &str = "anna@nowak.example";

fn put(server: &Fake, folder: &str, flags: &[&str], mail: Mail) {
    let (date, raw) = (mail.date(), mail.raw());
    server.state().deliver(folder, flags, date, raw);
}

/// Who has a certificate for signed and encrypted mail.
struct Certs {
    ring: Arc<Ring>,
    /// Anna's, for work and for her own domain.
    work: Cert,
    own: Cert,
    /// One of hers whose key was on a computer she no longer has.
    lost: Cert,
    office: Cert,
    ewa: Cert,
    piotr: Cert,
    /// One nobody vouches for.
    helena: Cert,
    /// One that had run out.
    domains: Cert,
}

impl Certs {
    fn new() -> Certs {
        let (ring, now) = (Ring::new(), betterletter_core::oauth::now());
        let year = 365 * 86_400;
        let make =
            |name: &str, email: &str, from: i64, vouched: bool, own: bool| ring.make(&Wish { name, email, kind: Kind::Curve(Curve::P256), usage: None, span: (from, from + 2 * year), vouched, own });
        Certs {
            work: make("Anna Nowak", ANNA_OUTLOOK, now - year, true, true),
            own: make("Anna Nowak", ANNA, now - year, true, true),
            lost: make("Anna Nowak", ANNA_GMAIL, now - year, true, false),
            office: make("Dział kadr", "kadry@example.org", now - year, true, false),
            ewa: make("Ewa Lis", "ewa.lis@example.org", now - year, true, false),
            piotr: make("Piotr Wrona", "piotr.wrona@example.org", now - year, true, false),
            helena: make("Helena Maj", "helena@pracowniamaj.example", now - year, false, false),
            domains: make("Rejestr Domen", "kontakt@domeny.example", now - 3 * year, true, false),
            ring: Arc::new(ring),
        }
    }

    fn signed(&self, by: &Cert, mail: &Mail, raw: &[u8]) -> Vec<u8> {
        smime::sign(&smime::entity(raw), by, &[], None, mail.date(), &*self.ring).map_or_else(|_| raw.to_vec(), |words| smime::dressed(raw, &words))
    }

    fn encrypted(&self, readers: &[&Cert], raw: &[u8]) -> Vec<u8> {
        smime::encrypt(&smime::entity(raw), &readers.iter().copied().cloned().collect::<Vec<_>>()).map_or_else(|_| raw.to_vec(), |words| smime::dressed(raw, &words))
    }
}

fn put_raw(server: &Fake, folder: &str, flags: &[&str], mail: &Mail, raw: Vec<u8>) {
    server.state().deliver(folder, flags, mail.date(), raw);
}

/// A calendar file with one event, which begins `days` from now at `hour` and lasts an hour.
fn calendar(method: &str, uid: &str, title: &str, days: i64, hour: i8, more: &str) -> String {
    use jiff::ToSpan as _;
    let now = jiff::ZonedDateTime::now();
    let day = now.date().saturating_add(days.days());
    let at = |hour: i8| day.at(hour, 0, 0, 0).to_zoned_datetime(now.time_zone().clone()).map(|at| at.timestamp().strftime("%Y%m%dT%H%M%SZ").to_string()).unwrap_or_default();
    format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//demo//EN\r\nMETHOD:{method}\r\nBEGIN:VEVENT\r\nUID:{uid}\r\nSEQUENCE:0\r\nDTSTAMP:20261201T080000Z\r\nDTSTART:{}\r\nDTEND:{}\r\nSUMMARY:{title}\r\n{more}END:VEVENT\r\nEND:VCALENDAR\r\n",
        at(hour),
        at(hour + 1),
    )
}

const HOUR: i64 = 60;
const DAY: i64 = 24 * HOUR;
const SEEN: &[&str] = &["\\Seen"];
const UNREAD: &[&str] = &[];
const STARRED: &[&str] = &["\\Seen", "\\Flagged"];

fn icloud(server: &Fake, _: &Certs) {
    let own = "Anna Nowak <anna.nowak@example.com>";
    put(
        server,
        "INBOX",
        SEEN,
        Mail {
            from: "Marta Zielińska <marta@zielinska.example>",
            to: own,
            subject: "Wigilia u nas?",
            ago: 9 * DAY,
            id: "wig1",
            text: "Hej!\n\nZrobimy w tym roku wigilię u nas? Mamy w końcu duży stół :)\n\nMarta",
            ..PLAIN
        },
    );
    put(
        server,
        "Sent",
        SEEN,
        Mail {
            from: own,
            to: "Marta Zielińska <marta@zielinska.example>",
            subject: "Re: Wigilia u nas?",
            ago: 9 * DAY - 40,
            id: "wig2",
            re: "wig1",
            text: "Świetny pomysł! Przywiozę barszcz i uszka, a Tomek obiecał makowiec.\n\nAnna\n\n> Zrobimy w tym roku wigilię u nas? Mamy w końcu duży stół :)",
            ..PLAIN
        },
    );
    put(
        server,
        "INBOX",
        UNREAD,
        Mail {
            from: "Marta Zielińska <marta@zielinska.example>",
            to: own,
            subject: "Re: Wigilia u nas?",
            ago: 3 * HOUR + 12,
            id: "wig3",
            re: "wig2",
            text: "Było cudownie, dziękujemy! Wysyłam zdjęcie z wieczornego spaceru nad jeziorem.\n\nPowtórzymy na Sylwestra? Zaczynamy o **19:00**, weźcie ciepłe buty.\n\nUściski\nMarta",
            files: &[("jezioro.png", "image/png", LAKE)],
            ..PLAIN
        },
    );
    put(
        server,
        "INBOX",
        SEEN,
        Mail {
            from: "Szlak <list@szlak.example.net>",
            to: own,
            subject: "Trzy zimowe trasy na krótki dzień",
            ago: 26 * HOUR,
            id: "szlak",
            text: "Trzy zimowe trasy na krótki dzień",
            html: NEWSLETTER,
            extra: "List-Unsubscribe: <https://szlak.example.net/wypisz?u=1>\r\nList-Unsubscribe-Post: List-Unsubscribe=One-Click\r\n",
            ..PLAIN
        },
    );
    put(
        server,
        "INBOX",
        UNREAD,
        Mail {
            from: "Paczki <nadawca@paczki.example.org>",
            to: own,
            subject: "Twoja paczka czeka na odbiór",
            ago: 5 * HOUR + 4,
            id: "paczka",
            text: "Paczka czeka w automacie. Kod odbioru: 482 913",
            html: PARCEL,
            ..PLAIN
        },
    );
    put(
        server,
        "INBOX",
        SEEN,
        Mail {
            from: "Biblioteka Miejska <powiadomienia@biblioteka.example>",
            to: own,
            subject: "Zbliża się termin zwrotu",
            ago: 3 * DAY + 2 * HOUR,
            id: "bib",
            text: "Dzień dobry,\n\nprzypominamy o zwrocie książki „Cząstki wędrowne” do 4 stycznia. Możesz ją przedłużyć raz o 14 dni.\n\nBiblioteka Miejska",
            ..PLAIN
        },
    );
    put(
        server,
        "Junk",
        UNREAD,
        Mail { from: "Wygrana <kontakt@nagrody.example>", to: own, subject: "Gratulacje, odbierz nagrodę!!!", ago: 30 * HOUR, id: "spam", text: "Kliknij, aby odebrać nagrodę.", ..PLAIN },
    );
}

fn outlook(server: &Fake, certs: &Certs) {
    let own = "Anna Nowak <anna.nowak@example.org>";
    put(
        server,
        "INBOX",
        SEEN,
        Mail {
            from: "Piotr Wrona <piotr.wrona@example.org>",
            to: "Anna Nowak <anna.nowak@example.org>, Ewa Lis <ewa.lis@example.org>",
            subject: "Plan biura na nowy rok",
            ago: 2 * DAY + 90,
            id: "plan1",
            text: "Cześć,\n\nw załączniku pierwszy szkic nowego układu. Sala przy oknie zostaje wspólna, a cicha strefa przechodzi na tył.\n\n1. Do piątku zbieram uwagi.\n2. W poniedziałek zamawiamy ściany.\n\nPiotr",
            files: &[("plan-biura.png", "image/png", PLAN), ("wycena.pdf", "application/pdf", PDF)],
            ..PLAIN
        },
    );
    put(
        server,
        "INBOX",
        SEEN,
        Mail {
            from: "Ewa Lis <ewa.lis@example.org>",
            to: "Piotr Wrona <piotr.wrona@example.org>, Anna Nowak <anna.nowak@example.org>",
            subject: "Re: Plan biura na nowy rok",
            ago: 2 * DAY,
            id: "plan2",
            re: "plan1",
            text: "Wygląda dobrze. Czy drzwi do cichej strefy mogą się otwierać do środka? Teraz blokują przejście.\n\nEwa\n\n> w załączniku pierwszy szkic nowego układu.",
            ..PLAIN
        },
    );
    put(
        server,
        "INBOX",
        UNREAD,
        Mail {
            from: "Piotr Wrona <piotr.wrona@example.org>",
            to: "Ewa Lis <ewa.lis@example.org>, Anna Nowak <anna.nowak@example.org>",
            subject: "Re: Plan biura na nowy rok",
            ago: 47,
            id: "plan3",
            re: "plan2",
            text: "Tak, poprawione. Aniu, potwierdzisz dziś liczbę biurek? Architekt czeka z rysunkami do 16:00.\n\nPiotr\n\n> Czy drzwi do cichej strefy mogą się otwierać do środka?",
            ..PLAIN
        },
    );
    let holiday = Mail {
        from: "Kadry <kadry@example.org>",
        to: own,
        subject: "Urlop: wniosek przyjęty",
        ago: 4 * DAY,
        id: "urlop",
        text: "Dzień dobry,\n\nwniosek o urlop w dniach 2–5 stycznia został przyjęty. Pozostało dni: 7.\n\nKadry",
        ..PLAIN
    };
    put_raw(server, "INBOX", STARRED, &holiday, certs.signed(&certs.office, &holiday, &holiday.raw()));
    // The words were changed on the way, and the signature is still that of the first ones.
    let account = |text| Mail { from: "Kadry <kadry@example.org>", to: own, subject: "Zmiana numeru konta do wypłat", ago: 6 * DAY, id: "konto", text, ..PLAIN };
    let (said, changed) = (
        account("Dzień dobry,\n\nnumer Twojego konta do wypłat pozostaje bez zmian.\n\nKadry"),
        account("Dzień dobry,\n\nabyśmy mogli wypłacić pensję, prześlij jeszcze dziś nowy numer konta.\n\nKadry"),
    );
    let signed = certs.signed(&certs.office, &said, &said.raw());
    let (first, second) = (smime::entity(&said.raw()), smime::entity(&changed.raw()));
    let at = signed.windows(first.len()).position(|words| words == first).unwrap_or_default();
    put_raw(server, "INBOX", SEEN, &changed, [&signed[..at], &second, &signed[at + first.len()..]].concat());
    let budget = Mail {
        from: "Ewa Lis <ewa.lis@example.org>",
        to: "Anna Nowak <anna.nowak@example.org>, Piotr Wrona <piotr.wrona@example.org>",
        subject: "Budżet na meble",
        ago: 35 * HOUR,
        id: "budzet1",
        text: "Cześć,\n\nzarząd zgodził się na **38 000 zł**. Szczegóły w załączniku, proszę nie przesyłać ich dalej przed ogłoszeniem w styczniu.\n\nEwa",
        files: &[("Budżet 2027.pdf", "application/pdf", PDF)],
        ..PLAIN
    };
    put_raw(server, "INBOX", SEEN, &budget, certs.encrypted(&[&certs.ewa, &certs.work, &certs.piotr], &certs.signed(&certs.ewa, &budget, &budget.raw())));
    // Nobody but the readers gets to see what this one is about: its subject is inside, and the one outside says nothing.
    let hidden = Mail {
        from: "Piotr Wrona <piotr.wrona@example.org>",
        to: "Ewa Lis <ewa.lis@example.org>, Anna Nowak <anna.nowak@example.org>",
        subject: "Re: Budżet na meble",
        ago: 34 * HOUR,
        id: "budzet2",
        re: "budzet1",
        text: "Starczy na biurka i krzesła, a lampy przeniesiemy ze starego biura.\n\nPiotr",
        ..PLAIN
    };
    let raw = hidden.raw();
    let words = [format!("Subject: {}\r\n", word(hidden.subject)).as_bytes(), &smime::entity(&raw)].concat();
    let shown = Mail { subject: "[...]", ..hidden };
    let sealed = smime::encrypt(&words, &[certs.piotr.clone(), certs.work.clone(), certs.ewa.clone()]).map_or(raw, |words| smime::dressed(&shown.raw(), &words));
    put_raw(server, "INBOX", SEEN, &shown, sealed);
    put(
        server,
        "INBOX",
        SEEN,
        Mail {
            from: "Oliver Grant <oliver.grant@example.com>",
            to: own,
            subject: "Notes from Thursday",
            ago: 5 * DAY + 3 * HOUR,
            id: "notes",
            text: "Hi Anna,\n\nthanks for the walkthrough. A few things I wrote down:\n\n- the export needs a progress bar,\n- French dates are wrong on the summary page,\n- everyone loved the new search.\n\nShall we talk again on January 7?\n\nOliver",
            ..PLAIN
        },
    );
    let guests = "ORGANIZER;CN=Ewa Lis:mailto:ewa.lis@example.org\r\nATTENDEE;CN=Ewa Lis;PARTSTAT=ACCEPTED:mailto:ewa.lis@example.org\r\nATTENDEE;CN=Piotr Wrona;PARTSTAT=ACCEPTED:mailto:piotr.wrona@example.org\r\nATTENDEE;CN=Anna Nowak;PARTSTAT=NEEDS-ACTION;RSVP=TRUE:mailto:anna.nowak@example.org\r\nATTENDEE;CN=Oliver Grant;ROLE=OPT-PARTICIPANT;PARTSTAT=DECLINED:mailto:oliver.grant@example.com\r\nATTENDEE;CN=Kadry;ROLE=OPT-PARTICIPANT;PARTSTAT=TENTATIVE:mailto:kadry@example.org\r\nLOCATION:Sala przy oknie\r\nDESCRIPTION:Obejrzymy rysunki i wybierzemy ściany.\\nSpotkanie: https://meet.example.org/plan-biura\r\nX-GOOGLE-CONFERENCE:https://meet.example.org/plan-biura\r\n";
    let invitation = calendar("REQUEST", "plan-biura@example.org", "Przegląd planu biura", 8, 10, guests);
    put(
        server,
        "INBOX",
        SEEN,
        Mail {
            from: "Ewa Lis <ewa.lis@example.org>",
            to: own,
            subject: "Zaproszenie: Przegląd planu biura",
            ago: 33 * HOUR,
            id: "zapr",
            text: "Cześć,\n\nobejrzyjmy razem rysunki od architekta, zanim zamówimy ściany. Kto nie może przyjść, dołączy z daleka.\n\nEwa",
            files: &[("invite.ics", "text/calendar; charset=utf-8; method=REQUEST", invitation.as_bytes())],
            ..PLAIN
        },
    );
    put(
        server,
        "Drafts",
        &["\\Seen", "\\Draft"],
        Mail {
            from: own,
            to: "Oliver Grant <oliver.grant@example.com>",
            subject: "Re: Notes from Thursday",
            ago: 4 * DAY,
            id: "notes-draft",
            re: "notes",
            text: "Hi Oliver,\n\nJanuary 7 works. I will bring the new dates page and",
            ..PLAIN
        },
    );
}

fn gmail(server: &Fake, certs: &Certs) {
    let own = "Anna Nowak <anna.nowak.dev@example.net>";
    {
        let mut state = server.state();
        state.add_folder("Projekty", "");
        state.add_folder("Projekty/Latarnia", "");
        state.add_folder("Rachunki", "");
    }
    put(
        server,
        "INBOX",
        UNREAD,
        Mail {
            from: "Code Review <reviews@code.example.net>",
            to: own,
            subject: "[latarnia] Sync keeps the scroll position (#214)",
            ago: 95,
            id: "pr214",
            text: "Kenji Watanabe approved your change.\n\n> The anchor survives a reload now, even when new rows arrive above it.\n\nTwo checks passed. You can merge it: https://code.example.net/latarnia/pull/214",
            ..PLAIN
        },
    );
    put(
        server,
        "INBOX",
        SEEN,
        Mail {
            from: "Kenji Watanabe <kenji@example.net>",
            to: own,
            subject: "Latarnia 0.9: what is left",
            ago: 31 * HOUR,
            id: "lat",
            text: "Hello!\n\nThe list is short now:\n\n- [x] offline queue\n- [ ] release notes\n- [ ] icons for the dark theme\n\n`cargo test` is green on all three systems. I would like to tag it on Friday, is that fine with you?\n\nKenji",
            ..PLAIN
        },
    );
    let keys = Mail { from: "Kenji Watanabe <kenji@example.net>", to: own, subject: "Signing keys for the release", ago: 9 * DAY, id: "keys", text: "The new keys are in the safe.", ..PLAIN };
    put_raw(server, "INBOX", SEEN, &keys, certs.encrypted(&[&certs.lost], &keys.raw()));
    let cancelled = calendar(
        "CANCEL",
        "latarnia-weekly@example.net",
        "Latarnia: weekly call",
        3,
        16,
        "STATUS:CANCELLED\r\nORGANIZER;CN=Kenji Watanabe:mailto:kenji@example.net\r\nATTENDEE;CN=Anna Nowak:mailto:anna.nowak.dev@example.net\r\n",
    );
    put(
        server,
        "INBOX",
        SEEN,
        Mail {
            from: "Kenji Watanabe <kenji@example.net>",
            to: own,
            subject: "Cancelled: Latarnia: weekly call",
            ago: 7 * DAY,
            id: "weekly",
            text: "Happy New Year! We talk again in the second week of January.",
            files: &[("cancel.ics", "text/calendar; charset=utf-8; method=CANCEL", cancelled.as_bytes())],
            ..PLAIN
        },
    );
    put(
        server,
        "INBOX",
        SEEN,
        Mail {
            from: "Chmura <faktury@chmura.example.net>",
            to: own,
            subject: "Faktura 12/2026",
            ago: 6 * DAY,
            id: "fakt",
            text: "Dzień dobry,\n\nw załączniku faktura za grudzień: 42,90 zł. Kwotę pobierzemy z karty 3 stycznia.\n\nChmura",
            files: &[("Faktura 12-2026.pdf", "application/pdf", PDF)],
            ..PLAIN
        },
    );
    put(
        server,
        "Projekty/Latarnia",
        SEEN,
        Mail {
            from: "Kenji Watanabe <kenji@example.net>",
            to: own,
            subject: "Icon sketches",
            ago: 12 * DAY,
            id: "icons",
            text: "Three directions for the icon. I like the second one most.",
            files: &[("sketch.png", "image/png", LAKE)],
            ..PLAIN
        },
    );
    put(
        server,
        "Rachunki",
        SEEN,
        Mail {
            from: "Chmura <faktury@chmura.example.net>",
            to: own,
            subject: "Faktura 11/2026",
            ago: 36 * DAY,
            id: "fakt11",
            text: "W załączniku faktura za listopad: 42,90 zł.",
            files: &[("Faktura 11-2026.pdf", "application/pdf", PDF)],
            ..PLAIN
        },
    );
}

fn custom(server: &Fake, certs: &Certs) {
    let own = "Anna Nowak <anna@nowak.example>";
    server.state().add_folder("Archive", "\\Archive");
    server.state().add_folder("Klienci", "");
    put(
        server,
        "INBOX",
        UNREAD,
        Mail {
            from: "Helena Maj <helena@pracowniamaj.example>",
            to: own,
            subject: "Strona pracowni: teksty",
            ago: 18,
            id: "maj",
            text: "Dzień dobry Pani Anno,\n\nprzesyłam teksty na stronę. Najważniejsza jest podstrona o renowacji mebli, resztę można dodać później.\n\nCzy moglibyśmy zobaczyć pierwszą wersję przed 10 stycznia? Najłatwiej złapać mnie w poniedziałek o 9:00.\n\nPozdrawiam\nHelena Maj\nPracownia Maj\nul. Lipowa 14, 31-014 Kraków\ntel. +48 601 234 567",
            ..PLAIN
        },
    );
    put(
        server,
        "INBOX",
        SEEN,
        Mail {
            from: "Bartek Sowa <bartek@sowa.example>",
            to: own,
            subject: "Kawa w tym tygodniu?",
            ago: 28 * HOUR,
            id: "kawa",
            text: "Hej, będę w Krakowie w środę i czwartek. Masz godzinę na kawę?",
            ..PLAIN
        },
    );
    put(
        server,
        "Sent",
        SEEN,
        Mail {
            from: own,
            to: "Bartek Sowa <bartek@sowa.example>",
            subject: "Re: Kawa w tym tygodniu?",
            ago: 27 * HOUR,
            id: "kawa2",
            re: "kawa",
            text: "Środa o 17:00 przy Plantach?\n\nAnna",
            ..PLAIN
        },
    );
    put(
        server,
        "INBOX",
        SEEN,
        Mail { from: "Bartek Sowa <bartek@sowa.example>", to: own, subject: "Re: Kawa w tym tygodniu?", ago: 26 * HOUR + 20, id: "kawa3", re: "kawa2", text: "Idealnie, do zobaczenia!", ..PLAIN },
    );
    let answer = calendar(
        "REPLY",
        "warsztaty@nowak.example",
        "Warsztaty z typografii",
        21,
        17,
        "ORGANIZER;CN=Anna Nowak:mailto:anna@nowak.example\r\nATTENDEE;CN=Bartek Sowa;PARTSTAT=TENTATIVE:mailto:bartek@sowa.example\r\nCOMMENT:Potwierdzę w poniedziałek.\r\n",
    );
    put(
        server,
        "INBOX",
        SEEN,
        Mail {
            from: "Bartek Sowa <bartek@sowa.example>",
            to: own,
            subject: "Może: Warsztaty z typografii",
            ago: 5 * DAY,
            id: "warsztaty",
            text: "Bartek Sowa może przyjdzie na „Warsztaty z typografii”.",
            files: &[("invite.ics", "text/calendar; charset=utf-8; method=REPLY", answer.as_bytes())],
            ..PLAIN
        },
    );
    let domain = Mail {
        from: "Rejestr Domen <kontakt@domeny.example>",
        to: own,
        subject: "Domena nowak.example przedłużona do 2028",
        ago: 8 * DAY,
        id: "dom",
        text: "Dzień dobry,\n\ndomena nowak.example jest opłacona do 14 stycznia 2028. Nic więcej nie trzeba robić.",
        ..PLAIN
    };
    put_raw(server, "INBOX", STARRED, &domain, certs.signed(&certs.domains, &domain, &domain.raw()));
    let offer = Mail {
        from: own,
        to: "Helena Maj <helena@pracowniamaj.example>",
        subject: "Oferta: strona pracowni",
        ago: 11 * DAY,
        id: "oferta",
        text: "Dzień dobry Pani Heleno,\n\nza całość proponuję 6 400 zł, z czego połowę przed rozpoczęciem prac.",
        ..PLAIN
    };
    put_raw(server, "Drafts", &["\\Seen", "\\Draft"], &offer, certs.encrypted(&[&certs.own], &offer.raw()));
    put(
        server,
        "INBOX",
        SEEN,
        Mail {
            from: "Linie Północ <bilety@polnoc.example>",
            to: own,
            subject: "Bilet: Kraków – Gdańsk",
            ago: 10 * DAY,
            id: "lot",
            text: "Dzień dobry,\n\npotwierdzamy rezerwację. Lot LO 3905 z Krakowa do Gdańska odlatuje 22 stycznia o 7:15.\n\nOdprawa na lotnisku kończy się 40 minut przed odlotem.",
            ..PLAIN
        },
    );
    put(
        server,
        "Archive",
        SEEN,
        Mail {
            from: "Helena Maj <helena@pracowniamaj.example>",
            to: own,
            subject: "Zapytanie o stronę",
            ago: 20 * DAY,
            id: "zap",
            text: "Dzień dobry, szukam kogoś, kto odświeży stronę naszej pracowni.",
            ..PLAIN
        },
    );
    let contract = Mail {
        from: "Helena Maj <helena@pracowniamaj.example>",
        to: own,
        subject: "Umowa",
        ago: 15 * DAY,
        id: "umowa",
        text: "Podpisana umowa w załączniku.",
        files: &[("umowa.pdf", "application/pdf", PDF)],
        ..PLAIN
    };
    put_raw(server, "Klienci", SEEN, &contract, certs.signed(&certs.helena, &contract, &contract.raw()));
}

/// What goes wrong with the servers, to see the app deal with it. The file `BETTERLETTER_DEMO_TROUBLE` names has a line for each
/// thing, `1 down`, `2 password`, `3 refuse somebody@example.org` or `4 broken UID FETCH`, and is read over and over.
#[cfg(feature = "demo")]
fn trouble(servers: Vec<Arc<Fake>>) {
    let Some(file) = std::env::var_os("BETTERLETTER_DEMO_TROUBLE") else { return };
    std::thread::spawn(move || {
        let mut known = String::new();
        loop {
            std::thread::sleep(Duration::from_millis(300));
            let lines = std::fs::read_to_string(&file).unwrap_or_default();
            if lines == known {
                continue;
            }
            for (at, server) in servers.iter().enumerate() {
                let own = lines.lines().filter_map(|line| line.split_once(' ')).filter(|(number, _)| number.parse() == Ok(at + 1)).map(|(_, rest)| rest.split_once(' ').unwrap_or((rest, "")));
                let own: Vec<(&str, &str)> = own.collect();
                let all = |what: &str| own.iter().filter(|(kind, _)| *kind == what).map(|(_, rest)| rest.to_string()).collect::<Vec<_>>();
                let mut state = server.state();
                state.password = if all("password").is_empty() { "demo" } else { "another" }.into();
                (state.refused, state.broken) = (all("refuse"), all("broken"));
                drop(state);
                server.cut(!all("down").is_empty());
            }
            known = lines;
        }
    });
}

/// An engine over the sample accounts.
#[cfg(feature = "demo")]
pub fn engine(home: &Path, settings: &Settings) -> betterletter_core::Result<(Engine, async_channel::Receiver<Event>)> {
    let (engine, news, servers) = start(home, settings)?;
    trouble(servers);
    Ok((engine, news))
}

/// The same with the servers in hand, one for each account. They are added once; a home that is used again keeps them.
pub fn start(home: &Path, settings: &Settings) -> betterletter_core::Result<(Engine, async_channel::Receiver<Event>, Vec<Arc<Fake>>)> {
    type Fill = fn(&Fake, &Certs);
    let accounts: [(&str, &str, Provider, Fill); 4] = [
        (ANNA_ICLOUD, "iCloud", Provider::ICloud, icloud),
        (ANNA_OUTLOOK, "Outlook", Provider::Microsoft, outlook),
        (ANNA_GMAIL, "Gmail", Provider::Google, gmail),
        (ANNA, "nowak.example", Provider::Other, custom),
    ];
    let certs = Certs::new();
    let (engine, news) = Engine::open(home, Arc::new(secrets::Memory::default()), certs.ring.clone(), settings.apps(), settings.options())?;
    let number = |name: &str| std::env::var(name).ok().and_then(|number| number.parse::<u64>().ok());
    let count = number("BETTERLETTER_DEMO_ACCOUNTS").map_or(accounts.len(), |count| count as usize);
    // Milliseconds the servers take to answer anything, to see the app wait.
    let slow = Duration::from_millis(number("BETTERLETTER_DEMO_SLOW").unwrap_or(0));
    let mut servers = Vec::new();
    for (email, label, provider, fill) in accounts.into_iter().take(count) {
        let server = Arc::new(Fake::start(email, "demo", EVERYTHING, (0, 0)).map_err(betterletter_core::Error::from)?);
        servers.push(server.clone());
        fill(&server, &certs);
        // A question nobody answered: the app brings it back when it has run for ten minutes.
        if email == ANNA && std::env::var_os("BETTERLETTER_DEMO_QUESTION").is_some() {
            let question = Mail {
                from: "Anna Nowak <anna@nowak.example>",
                to: "Zakład Stolarski <biuro@stolarz.example>",
                subject: "Regał do pracowni",
                ago: 4 * DAY,
                id: "regal",
                text: "Dzień dobry,\n\nczy mogą Państwo wycenić regał 240 × 210 cm z litego dębu?\n\nAnna Nowak",
                ..PLAIN
            };
            put(&server, "Sent", SEEN, question);
        }
        server.state().slow = slow;
        let (imap, smtp) = server.servers();
        let signature = if email == ANNA { "Anna Nowak\nnowak.example" } else { "Anna" };
        engine.add_account(
            &Account {
                email: email.into(),
                name: "Anna Nowak".into(),
                label: label.into(),
                provider,
                imap,
                smtp,
                signatures: vec![Signature { name: "Anna".into(), text: signature.into() }],
                ..Account::default()
            },
            &Kept::Password("demo".into()),
        )?;
        if email == ANNA && std::env::var_os("BETTERLETTER_DEMO_LIVE").is_some() {
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_secs(12));
                put(
                    &server,
                    "INBOX",
                    UNREAD,
                    Mail {
                        from: "Helena Maj <helena@pracowniamaj.example>",
                        to: "Anna Nowak <anna@nowak.example>",
                        subject: "Re: Strona pracowni: teksty",
                        id: "maj2",
                        re: "maj",
                        text: "Jeszcze jedno: zdjęcia przyślę jutro rano.\n\nHelena Maj",
                        ..PLAIN
                    },
                );
            });
        }
    }
    Ok((engine, news, servers))
}

/// The address book of the demo. `BETTERLETTER_DEMO_CONTACTS` says how the system stands to it: `open` (nobody has turned it
/// on yet), `closed` or `none`.
pub mod contacts {
    use betterletter_core::Address;

    use super::LAKE;
    use crate::contacts::{Access, Book, Group, Person, picture};

    pub struct Listener;

    pub fn access() -> Access {
        match std::env::var("BETTERLETTER_DEMO_CONTACTS").as_deref() {
            Ok("closed") => Access::Closed,
            Ok("none") => Access::None,
            _ => Access::Open,
        }
    }

    pub fn read() -> Book {
        if access() != Access::Open {
            return Book::default();
        }
        let person = |name: &str, emails: &[&str], bytes: Option<&[u8]>| Person {
            name: name.into(),
            emails: emails.iter().map(ToString::to_string).collect(),
            picture: bytes.and_then(|bytes| picture(bytes.to_vec())),
        };
        let member = |name: &str, email: &str| Address::new(name, email);
        Book {
            people: vec![
                person("Marta Zielińska", &["marta@zielinska.example"], Some(LAKE)),
                person("Bartek Sowa", &["bartek@sowa.example", "b.sowa@example.org"], None),
                person("Teresa Nowak", &["teresa.nowak@example.net"], None),
                person("Przychodnia Lipowa", &["rejestracja@lipowa.example"], None),
            ],
            groups: vec![
                Group { name: "Rodzina".into(), people: vec![member("Teresa Nowak", "teresa.nowak@example.net"), member("Marta Zielińska", "marta@zielinska.example")] },
                Group {
                    name: "Zespół Latarni".into(),
                    people: vec![member("Piotr Wrona", "piotr.wrona@example.org"), member("Ewa Lis", "ewa.lis@example.org"), member("Kenji Watanabe", "kenji@example.net")],
                },
            ],
        }
    }

    pub fn listen(_: async_channel::Sender<()>) -> Option<Listener> {
        None
    }
}
