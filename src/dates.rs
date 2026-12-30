//! Dates as people write them, in the app's language.

use std::sync::atomic::{AtomicBool, AtomicI8, Ordering::Relaxed};

use betterletter_core::ics::{Every, Repeat, When};
use jiff::civil::{Date, Weekday};
use jiff::tz::TimeZone;
use jiff::{Timestamp, ToSpan as _, ZonedDateTime};
use rust_i18n::t;

const MONTHS: [(&str, &str); 12] = [
    ("January", "stycznia"),
    ("February", "lutego"),
    ("March", "marca"),
    ("April", "kwietnia"),
    ("May", "maja"),
    ("June", "czerwca"),
    ("July", "lipca"),
    ("August", "sierpnia"),
    ("September", "września"),
    ("October", "października"),
    ("November", "listopada"),
    ("December", "grudnia"),
];
/// Months standing alone: Polish says `grudzień` there, and `7 grudnia` in a date.
const ALONE: [&str; 12] = ["Styczeń", "Luty", "Marzec", "Kwiecień", "Maj", "Czerwiec", "Lipiec", "Sierpień", "Wrzesień", "Październik", "Listopad", "Grudzień"];
const SHORT: [&str; 12] = ["sty", "lut", "mar", "kwi", "maj", "cze", "lip", "sie", "wrz", "paź", "lis", "gru"];
const DAYS: [(&str, &str); 7] =
    [("Monday", "poniedziałek"), ("Tuesday", "wtorek"), ("Wednesday", "środa"), ("Thursday", "czwartek"), ("Friday", "piątek"), ("Saturday", "sobota"), ("Sunday", "niedziela")];

const SHORT_DAYS: [&str; 7] = ["pon.", "wt.", "śr.", "czw.", "pt.", "sob.", "niedz."];

/// How English dates are written is up to the region, not the language: `28 Dec` or `Dec 28`, `22:49` or `10:49 PM`.
static DAY_FIRST: AtomicBool = AtomicBool::new(false);
static WHOLE_DAY: AtomicBool = AtomicBool::new(false);
/// The day weeks begin with, counted from Sunday.
static WEEK: AtomicI8 = AtomicI8::new(0);

/// Writes dates the way the user told the system to.
#[cfg(target_os = "macos")]
pub fn follow_system() {
    use objc2_foundation::{NSCalendar, NSDateFormatter, NSLocale, NSString};
    let form = |parts: &str| NSDateFormatter::dateFormatFromTemplate_options_locale(&NSString::from_str(parts), 0, Some(&NSLocale::currentLocale())).map(|form| form.to_string()).unwrap_or_default();
    let day = form("MMMd");
    DAY_FIRST.store(day.find('d') < day.find('M'), Relaxed);
    WHOLE_DAY.store(!form("jmm").contains(['h', 'K']), Relaxed);
    WEEK.store(NSCalendar::currentCalendar().firstWeekday() as i8 - 1, Relaxed);
}

#[cfg(target_os = "linux")]
pub fn follow_system() {
    /// `_NL_TIME_FIRST_WEEKDAY` of glibc, which libc does not name: a byte, 1 for Sunday.
    const FIRST_WEEKDAY: libc::nl_item = 0x20068;
    // One of its own: what the C libraries in this process write is not to change.
    let locale = unsafe { libc::newlocale(libc::LC_TIME_MASK, c"".as_ptr(), std::ptr::null_mut()) };
    if locale.is_null() {
        return;
    }
    let form = |item| unsafe { std::ffi::CStr::from_ptr(libc::nl_langinfo_l(item, locale)) }.to_string_lossy().into_owned();
    let (day_first, whole_day) = habits(&form(libc::D_FMT), &form(libc::T_FMT));
    let week = unsafe { *libc::nl_langinfo_l(FIRST_WEEKDAY, locale).cast::<i8>() };
    unsafe { libc::freelocale(locale) };
    DAY_FIRST.store(day_first, Relaxed);
    WHOLE_DAY.store(whole_day, Relaxed);
    WEEK.store(week - 1, Relaxed);
}

