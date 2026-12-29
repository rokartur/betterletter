//! What the text of a message names that the computer can do more with: dates, places, phone numbers, flights and
//! parcels. The first three are for the system to find, in the languages it knows.

use std::ops::Range;

use betterletter_core::detect::{self, Carrier};
use betterletter_core::ics::When;
use gpui_kit::{App, AppContext as _, Task};
use jiff::Timestamp;
use jiff::tz::TimeZone;

/// Longer texts are not looked through.
const LONGEST: usize = 40_000;
/// More than this is a list, and no help.
const MOST: usize = 6;

#[derive(Clone, Debug, PartialEq)]
pub enum What {
    Date(When, Option<When>),
    Place,
    Phone,
    /// The number of a flight or a parcel, without the spaces people put in it.
    Flight(String),
    Parcel(Carrier, String),
}

/// One of them, in the words of the message.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub what: What,
    pub text: String,
    /// The line it stands in, to tell later what it was about.
    pub line: String,
}

impl Found {
    /// What a phone dials.
    pub fn number(&self) -> String {
        self.text.chars().filter(|c| c.is_ascii_digit() || *c == '+').collect()
    }

    /// Where the network knows more about it.
    pub fn address(&self) -> Option<String> {
        use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
        match &self.what {
            What::Place => Some(format!("https://maps.apple.com/?q={}", utf8_percent_encode(&self.text, NON_ALPHANUMERIC))),
            What::Flight(number) => Some(detect::follow(number)),
            What::Parcel(carrier, number) => Some(carrier.track(number)),
            What::Date(..) | What::Phone => None,
        }
    }
}

type Piece = (Range<usize>, What);

/// Looks through a text that was written at `sent`, which `tomorrow` in it goes by. Of what machines send only the
/// flights and parcels count: every such message has a date and an address at its foot.
pub fn look(text: String, sent: i64, by_machine: bool, cx: &App) -> Task<Vec<Found>> {
    if text.trim().is_empty() || text.len() > LONGEST {
        return Task::ready(Vec::new());
    }
    let dates = (!by_machine).then(|| system::dates(&text, sent));
    cx.background_spawn(async move {
        let mut dates = match dates {
            Some(dates) => dates.recv().await.unwrap_or_default(),
            None => Vec::new(),
        };
        let (now, zone) = (Timestamp::now().as_second(), TimeZone::system());
        dates.retain(|(range, what)| matches!(what, What::Date(start, end) if says_when(&text[range.clone()], *start, *end, sent, now, &zone)));
        let parcels = detect::parcels(&text).into_iter().map(|parcel| (parcel.range, What::Parcel(parcel.carrier, parcel.number)));
        let flights = detect::flights(&text).into_iter().map(|(range, number)| (range, What::Flight(number)));
        let mut others = if by_machine { Vec::new() } else { system::places_and_phones(&text) };
        others.retain(|(range, what)| *what != What::Phone || is_phone(&text, range));
        sorted(&text, dates.into_iter().chain(parcels).chain(flights).chain(others))
    })
}

/// In the order of the text, each once, and what stands inside something else only as part of that.
fn sorted(text: &str, pieces: impl Iterator<Item = Piece>) -> Vec<Found> {
    let mut kept: Vec<Piece> = Vec::new();
    for (range, what) in pieces {
        if kept.iter().all(|(other, _)| range.end <= other.start || other.end <= range.start) {
            kept.push((range, what));
        }
    }
    kept.sort_by_key(|(range, _)| range.start);
    let mut found: Vec<Found> = Vec::new();
    for (range, what) in kept {
        let start = text[..range.start].rfind('\n').map_or(0, |at| at + 1);
        let end = text[range.end..].find('\n').map_or(text.len(), |at| range.end + at);
        // An address may reach over several lines.
        let words = text[range].lines().map(str::trim).filter(|line| !line.is_empty()).collect::<Vec<_>>().join(", ");
        let one = Found { what, text: words, line: text[start..end].trim().to_string() };
        let known = found.iter().any(|other| match (&other.what, &one.what) {
            (What::Date(start, end), What::Date(other_start, other_end)) => (start, end) == (other_start, other_end),
            (What::Phone, What::Phone) => other.number() == one.number(),
            _ => other.text == one.text,
        });
        if !known {
            found.push(one);
        }
    }
    found.truncate(MOST);
    found
}

