//! Parcels and flights named in the text of a message, and where to follow them.

use std::ops::Range;

use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Carrier {
    Ups,
    Fedex,
    Usps,
    Dhl,
    Dpd,
    Gls,
    InPost,
    PocztaPolska,
    RoyalMail,
}

impl Carrier {
    pub fn name(self) -> &'static str {
        match self {
            Carrier::Ups => "UPS",
            Carrier::Fedex => "FedEx",
            Carrier::Usps => "USPS",
            Carrier::Dhl => "DHL",
            Carrier::Dpd => "DPD",
            Carrier::Gls => "GLS",
            Carrier::InPost => "InPost",
            Carrier::PocztaPolska => "Poczta Polska",
            Carrier::RoyalMail => "Royal Mail",
        }
    }

    /// The page that says where a parcel is.
    pub fn track(self, number: &str) -> String {
        let page = match self {
            Carrier::Ups => "https://www.ups.com/track?tracknum=",
            Carrier::Fedex => "https://www.fedex.com/fedextrack/?trknbr=",
            Carrier::Usps => "https://tools.usps.com/go/TrackConfirmAction?tLabels=",
            Carrier::Dhl => "https://www.dhl.com/global-en/home/tracking.html?tracking-id=",
            Carrier::Dpd => "https://tracktrace.dpd.com.pl/parcelDetails?typ=1&p1=",
            Carrier::Gls => "https://gls-group.com/PL/pl/sledzenie-paczek/?match=",
            Carrier::InPost => "https://inpost.pl/sledzenie-przesylek?number=",
            Carrier::PocztaPolska => "https://emonitoring.poczta-polska.pl/?numer=",
            Carrier::RoyalMail => "https://www.royalmail.com/track-your-item#/tracking-results/",
        };
        format!("{page}{}", utf8_percent_encode(number, NON_ALPHANUMERIC))
    }
}

/// The letters of airlines (IATA). Two letters and a number are much else besides a flight.
const AIRLINES: &str = "3U 3Z 6E 9W A3 AA AC AD AF AI AK AM AR AS AT AV AY AZ B6 BA BR BT BY CA CI CL CM CX CZ D8 DL DY E4 EC EI EK EN ET EW EY F9 FI FR FZ G3 G9 GF HA HU HV I2 IB JL JQ JU KE KL KQ KU LA LG LH LO LS LX LY MH MS MU NH NK NZ OA OK OS OU OZ PC PS QF QR QS RJ RK RO SA SK SN SQ SU SV TG TK TO TP TR U2 UA UK UX V7 VA VN VS VY W4 W6 W9 WF WN WS WY X3 XQ";
/// How words begin in a text about flying.
const FLYING: &[&str] = &[
    "flight",
    "airline",
    "airport",
    "boarding",
    "departure",
    "lotnisk",
    "lotnicz",
    "odlot",
    "odlat",
    "wylot",
    "wylat",
    "samolot",
    "bramk",
    "rejs",
    "flug",
    "abflug",
    "vuelo",
    "volo",
    "vols",
    "aéroport",
    "aeropuerto",
];

/// The flights a text names, such as `LO 3905`, and where. Nothing in a text that has no word of flying.
pub fn flights(text: &str) -> Vec<(Range<usize>, String)> {
    let speaks =
        text.to_lowercase().split(|c: char| !c.is_alphabetic()).any(|word| matches!(word, "lot" | "lotu" | "lotem" | "loty" | "gate" | "vol") || FLYING.iter().any(|flying| word.starts_with(flying)));
    if !speaks {
        return Vec::new();
    }
    let mut found: Vec<(Range<usize>, String)> = Vec::new();
    let mut before = ' ';
    for (at, c) in text.char_indices() {
        let starts = !before.is_alphanumeric() && c.is_ascii_alphanumeric();
        before = c;
        let Some(airline) = text.get(at..at + 2).filter(|airline| starts && AIRLINES.split(' ').any(|known| known == *airline)) else { continue };
        let rest = &text[at + 2..];
        let gap = rest.chars().next().filter(|c| matches!(c, ' ' | '\u{a0}' | '-')).map_or(0, char::len_utf8);
        let digits = rest[gap..].bytes().take_while(u8::is_ascii_digit).count();
        let ends = !rest[gap + digits..].starts_with(char::is_alphanumeric);
        let number = format!("{airline}{}", &rest[gap..gap + digits]);
        if (1..=4).contains(&digits) && ends && found.iter().all(|(_, other)| *other != number) {
            found.push((at..at + 2 + gap + digits, number));
        }
    }
    found
}

