//! Sorts mail the way an inbox with categories shows it: letters from people first, then purchases, news and offers.
//! Everything is decided from the headers, on this computer.

use serde::{Deserialize, Serialize};

use crate::mime::Headers;
use crate::store::fold;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Category {
    /// From people, and what cannot wait.
    #[default]
    Primary,
    /// Orders, receipts, parcels, tickets.
    Transactions,
    /// Newsletters, notices, social networks.
    Updates,
    /// Sales and offers.
    Promotions,
}

impl Category {
    pub const ALL: [Category; 4] = [Category::Primary, Category::Transactions, Category::Updates, Category::Promotions];

    pub fn of(number: i64) -> Category {
        Category::ALL.get(number as usize).copied().unwrap_or_default()
    }

    pub fn name(self) -> &'static str {
        ["primary", "transactions", "updates", "promotions"][self as usize]
    }

    pub fn named(name: &str) -> Option<Category> {
        Category::ALL.into_iter().find(|category| category.name() == name)
    }
}

/// The parts of an address before `@` that no person has.
const ROBOTS: &[&str] = &[
    "noreply",
    "no-reply",
    "no_reply",
    "donotreply",
    "do-not-reply",
    "do_not_reply",
    "nie-odpowiadaj",
    "nieodpowiadaj",
    "newsletter",
    "news",
    "notification",
    "notifications",
    "notify",
    "powiadomienia",
    "powiadomienie",
    "alerts",
    "alert",
    "mailer",
    "mailing",
    "marketing",
    "promo",
    "promotions",
    "promocje",
    "offers",
    "oferty",
    "deals",
    "sales",
    "store",
    "shop",
    "sklep",
    "orders",
    "order",
    "zamowienia",
    "receipts",
    "receipt",
    "invoice",
    "invoices",
    "billing",
    "faktury",
    "e-faktura",
    "efaktura",
    "payments",
    "platnosci",
    "shipping",
    "shipment",
    "tracking",
    "delivery",
    "dostawa",
    "info",
    "hello",
    "team",
    "support",
    "service",
    "updates",
    "digest",
    "bounce",
    "automat",
    "system",
    "account",
    "accounts",
    "security",
    "confirmation",
    "auto-confirm",
    "ship-confirm",
    "booking",
    "reservations",
    "rezerwacje",
    "statements",
    "editor",
    "community",
    "invitations",
    "messages-noreply",
    "contact",
    "kontakt",
];

/// Codes and warnings nobody should have to look for.
const URGENT: &[&str] = &[
    "verification code",
    "security code",
    "login code",
    "sign-in code",
    "one-time",
    "passcode",
    "confirm your email",
    "verify your",
    "reset your password",
    "password reset",
    "new sign-in",
    "new login",
    "suspicious",
    "kod weryfikacyjny",
    "kod jednorazowy",
    "kod logowania",
    "kod autoryzacyjny",
    "potwierdz adres",
    "potwierdz swoj",
    "reset hasla",
    "zmiana hasla",
    "nowe logowanie",
    "podejrzan",
    "bestatigungscode",
    "sicherheitscode",
    "code de verification",
    "codigo de verificacion",
];

const PURCHASES: &[&str] = &[
    "order",
    "receipt",
    "invoice",
    "payment",
    "paid",
    "shipped",
    "shipping",
    "shipment",
    "delivery",
    "delivered",
    "delivering",
    "tracking",
    "package",
    "parcel",
    "booking",
    "reservation",
    "ticket",
    "tickets",
    "itinerary",
    "refund",
    "statement",
    "purchase",
    "bill",
    "transaction",
    "boarding",
    "check-in",
    "renewal",
    "zamowienie",
    "zamowienia",
    "zamowieniu",
    "paragon",
    "faktura",
    "faktury",
    "fakture",
    "platnosc",
    "platnosci",
    "oplacone",
    "oplata",
    "wyslane",
    "wyslalismy",
    "nadana",
    "przesylka",
    "przesylki",
    "przesylke",
    "paczka",
    "paczki",
    "paczke",
    "dostawa",
    "dostarczona",
    "doreczona",
    "doreczymy",
    "rezerwacja",
    "rezerwacji",
    "bilet",
    "bilety",
    "zwrot",
    "zakup",
    "zakupu",
    "rachunek",
    "wyciag",
    "przelew",
    "naleznosc",
    "kurier",
    "odbioru",
    "bestellung",
    "rechnung",
    "lieferung",
    "versand",
    "zahlung",
    "buchung",
    "sendung",
    "commande",
    "facture",
    "livraison",
    "paiement",
    "colis",
    "pedido",
    "factura",
    "envio",
    "pago",
    "reserva",
];