/// Whether a date is worth a place: it is still ahead, and it was meant as a date. A bare `16:00` may be the hour of any
/// day, and a bare `Wednesday` of any week.
fn says_when(words: &str, start: When, end: Option<When>, sent: i64, now: i64, zone: &TimeZone) -> bool {
    let day = |at: i64| Timestamp::from_second(at).unwrap_or_default().to_zoned_datetime(zone.clone()).date();
    let ahead = !end.unwrap_or(start).is_past(now, zone);
    let named = match start {
        When::Day(_) => words.contains(|c: char| c.is_ascii_digit()),
        When::At(at) => {
            let spelled = words.split(|c: char| !c.is_alphabetic()).any(|word| !word.is_empty() && !matches!(word.to_lowercase().as_str(), "am" | "pm" | "o" | "at" | "godz"));
            spelled || day(at) != day(sent)
        }
    };
    ahead && named
}

/// A number someone can be called at, and not a part of a longer one such as a bank account.
fn is_phone(text: &str, range: &Range<usize>) -> bool {
    let number = &text[range.clone()];
    let digits = number.chars().filter(char::is_ascii_digit).count();
    let whole = number.trim_start_matches('(').starts_with(['+']) || number.starts_with("00");
    let beside = |mut near: Box<dyn Iterator<Item = char> + '_>| near.find(|c| !matches!(c, ' ' | '-' | '\u{a0}')).is_some_and(|c| c.is_ascii_digit());
    let part = beside(Box::new(text[..range.start].chars().rev())) || beside(Box::new(text[range.end..].chars()));
    !part && if whole { (8..=15).contains(&digits) } else { (7..=11).contains(&digits) }
}

/// Words for the later half of a day, where `7:30` is said with them.
const LATER: &[&str] = &["pm", "p.m", "wieczor", "wiecz.", "po połud", "popołud", "abend", "nachmittag", "soir", "après-midi", "tarde", "noche", "sera", "pomeriggio"];

/// A moment the system found in a text, `after` which it goes on. The system takes `7:15` without more for the evening,
/// which is how people write in English and hardly anyone else; and it says noon where the text names only the day.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn when(words: &str, after: &str, at: f64, lasts: f64, english: bool, zone: &TimeZone) -> What {
    let there = |at: f64| Timestamp::from_second(at as i64).unwrap_or_default().to_zoned_datetime(zone.clone());
    let said = |at: &jiff::ZonedDateTime| {
        words
            .split(|c: char| !c.is_ascii_digit() && c != ':' && c != '.')
            .any(|time| time == format!("{}:{:02}", at.hour() - 12, at.minute()) || time == format!("{}.{:02}", at.hour() - 12, at.minute()))
    };
    let around = format!("{words} {}", after.chars().take(16).collect::<String>()).to_lowercase();
    let start = there(at);
    let at = if !english && start.hour() > 12 && said(&start) && !LATER.iter().any(|later| around.contains(later)) { at - 12. * 3600. } else { at };
    let (start, end) = (there(at), there(at + lasts));
    let noon = |at: &jiff::ZonedDateTime| (at.hour(), at.minute()) == (12, 0);
    if noon(&start) && noon(&end) && !words.contains("12:") && !words.contains("12.00") && !words.to_lowercase().contains("noon") && !words.to_lowercase().contains("połud") {
        return What::Date(When::Day(start.date()), (end.date() != start.date()).then(|| When::Day(end.date())));
    }
    What::Date(When::At(at as i64), (lasts > 0.).then_some(When::At((at + lasts) as i64)))
}

#[cfg(target_os = "macos")]
mod system {
    use std::ptr::NonNull;

    use async_channel::Receiver;
    use jiff::tz::TimeZone;
    use objc2::runtime::AnyObject;
    use objc2_app_kit::{NSSpellChecker, NSTextCheckingReferenceDateKey, NSTextCheckingReferenceTimeZoneKey};
    use objc2_foundation::{NSArray, NSDataDetector, NSDate, NSDictionary, NSInteger, NSMatchingOptions, NSOrthography, NSRange, NSString, NSTextCheckingResult, NSTextCheckingType, NSTimeZone};