/// The page that says how a flight goes.
pub fn follow(flight: &str) -> String {
    format!("https://www.flightradar24.com/data/flights/{}", flight.to_lowercase())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Parcel {
    /// Where the number stands in the text.
    pub range: Range<usize>,
    pub carrier: Carrier,
    /// Without the spaces people put in it.
    pub number: String,
}

/// The parcels a text names. A number counts when its check digit is right, or when the text also names a carrier whose
/// numbers look like that: invoices are full of long numbers.
pub fn parcels(text: &str) -> Vec<Parcel> {
    let lower = text.to_lowercase();
    let named = |names: &[&str]| names.iter().any(|name| lower.split(|c: char| !c.is_alphanumeric()).any(|word| word.starts_with(name)));
    let mut found: Vec<Parcel> = Vec::new();
    let mut end = 0;
    let mut before = ' ';
    for (at, c) in text.char_indices() {
        let starts = !before.is_alphanumeric() && c.is_ascii_alphanumeric();
        before = c;
        if !starts || at < end {
            continue;
        }
        let known = if c.is_ascii_digit() { [18, 24, 22, 20, 15, 14, 12, 11, 10].iter().find_map(|length| numbered(&text[at..], *length, &named)) } else { lettered(&text[at..]) };
        if let Some((length, carrier, number)) = known {
            end = at + length;
            if !found.iter().any(|parcel| parcel.number == number) {
                found.push(Parcel { range: at..end, carrier, number });
            }
        }
    }
    found
}

/// The `length` letters and digits a text begins with, over single spaces and dashes, and how far they reach. None when
/// the word goes on after them.
fn take(text: &str, length: usize) -> Option<(usize, String)> {
    let mut number = String::with_capacity(length);
    let mut gap = false;
    for (at, c) in text.char_indices() {
        match c {
            _ if number.len() == length => {
                // `12 345 678 90` is no ten digits when another group of them follows.
                let more = c == ' ' && !text.starts_with(&number) && text[at..].chars().nth(1).is_some_and(|c| c.is_ascii_digit());
                return (!c.is_alphanumeric() && !more).then_some((at, number));
            }
            'A'..='Z' | '0'..='9' => {
                number.push(c);
                gap = false;
            }
            ' ' | '\u{a0}' | '-' if !gap => gap = true,
            _ => return None,
        }
    }
    (number.len() == length).then_some((text.trim_end().len(), number))
}

type Known = (usize, Carrier, String);

/// Numbers of digits only. `1Z…` of UPS begins with one as well.
fn numbered(text: &str, length: usize, named: &impl Fn(&[&str]) -> bool) -> Option<Known> {
    let (reach, number) = take(text, length)?;
    if number.starts_with("1Z") {
        return (length == 18 && ups(&number)).then_some((reach, Carrier::Ups, number));
    }
    let digits: Vec<u32> = number.chars().map(|c| c.to_digit(10)).collect::<Option<_>>()?;
    let carrier = match length {
        24 if named(&["inpost", "paczkomat", "paczkomacie"]) => Carrier::InPost,
        20 | 22 if number.starts_with('9') && weighed(&digits, 3, 1) => Carrier::Usps,
        20 if named(&["dhl"]) => Carrier::Dhl,
        20 if number.starts_with("00") && named(&["pocztex", "poczta"]) => Carrier::PocztaPolska,
        12 if named(&["fedex"]) && fedex(&digits) => Carrier::Fedex,
        15 if named(&["fedex"]) && weighed(&digits, 1, 3) => Carrier::Fedex,
        14 if named(&["dpd"]) => Carrier::Dpd,
        11 if named(&["gls"]) => Carrier::Gls,
        10 | 11 if named(&["dhl"]) && digits[..length - 1].iter().fold(0, |rest, digit| (rest * 10 + digit) % 7) == digits[length - 1] => Carrier::Dhl,
        _ => return None,
    };
    Some((reach, carrier, number))
}

/// Numbers with letters: those all post offices share, and DHL's for pieces.
fn lettered(text: &str) -> Option<Known> {
    if text.starts_with("JJD") || text.starts_with("JVGL") {
        let known = (13..=26).find_map(|length| take(text, length)).filter(|(_, number)| number[4..].bytes().all(|byte| byte.is_ascii_digit()));
        return known.map(|(reach, number)| (reach, Carrier::Dhl, number));
    }
    let (reach, number) = take(text, 13)?;
    let (kind, digits, country) = (&number[..2], &number[2..11], &number[11..]);
    let letters = |text: &str| text.bytes().all(|byte| byte.is_ascii_uppercase());
    let digits: Vec<u32> = digits.chars().map(|c| c.to_digit(10)).collect::<Option<_>>()?;
    if !letters(kind) || !letters(country) {
        return None;
    }
    let sum: u32 = digits.iter().zip([8, 6, 4, 2, 3, 5, 9, 7]).map(|(digit, weight)| digit * weight).sum();
    let check = match 11 - sum % 11 {
        10 => 0,
        11 => 5,
        check => check,
    };
    let carrier = match country {
        "PL" => Carrier::PocztaPolska,
        "US" => Carrier::Usps,
        "GB" => Carrier::RoyalMail,
        "DE" => Carrier::Dhl,
        _ => return None,
    };
    (check == digits[8]).then_some((reach, carrier, number))
}

fn ups(number: &str) -> bool {
    let value = |byte: u8| if byte.is_ascii_digit() { u32::from(byte - b'0') } else { u32::from(byte - 3) % 10 };
    let bytes = &number.as_bytes()[2..];
    let sum: u32 = bytes[..15].iter().enumerate().map(|(at, byte)| value(*byte) * if at % 2 == 0 { 1 } else { 2 }).sum();
    (10 - sum % 10) % 10 == value(bytes[15])
}

fn fedex(digits: &[u32]) -> bool {
    let sum: u32 = digits.iter().zip([3, 1, 7].into_iter().cycle()).take(11).map(|(digit, weight)| digit * weight).sum();
    sum % 11 % 10 == digits[11]
}

/// Whether the last digit rounds the others up to tens, each second of them counted `odd` times and the rest `even`
/// times, from the end.
fn weighed(digits: &[u32], odd: u32, even: u32) -> bool {
    let (check, rest) = digits.split_last().unwrap();
    let sum: u32 = rest.iter().rev().enumerate().map(|(at, digit)| digit * if at % 2 == 0 { odd } else { even }).sum();
    (10 - sum % 10) % 10 == *check
}

#[cfg(test)]
mod tests {
    use super::{Carrier, flights, follow, parcels};

    fn known(text: &str) -> Vec<(Carrier, String, String)> {
        parcels(text).into_iter().map(|parcel| (parcel.carrier, parcel.number, text[parcel.range].to_string())).collect()
    }

    fn one(text: &str) -> Option<(Carrier, String)> {
        known(text).into_iter().next().map(|(carrier, number, _)| (carrier, number))
    }

    #[test]
    fn numbers_with_a_right_check_digit_are_known_by_themselves() {
        assert_eq!(known("Sent with 1Z 999 AA1 01 2345 6784, thank you."), [(Carrier::Ups, "1Z999AA10123456784".into(), "1Z 999 AA1 01 2345 6784".into())]);
        assert_eq!(one("1Z5R89390357567127"), Some((Carrier::Ups, "1Z5R89390357567127".into())));
        assert_eq!(one("1Z5R89390357567128"), None);
        assert_eq!(known("Nadano: RR 473 124 829 PL."), [(Carrier::PocztaPolska, "RR473124829PL".into(), "RR 473 124 829 PL".into())]);
        assert_eq!(one("RB123456785GB"), Some((Carrier::RoyalMail, "RB123456785GB".into())));
        assert_eq!(one("RB123456784GB"), None);
        assert_eq!(one("USPS 9400 1112 0620 6406 2607 87"), Some((Carrier::Usps, "9400111206206406260787".into())));
    }

    #[test]
    fn other_numbers_need_the_name_of_their_carrier() {
        assert_eq!(one("FedEx 986578788855"), Some((Carrier::Fedex, "986578788855".into())));
        assert_eq!(one("Order 986578788855"), None);
        assert_eq!(one("Kurier DHL, numer 3318810025"), Some((Carrier::Dhl, "3318810025".into())));
        assert_eq!(one("DHL, numer 3318810024"), None);
        assert_eq!(one("Przesyłka 520000012310430021442024 czeka w Paczkomacie InPost."), Some((Carrier::InPost, "520000012310430021442024".into())));
        assert_eq!(one("Rachunek 520000012310430021442024"), None);
        // Part of a longer number is none.
        assert_eq!(one("DHL 33 1881 0025 1234"), None);
        assert_eq!(one("DHL x3318810025"), None);
    }

    #[test]
    fn a_flight_has_the_letters_of_an_airline_in_a_text_about_flying() {
        let named = |text: &str| flights(text).into_iter().map(|(range, number)| (text[range].to_string(), number)).collect::<Vec<_>>();
        assert_eq!(named("Lot LO 3905 z Krakowa, powrót: LO3906."), [("LO 3905".into(), "LO3905".into()), ("LO3906".into(), "LO3906".into())]);
        assert_eq!(named("Your flight W6 1234 boards at gate 5. W6 1234!"), [("W6 1234".into(), "W61234".into())]);
        assert!(named("We moved to MS 365.").is_empty());
        assert!(named("Flight prices: ZZ 100, BA 84712, xLO 12, LO 12a").is_empty());
        assert_eq!(follow("LO3905"), "https://www.flightradar24.com/data/flights/lo3905");
    }

    #[test]
    fn each_parcel_is_named_once_and_leads_to_its_page() {
        let found = parcels("RR473124829PL, RR 473 124 829 PL");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].carrier.track(&found[0].number), "https://emonitoring.poczta-polska.pl/?numer=RR473124829PL");
    }
}