const OFFERS: &[&str] = &[
    "sale",
    "sales",
    "discount",
    "discounts",
    "deal",
    "deals",
    "offer",
    "offers",
    "coupon",
    "coupons",
    "save",
    "savings",
    "clearance",
    "exclusive",
    "bargain",
    "voucher",
    "promo",
    "promotion",
    "black friday",
    "cyber monday",
    "last chance",
    "ends today",
    "ends tonight",
    "limited time",
    "free shipping",
    "gift card",
    "rabat",
    "rabaty",
    "rabatu",
    "rabatem",
    "rabatowy",
    "znizka",
    "znizki",
    "znizke",
    "promocja",
    "promocje",
    "promocji",
    "wyprzedaz",
    "wyprzedazy",
    "okazja",
    "okazje",
    "kupon",
    "kupony",
    "oferta",
    "oferty",
    "taniej",
    "ostatnia szansa",
    "tylko dzis",
    "tylko do",
    "darmowa dostawa",
    "gratis",
    "prezent",
    "bestsellery",
    "nowosci",
    "kolekcja",
    "rabatt",
    "angebot",
    "angebote",
    "gutschein",
    "soldes",
    "remise",
    "oferta",
    "descuento",
    "rebajas",
];

/// Networks whose mail is news about others.
const NETWORKS: &[&str] = &[
    "facebookmail.com",
    "linkedin.com",
    "twitter.com",
    "x.com",
    "instagram.com",
    "pinterest.com",
    "reddit.com",
    "redditmail.com",
    "quora.com",
    "medium.com",
    "substack.com",
    "tiktok.com",
    "youtube.com",
    "discord.com",
    "twitch.tv",
    "github.com",
    "gitlab.com",
    "meetup.com",
    "nextdoor.com",
];

/// What a message is about, from its headers alone.
pub fn of(headers: &Headers) -> Category {
    let email = headers.from.email.to_ascii_lowercase();
    let (local, domain) = email.rsplit_once('@').unwrap_or((&email, ""));
    let robot = ROBOTS.iter().any(|robot| local == *robot || local.starts_with(&format!("{robot}+")) || local.split(['.', '-', '_', '+']).any(|part| part == *robot)) || local.contains("reply");
    let bulk = headers.bulk || !headers.list.is_empty() || headers.unsubscribe.is_some();
    if !robot && !bulk {
        return Category::Primary;
    }
    let subject = fold(&headers.subject);
    if URGENT.iter().any(|phrase| subject.contains(phrase)) {
        return Category::Primary;
    }
    let words: Vec<&str> = subject.split(|c: char| !c.is_alphanumeric() && c != '-').filter(|word| !word.is_empty()).collect();
    let count = |known: &[&str]| known.iter().filter(|known| if known.contains(' ') { subject.contains(**known) } else { words.contains(known) }).count();
    // `-20%`, `50 % off`.
    let percent = subject.match_indices('%').any(|(at, _)| subject[..at].trim_end().ends_with(|c: char| c.is_ascii_digit()));
    let (purchases, offers) = (count(PURCHASES), count(OFFERS) + usize::from(percent) * 2);
    let network = NETWORKS.iter().any(|network| domain == *network || domain.strip_suffix(network).is_some_and(|rest| rest.ends_with('.')));
    match (purchases, offers) {
        _ if network => Category::Updates,
        (1.., _) if purchases >= offers => Category::Transactions,
        (_, 1..) => Category::Promotions,
        _ => Category::Updates,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::address::Address;
    use crate::mime::Unsubscribe;

    fn sorted(from: &str, subject: &str, list: bool) -> Category {
        let unsubscribe = list.then(|| Unsubscribe { url: Some("https://a.example".into()), ..Unsubscribe::default() });
        of(&Headers { from: Address::new("", from), subject: subject.into(), unsubscribe, ..Headers::default() })
    }

    #[test]
    fn people_come_first_whatever_they_write_about() {
        assert_eq!(sorted("jan@firma.example", "Faktura za grudzień, rabat 20%", false), Category::Primary);
        assert_eq!(sorted("ola.nowak@example.com", "Order of the day", false), Category::Primary);
    }

    #[test]
    fn shops_and_newsletters_are_told_apart() {
        assert_eq!(sorted("no-reply@sklep.example", "Twoje zamówienie nr 123 zostało wysłane", false), Category::Transactions);
        assert_eq!(sorted("orders@shop.example", "Your order has shipped", true), Category::Transactions);
        assert_eq!(sorted("news@shop.example", "Free shipping and 30% off your next order", true), Category::Promotions);
        assert_eq!(sorted("kontakt@ksiegarnia.example", "Ostatnia szansa: rabaty do -50%", true), Category::Promotions);
        assert_eq!(sorted("weekly@rust.example", "This Week in Rust 681", true), Category::Updates);
        assert_eq!(sorted("messages-noreply@linkedin.com", "Jan sent you an offer", true), Category::Updates);
    }

    #[test]
    fn codes_do_not_hide_among_the_news() {
        assert_eq!(sorted("noreply@bank.example", "Kod weryfikacyjny: 123 456", false), Category::Primary);
        assert_eq!(sorted("security@service.example", "New sign-in to your account", true), Category::Primary);
    }

    #[test]
    fn numbers_and_names_go_both_ways() {
        for category in Category::ALL {
            assert_eq!((Category::of(category as i64), Category::named(category.name())), (category, Some(category)));
        }
        assert_eq!(Category::of(99), Category::Primary);
    }
}