    use super::{Piece, What, when};
    use crate::spelling::bytes;

    fn range(text: &str, found: &NSTextCheckingResult) -> Option<std::ops::Range<usize>> {
        bytes(text, found.range().location, found.range().length)
    }

    /// The dates of a text. The checker of spelling is asked, for only that one can be told when the text was written.
    pub fn dates(text: &str, sent: i64) -> Receiver<Vec<Piece>> {
        let (told, hear) = async_channel::bounded(1);
        // Tests share one checker over many threads, which the system does not allow.
        if cfg!(test) {
            return hear;
        }
        let string = NSString::from_str(text);
        let text = text.to_string();
        let done = block2::RcBlock::new(move |_: NSInteger, found: NonNull<NSArray<NSTextCheckingResult>>, writing: NonNull<NSOrthography>, _: NSInteger| {
            // SAFETY: both are there for as long as this runs.
            let (found, writing) = unsafe { (found.as_ref(), writing.as_ref()) };
            let english = writing.dominantLanguage().to_string().starts_with("en");
            let zone = TimeZone::system();
            let dates = found.iter().filter_map(|date| Some((range(&text, &date)?, date.date()?.timeIntervalSince1970(), date.duration())));
            let _ = told.try_send(dates.map(|(range, at, lasts)| (range.clone(), when(&text[range.clone()], &text[range.end..], at, lasts, english, &zone))).collect());
        });
        let (date, zone) = (NSDate::dateWithTimeIntervalSince1970(sent as f64), NSTimeZone::localTimeZone());
        // SAFETY: the options hold what their names ask for.
        unsafe {
            let options = NSDictionary::from_slices(&[NSTextCheckingReferenceDateKey, NSTextCheckingReferenceTimeZoneKey], &[&*date as &AnyObject, &*zone as &AnyObject]);
            NSSpellChecker::sharedSpellChecker().requestCheckingOfString_range_types_options_inSpellDocumentWithTag_completionHandler(
                &string,
                NSRange::new(0, string.length()),
                NSTextCheckingType::Date.0 | NSTextCheckingType::Orthography.0,
                Some(&options),
                0,
                Some(&done),
            );
        }
        hear
    }

    pub fn places_and_phones(text: &str) -> Vec<Piece> {
        let kinds = NSTextCheckingType::Address.0 | NSTextCheckingType::PhoneNumber.0;
        let Ok(detector) = NSDataDetector::dataDetectorWithTypes_error(kinds) else { return Vec::new() };
        let string = NSString::from_str(text);
        let found = detector.matchesInString_options_range(&string, NSMatchingOptions::empty(), NSRange::new(0, string.length()));
        let kind = |found: &NSTextCheckingResult| match found.resultType() {
            NSTextCheckingType::Address => Some(What::Place),
            NSTextCheckingType::PhoneNumber => Some(What::Phone),
            _ => None,
        };
        found.iter().filter_map(|found| Some((range(text, &found)?, kind(&found)?))).collect()
    }
}

#[cfg(not(target_os = "macos"))]
mod system {
    use async_channel::Receiver;

    use super::Piece;

    pub fn dates(_: &str, _: i64) -> Receiver<Vec<Piece>> {
        async_channel::bounded(1).1
    }