/// Whether the day comes before the month and hours go to 24, by the forms C has for a date and a time.
#[cfg(target_os = "linux")]
fn habits(date: &str, time: &str) -> (bool, bool) {
    // `%Od` is `%d` in the digits of the language, as Odia has it.
    let (date, time) = (date.replace("%O", "%"), time.replace("%O", "%"));
    let at = |parts: &[&str]| parts.iter().filter_map(|part| date.find(part)).min().unwrap_or(usize::MAX);
    let day_first = at(&["%d", "%e", "%-d"]) < at(&["%m", "%-m", "%b", "%B", "%D"]);
    (day_first, !["%r", "%I", "%-I", "%l"].iter().any(|part| time.contains(part)))
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub fn follow_system() {}

fn polish() -> bool {
    &*rust_i18n::locale() == "pl"
}

/// The day weeks begin with.
pub fn first_weekday() -> Weekday {
    if polish() { Weekday::Monday } else { Weekday::from_sunday_zero_offset(WEEK.load(Relaxed)).unwrap_or(Weekday::Sunday) }
}

/// Whether hours go to 24.
pub fn whole_day() -> bool {
    polish() || WHOLE_DAY.load(Relaxed)
}

pub fn now() -> ZonedDateTime {
    ZonedDateTime::now()
}

fn here(at: i64, zone: &TimeZone) -> ZonedDateTime {
    Timestamp::from_second(at).unwrap_or_default().to_zoned_datetime(zone.clone())
}

fn time(at: &ZonedDateTime) -> String {
    if whole_day() { at.strftime("%H:%M").to_string() } else { at.strftime("%-I:%M %p").to_string() }
}

/// The day and the month of a date, and the year when it is not this one.
fn day(date: Date, now: &ZonedDateTime) -> String {
    day_of(date, date.year() != now.year())
}

fn day_of(date: Date, with_year: bool) -> String {
    let (day, month) = (date.day(), date.month() as usize - 1);
    let text = match (polish(), DAY_FIRST.load(Relaxed)) {
        (true, _) => format!("{day} {}", SHORT[month]),
        (false, true) => format!("{day} {}", &MONTHS[month].0[..3]),
        (false, false) if !with_year => format!("{} {day}", &MONTHS[month].0[..3]),
        (false, false) => return format!("{} {day}, {}", &MONTHS[month].0[..3], date.year()),
    };
    if with_year { format!("{text} {}", date.year()) } else { text }
}

/// A day the way a document has it, always with the year.
pub fn on_paper(at: i64, zone: &TimeZone) -> String {
    day_of(here(at, zone).date(), true)
}

/// For a line of a list: the time today, the day this year, the whole date before.
pub fn short(at: i64, now: &ZonedDateTime) -> String {
    let at = here(at, now.time_zone());
    if at.date() == now.date() { time(&at) } else { day(at.date(), now) }
}

/// For a line under a heading that says the day: the time where the day is known, the weekday in this week.
pub fn under_heading(at: i64, now: &ZonedDateTime) -> String {
    let there = here(at, now.time_zone());
    match Section::of(at, now) {
        Section::Today if there.date() == now.date() => time(&there),
        Section::Yesterday => time(&there),
        Section::Week => {
            let day = DAYS[there.weekday().to_monday_zero_offset() as usize];
            if polish() { format!("{} {}", SHORT_DAYS[there.weekday().to_monday_zero_offset() as usize], time(&there)) } else { format!("{} {}", &day.0[..3], time(&there)) }
        }
        _ => short(at, now),
    }
}

/// The date of a message someone reads, with the time.
pub fn long(at: i64, now: &ZonedDateTime) -> String {
    let at = here(at, now.time_zone());
    let (date, today, time) = (at.date(), now.date(), time(&at));
    if date == today {
        t!("date.today_at", time = time).to_string()
    } else if date == today.saturating_sub(1.day()) {
        t!("date.yesterday_at", time = time).to_string()
    } else if date == today.saturating_add(1.day()) {
        t!("date.tomorrow_at", time = time).to_string()
    } else {
        format!("{}, {time}", day(date, now))
    }
}

/// Everything there is to say about a date: for tooltips and the line above a quote.
pub fn full(at: i64, zone: &TimeZone) -> String {
    let at = here(at, zone);
    let (month, name) = (MONTHS[at.month() as usize - 1], DAYS[at.weekday().to_monday_zero_offset() as usize]);
    let (day, year, time) = (at.day(), at.year(), time(&at));
    match (polish(), DAY_FIRST.load(Relaxed)) {
        (true, _) => format!("{}, {day} {} {year}, {time}", name.1, month.1),
        (false, true) => format!("{}, {day} {} {year}, {time}", name.0, month.0),
        (false, false) => format!("{}, {} {day}, {year}, {time}", name.0, month.0),
    }
}

/// The month on the leaf of a calendar.
pub fn month(date: Date) -> &'static str {
    let month = date.month() as usize - 1;
    if polish() { SHORT[month] } else { &MONTHS[month].0[..3] }
}