    pub fn places_and_phones(_: &str) -> Vec<Piece> {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use betterletter_core::ics::When;
    use jiff::civil::date;
    use jiff::tz::TimeZone;

    use super::{Found, What, is_phone, says_when, sorted};

    fn at(text: &str) -> i64 {
        format!("{text}+01:00").parse::<jiff::Timestamp>().unwrap().as_second()
    }

    fn warsaw() -> TimeZone {
        TimeZone::get("Europe/Warsaw").unwrap()
    }

    fn when(words: &str, at: f64, lasts: f64, zone: &TimeZone) -> What {
        super::when(words, "", at, lasts, true, zone)
    }

    #[test]
    fn hours_count_to_24_in_languages_that_count_so() {
        let when = |words: &str, after: &str, english: bool| super::when(words, after, at("2027-01-22T19:15:00") as f64, 0., english, &warsaw());
        let (morning, evening) = (What::Date(When::At(at("2027-01-22T07:15:00")), None), What::Date(When::At(at("2027-01-22T19:15:00")), None));
        assert_eq!(when("22 stycznia o 7:15", ".", false), morning);
        assert_eq!(when("22. Januar um 7.15 Uhr", "", false), morning);
        assert_eq!(when("22 stycznia o 7:15", " wieczorem", false), evening);
        assert_eq!(when("22 stycznia o 19:15", "", false), evening);
        assert_eq!(when("January 22 at 7:15", "", true), evening);
    }

    #[test]
    fn a_day_is_told_from_a_moment() {
        let noon = at("2027-01-10T12:00:00");
        assert_eq!(when("10 stycznia", noon as f64, 0., &warsaw()), What::Date(When::Day(date(2027, 1, 10)), None));
        assert_eq!(when("10 stycznia o 12:00", noon as f64, 0., &warsaw()), What::Date(When::At(noon), None));
        assert_eq!(when("January 7–9", at("2027-01-07T12:00:00") as f64, 2. * 86400., &warsaw()), What::Date(When::Day(date(2027, 1, 7)), Some(When::Day(date(2027, 1, 9)))));
        assert_eq!(when("Tuesday 10:00-11:30", at("2027-01-05T10:00:00") as f64, 5400., &warsaw()), What::Date(When::At(at("2027-01-05T10:00:00")), Some(When::At(at("2027-01-05T11:30:00")))));
    }

    #[test]
    fn dates_count_while_they_are_ahead_and_say_the_day() {
        let (sent, now) = (at("2026-12-28T09:00:00"), at("2026-12-28T10:00:00"));
        let says = |words: &str, start: When| says_when(words, start, None, sent, now, &warsaw());
        assert!(says("jutro o 15:00", When::At(at("2026-12-29T15:00:00"))));
        assert!(says("today at 3 pm", When::At(at("2026-12-28T15:00:00"))));
        assert!(!says("15:00", When::At(at("2026-12-28T15:00:00"))));
        assert!(!says("3 PM", When::At(at("2026-12-28T15:00:00"))));
        assert!(!says("today at 9:30", When::At(at("2026-12-28T09:30:00"))));
        assert!(says("12.01.2027 o 14:30", When::At(at("2027-01-12T14:30:00"))));
        assert!(says("28 grudnia", When::Day(date(2026, 12, 28))));
        assert!(!says("środę", When::Day(date(2026, 12, 30))));
        assert!(!says("3 grudnia", When::Day(date(2026, 12, 3))));
    }

    #[test]
    fn a_phone_number_is_no_part_of_a_longer_one() {
        let phone = |text: &str, number: &str| is_phone(text, &text.find(number).map(|at| at..at + number.len()).unwrap());
        assert!(phone("tel. +48 601 234 567", "+48 601 234 567"));
        assert!(phone("Call (415) 555-0132.", "(415) 555-0132"));
        assert!(!phone("PL61 1090 1014 0000 0712", "1090 1014"));
        assert!(!phone("kod 482 913", "482 913"));
        assert!(!phone("Numer przesyłki: 6810 0002 4419", "6810 0002 4419"));
    }

    #[test]
    fn each_thing_is_named_once_in_the_order_of_the_text() {
        let text = "Pracownia Maj\nul. Lipowa 14\n31-014 Kraków\ntel. 601 234 567, 601-234-567";
        let place = text.find("ul.").unwrap()..text.find("Kraków").unwrap() + "Kraków".len();
        let phone = |number: &str| text.find(number).map(|at| at..at + number.len()).unwrap();
        let pieces = [(phone("601-234-567"), What::Phone), (phone("601 234 567"), What::Phone), (place, What::Place), (phone("014"), What::Phone)];
        let found: Vec<Found> = sorted(text, pieces.into_iter());
        assert_eq!(found.iter().map(|found| found.text.as_str()).collect::<Vec<_>>(), ["ul. Lipowa 14, 31-014 Kraków", "601 234 567"]);
        assert_eq!(found[1].line, "tel. 601 234 567, 601-234-567");
        assert_eq!(found[1].number(), "601234567");
        assert_eq!(found[0].address().as_deref(), Some("https://maps.apple.com/?q=ul%2E%20Lipowa%2014%2C%2031%2D014%20Krak%C3%B3w"));
    }
}