pub fn weekday(day: Weekday) -> &'static str {
    let (english, polish_name) = DAYS[day.to_monday_zero_offset() as usize];
    if polish() { polish_name } else { english }
}

/// A day with its weekday, for an event: `Tuesday, 12 January 2027`, `Tomorrow`.
fn event_day(date: Date, now: &ZonedDateTime) -> String {
    let today = now.date();
    if date == today {
        return t!("date.today").to_string();
    }
    if date == today.saturating_add(1.day()) {
        return t!("date.tomorrow").to_string();
    }
    let (name, (english, polish_month), number, year) = (weekday(date.weekday()), MONTHS[date.month() as usize - 1], date.day(), date.year());
    match (polish(), DAY_FIRST.load(Relaxed)) {
        (true, _) => format!("{name}, {number} {polish_month} {year}"),
        (false, true) => format!("{name}, {number} {english} {year}"),
        (false, false) => format!("{name}, {english} {number}, {year}"),
    }
}

/// A text with a capital in front: days of the week are small in Polish, also where a sentence starts with one.
pub fn capital(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map(|first| first.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

/// From when to when an event lasts.
pub fn span(start: When, end: Option<When>, now: &ZonedDateTime) -> String {
    match (start, end.filter(|end| *end != start)) {
        (When::Day(start), None) => capital(&event_day(start, now)),
        (When::Day(start), Some(When::Day(end))) => format!("{} – {}", day(start, now), day(end, now)),
        (When::At(start), Some(When::At(end))) => {
            let (from, to) = (here(start, now.time_zone()), here(end, now.time_zone()));
            if from.date() == to.date() {
                // `10:00–11:00 AM`, for both halves of a day are said once.
                let begins = if !whole_day() && (from.hour() < 12) == (to.hour() < 12) { from.strftime("%-I:%M").to_string() } else { time(&from) };
                capital(&format!("{}, {begins}–{}", event_day(from.date(), now), time(&to)))
            } else {
                format!("{}, {} – {}, {}", day(from.date(), now), time(&from), day(to.date(), now), time(&to))
            }
        }
        // A day and a moment make no span.
        (When::At(start), _) => {
            let from = here(start, now.time_zone());
            capital(&format!("{}, {}", event_day(from.date(), now), time(&from)))
        }
        (When::Day(start), _) => capital(&event_day(start, now)),
    }
}

/// A date in a word or two: `Tomorrow at 3:00 PM`, `Jan 10`.
pub fn brief(start: When, now: &ZonedDateTime) -> String {
    match start {
        When::At(at) => long(at, now),
        When::Day(date) if date == now.date() => t!("date.today").to_string(),
        When::Day(date) if date == now.date().saturating_add(1.day()) => t!("date.tomorrow").to_string(),
        When::Day(date) => day(date, now),
    }
}

/// When to remind someone of a date: at that moment, or in the morning of the day.
pub fn morning(start: When, now: &ZonedDateTime) -> Option<i64> {
    match start {
        When::At(at) => Some(at),
        When::Day(date) => date.at(8, 0, 0, 0).to_zoned_datetime(now.time_zone().clone()).ok().map(|at| at.timestamp().as_second()),
    }
}

/// `Every 2 weeks: Tuesday, Thursday, until Apr 1`.
pub fn repeat(repeat: &Repeat, now: &ZonedDateTime) -> String {
    let names = match repeat.every {
        Every::Day => ("event.every_day", "event.every_days"),
        Every::Week => ("event.every_week", "event.every_weeks"),
        Every::Month => ("event.every_month", "event.every_months"),
        Every::Year => ("event.every_year", "event.every_years"),
    };
    let mut text = if repeat.step == 1 { t!(names.0).to_string() } else { t!(names.1, count = repeat.step).to_string() };
    if !repeat.days.is_empty() {
        text += &format!(": {}", repeat.days.iter().map(|day| weekday(*day)).collect::<Vec<_>>().join(", "));
    }
    match (repeat.until, repeat.times) {
        (Some(until), _) => {
            let date = match until {
                When::Day(day) => day,
                When::At(at) => here(at, now.time_zone()).date(),
            };
            text += &t!("event.until", date = day(date, now));
        }
        (None, Some(times)) => text += &t!("event.times", count = times),
        _ => {}
    }
    text
}

/// The heading a line of a list falls under.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    Today,
    Yesterday,
    Week,
    Month(i16, i8),
}

impl Section {
    pub fn of(at: i64, now: &ZonedDateTime) -> Section {
        let (date, today) = (here(at, now.time_zone()).date(), now.date());
        let first = today.saturating_sub((today.weekday().since(first_weekday()) as i64).days());
        if date >= today {
            Section::Today
        } else if date == today.saturating_sub(1.day()) {
            Section::Yesterday
        } else if date >= first {
            Section::Week
        } else {
            Section::Month(date.year(), date.month())
        }
    }

    pub fn title(self, now: &ZonedDateTime) -> String {
        match self {
            Section::Today => t!("date.today").to_string(),
            Section::Yesterday => t!("date.yesterday").to_string(),
            Section::Week => t!("date.this_week").to_string(),
            Section::Month(year, month) => {
                let name = if polish() { ALONE[month as usize - 1] } else { MONTHS[month as usize - 1].0 };
                if year == now.year() { name.to_string() } else { format!("{name} {year}") }
            }
        }
    }
}

/// When the user may want to be reminded of a message: in an hour, tonight, tomorrow morning, after the weekend.
pub fn remind(now: &ZonedDateTime) -> Vec<(&'static str, i64)> {
    let at = |date: Date, hour: i8| date.at(hour, 0, 0, 0).to_zoned_datetime(now.time_zone().clone()).map(|at| at.timestamp().as_second()).ok();
    let today = now.date();
    let mut choices = vec![("remind.hour", Some(now.timestamp().as_second() + 3600))];
    if now.hour() < 20 {
        choices.push(("remind.tonight", at(today, 21)));
    }
    choices.push(("remind.tomorrow", at(today.saturating_add(1.day()), 8)));
    let monday = today.saturating_add((7 - today.weekday().to_monday_zero_offset() as i64).days());
    if monday != today.saturating_add(1.day()) {
        choices.push(("remind.monday", at(monday, 8)));
    }
    choices.into_iter().filter_map(|(name, at)| Some((name, at?))).collect()
}

/// When a message written now could go out later: this evening, tomorrow morning, next Monday morning.
pub fn later(now: &ZonedDateTime) -> Vec<(&'static str, i64)> {
    let at = |date: Date, hour: i8| date.at(hour, 0, 0, 0).to_zoned_datetime(now.time_zone().clone()).map(|at| at.timestamp().as_second()).ok();
    let today = now.date();
    let monday = today.saturating_add((7 - today.weekday().to_monday_zero_offset() as i64).days());
    let mut choices = Vec::new();
    if now.hour() < 17 {
        choices.push(("later.evening", at(today, 18)));
    }
    choices.push(("later.tomorrow", at(today.saturating_add(1.day()), 8)));
    choices.push(("later.tomorrow_afternoon", at(today.saturating_add(1.day()), 13)));
    choices.push(("later.monday", at(monday, 8)));
    choices.into_iter().filter_map(|(name, at)| Some((name, at?))).collect()
}

#[cfg(test)]
mod tests {
    use jiff::ZonedDateTime;

    use betterletter_core::ics::{Every, Repeat, When};
    use jiff::civil::{Weekday, date};

    use super::{DAY_FIRST, Relaxed, Section, WHOLE_DAY, full, later, long, month, remind, repeat, short, span, under_heading};

    fn now() -> ZonedDateTime {
        "2026-12-09T15:30:00+01:00[Europe/Warsaw]".parse().unwrap()
    }

    fn at(text: &str) -> i64 {
        format!("{text}+01:00").parse::<jiff::Timestamp>().unwrap().as_second()
    }

    // One test, because the language is one for the whole process.
    #[cfg(target_os = "linux")]
    #[test]
    fn the_habits_of_a_country_are_read_from_its_forms() {
        use super::habits;
        assert_eq!(habits("%m/%d/%Y", "%r"), (false, false));
        assert_eq!(habits("%d.%m.%Y", "%T"), (true, true));
        assert_eq!(habits("%Y-%m-%d", "%H:%M:%S"), (false, true));
        assert_eq!(habits("%-d.%-m.%Y", "%I:%M:%S %p"), (true, false));
        assert_eq!(habits("%Od-%Om-%Oy", "%OI:%OM:%OS %p"), (true, false));
    }

    #[test]
    fn dates_read_as_people_write_them() {
        let _language = crate::tests::language("en");
        assert_eq!(short(at("2026-12-09T08:05:00"), &now()), "8:05 AM");
        assert_eq!(short(at("2026-12-08T08:05:00"), &now()), "Dec 8");
        assert_eq!(short(at("2024-12-08T08:05:00"), &now()), "Dec 8, 2024");
        assert_eq!(under_heading(at("2026-12-08T08:05:00"), &now()), "8:05 AM");
        assert_eq!(under_heading(at("2026-12-07T08:05:00"), &now()), "Mon 8:05 AM");
        assert_eq!(under_heading(at("2026-12-04T08:05:00"), &now()), "Dec 4");
        assert_eq!(long(at("2026-12-09T08:05:00"), &now()), "Today at 8:05 AM");
        assert_eq!(long(at("2026-12-10T08:00:00"), &now()), "Tomorrow at 8:00 AM");
        assert_eq!(long(at("2024-12-08T20:05:00"), &now()), "Dec 8, 2024, 8:05 PM");
        assert_eq!(full(at("2026-12-07T10:00:00"), now().time_zone()), "Monday, December 7, 2026, 10:00 AM");
        let moments = |start: &str, end: &str| span(When::At(at(start)), Some(When::At(at(end))), &now());
        assert_eq!(moments("2026-12-09T10:00:00", "2026-12-09T11:00:00"), "Today, 10:00–11:00 AM");
        assert_eq!(moments("2026-12-10T11:30:00", "2026-12-10T13:00:00"), "Tomorrow, 11:30 AM–1:00 PM");
        assert_eq!(moments("2027-01-12T10:00:00", "2027-01-14T11:00:00"), "Jan 12, 2027, 10:00 AM – Jan 14, 2027, 11:00 AM");
        assert_eq!(span(When::At(at("2027-01-12T10:00:00")), None, &now()), "Tuesday, January 12, 2027, 10:00 AM");
        let days = |start, end| span(When::Day(start), Some(When::Day(end)), &now());
        assert_eq!(days(date(2027, 1, 4), date(2027, 1, 4)), "Monday, January 4, 2027");
        assert_eq!(days(date(2026, 12, 28), date(2026, 12, 31)), "Dec 28 – Dec 31");
        let weekly = Repeat { every: Every::Week, step: 2, days: vec![Weekday::Tuesday, Weekday::Thursday], until: Some(When::Day(date(2027, 4, 1))), times: None };
        assert_eq!(repeat(&weekly, &now()), "Every 2 weeks: Tuesday, Thursday, until Apr 1, 2027");
        // English as it is written outside America.
        DAY_FIRST.store(true, Relaxed);
        WHOLE_DAY.store(true, Relaxed);
        assert_eq!(short(at("2026-12-09T08:05:00"), &now()), "08:05");
        assert_eq!(short(at("2026-12-08T08:05:00"), &now()), "8 Dec");
        assert_eq!(long(at("2024-12-08T20:05:00"), &now()), "8 Dec 2024, 20:05");
        assert_eq!(full(at("2026-12-07T10:00:00"), now().time_zone()), "Monday, 7 December 2026, 10:00");
        DAY_FIRST.store(false, Relaxed);
        WHOLE_DAY.store(false, Relaxed);
        rust_i18n::set_locale("pl");
        assert_eq!(short(at("2026-12-09T08:05:00"), &now()), "08:05");
        assert_eq!(under_heading(at("2026-12-07T08:05:00"), &now()), "pon. 08:05");
        assert_eq!(short(at("2026-12-08T08:05:00"), &now()), "8 gru");
        assert_eq!(short(at("2024-12-08T08:05:00"), &now()), "8 gru 2024");
        assert_eq!(long(at("2026-12-08T08:05:00"), &now()), "Wczoraj o 08:05");
        assert_eq!(full(at("2026-12-07T10:00:00"), now().time_zone()), "poniedziałek, 7 grudnia 2026, 10:00");
        assert_eq!(moments("2027-01-12T10:00:00", "2027-01-12T11:00:00"), "Wtorek, 12 stycznia 2027, 10:00–11:00");
        assert_eq!(moments("2026-12-10T10:00:00", "2026-12-10T11:00:00"), "Jutro, 10:00–11:00");
        assert_eq!(days(date(2027, 1, 4), date(2027, 1, 8)), "4 sty 2027 – 8 sty 2027");
        assert_eq!(repeat(&weekly, &now()), "Co 2 tyg.: wtorek, czwartek, do 1 kwi 2027");
        assert_eq!(repeat(&Repeat { every: Every::Day, step: 1, days: Vec::new(), until: None, times: Some(10) }, &now()), "Codziennie, razy: 10");
        assert_eq!(month(date(2026, 12, 9)), "gru");
        let sections = ["2026-12-09T00:00:00", "2026-12-08T23:59:00", "2026-12-07T12:00:00", "2026-12-06T12:00:00", "2025-12-06T12:00:00"].map(|date| Section::of(at(date), &now()).title(&now()));
        assert_eq!(sections, ["Dzisiaj", "Wczoraj", "W tym tygodniu", "Grudzień", "Grudzień 2025"]);
    }

    #[test]
    fn reminders_are_always_ahead_and_each_once() {
        let choices = remind(&now());
        assert_eq!(choices.iter().map(|(name, _)| *name).collect::<Vec<_>>(), ["remind.hour", "remind.tonight", "remind.tomorrow", "remind.monday"]);
        assert!(choices.windows(2).all(|pair| pair[0].1 < pair[1].1));
        let sunday: ZonedDateTime = "2026-12-13T22:00:00+01:00[Europe/Warsaw]".parse().unwrap();
        assert_eq!(remind(&sunday).iter().map(|(name, _)| *name).collect::<Vec<_>>(), ["remind.hour", "remind.tomorrow"]);
    }

    #[test]
    fn later_is_always_ahead() {
        let choices = later(&now());
        assert_eq!(choices.iter().map(|(name, _)| *name).collect::<Vec<_>>(), ["later.evening", "later.tomorrow", "later.tomorrow_afternoon", "later.monday"]);
        assert_eq!(choices[3].1, at("2026-12-14T08:00:00"));
        assert!(choices.iter().all(|(_, at)| *at > now().timestamp().as_second()));
    }
}
