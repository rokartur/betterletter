//! Calendar files (iCalendar, RFC 5545): invitations as they come by mail, the answers to them (RFC 5546), and events
//! made out of a message.

use std::ops::Range;

use jiff::civil::{Date, DateTime, Weekday};
use jiff::tz::{Offset, TimeZone};
use jiff::{Timestamp, ToSpan as _};

use crate::address::{self, Address};
use crate::html;

/// When something begins or ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum When {
    /// A day, the same one everywhere.
    Day(Date),
    /// In seconds since 1970.
    At(i64),
}

impl When {
    /// The moment it is over for someone in `zone`, when it is an end.
    pub fn is_past(self, now: i64, zone: &TimeZone) -> bool {
        match self {
            When::At(at) => at <= now,
            When::Day(day) => Timestamp::from_second(now).is_ok_and(|now| day < now.to_zoned_datetime(zone.clone()).date()),
        }
    }
}

/// What a guest says to an invitation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Answer {
    Accepted,
    Tentative,
    Declined,
}

impl Answer {
    pub const ALL: [Answer; 3] = [Answer::Accepted, Answer::Tentative, Answer::Declined];

    pub fn name(self) -> &'static str {
        match self {
            Answer::Accepted => "ACCEPTED",
            Answer::Tentative => "TENTATIVE",
            Answer::Declined => "DECLINED",
        }
    }

    pub fn named(name: &str) -> Option<Answer> {
        Answer::ALL.into_iter().find(|answer| answer.name().eq_ignore_ascii_case(name))
    }
}

/// What the file is sent for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Method {
    /// An event for anyone's calendar, such as a flight or a concert.
    #[default]
    Publish,
    /// An invitation, which wants an answer.
    Request,
    /// The answer of a guest.
    Reply,
    Cancel,
    /// A guest would like another time.
    Counter,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Guest {
    pub address: Address,
    /// None while they have not answered.
    pub answer: Option<Answer>,
    pub optional: bool,
    /// A room or a thing, which is asked like anyone else.
    pub thing: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Every {
    Day,
    Week,
    Month,
    Year,
}

/// How an event comes again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Repeat {
    pub every: Every,
    /// 2 for every other day, week, month or year.
    pub step: u32,
    /// The days of a week, where they are named.
    pub days: Vec<Weekday>,
    pub until: Option<When>,
    pub times: Option<u32>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Event {
    pub uid: String,
    pub sequence: i64,
    pub title: String,
    pub place: String,
    pub text: String,
    /// Where to join it from afar.
    pub link: Option<String>,
    pub start: Option<When>,
    /// For whole days the last one, not the one after it as in the file.
    pub end: Option<When>,
    pub repeat: Option<Repeat>,
    /// The date this is about when it is only one of a series.
    pub instance: Option<When>,
    pub organizer: Option<Address>,
    pub guests: Vec<Guest>,
    pub cancelled: bool,
    /// What a guest wrote along with their answer.
    pub comment: String,
    /// Where it stands in the file.
    lines: Range<usize>,
}

impl Event {
    /// What tells it from every other event, and this version of it from the ones before: a new time asks anew.
    pub fn key(&self) -> String {
        let date = match self.instance {
            None => String::new(),
            Some(When::Day(day)) => day.to_string(),
            Some(When::At(at)) => at.to_string(),
        };
        format!("{} {} {date}", self.uid, self.sequence)
    }

    /// The guest the user is, by any of their addresses.
    pub fn guest(&self, is_me: impl Fn(&str) -> bool) -> Option<&Guest> {
        self.guests.iter().find(|guest| is_me(&guest.address.email))
    }
}

/// A calendar file.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Calendar {
    pub method: Method,
    pub events: Vec<Event>,
    /// The file line by line, unfolded.
    lines: Vec<String>,
    zones: Vec<Range<usize>>,
}

/// `NAME;PARAMETER=VALUE:value`.
#[derive(Debug, Default)]
struct Line {
    name: String,
    params: Vec<(String, String)>,
    value: String,
}

impl Line {
    fn read(line: &str) -> Option<Line> {
        let mut quoted = false;
        let colon = line.char_indices().find(|(_, c)| {
            quoted ^= *c == '"';
            *c == ':' && !quoted
        })?;
        let (head, value) = (&line[..colon.0], &line[colon.0 + 1..]);
        let mut parts = split(head, ';').into_iter();
        let name = parts.next()?.trim().to_ascii_uppercase();
        let params = parts.filter_map(|part| part.split_once('=').map(|(name, value)| (name.trim().to_ascii_uppercase(), uncaret(&value.replace('"', ""))))).collect();
        // `item1.ATTENDEE` groups lines, which means nothing here.
        let name = name.rsplit('.').next().unwrap_or_default().to_string();
        Some(Line { name, params, value: value.trim_end().to_string() })
    }

    fn param(&self, name: &str) -> Option<&str> {
        self.params.iter().find(|(own, _)| own == name).map(|(_, value)| value.as_str())
    }

    /// The value as text, without its escapes.
    fn text(&self) -> String {
        let mut text = String::with_capacity(self.value.len());
        let mut chars = self.value.chars();
        while let Some(c) = chars.next() {
            match c {
                '\\' => match chars.next() {
                    Some('n' | 'N') => text.push('\n'),
                    Some(c) => text.push(c),
                    None => {}
                },
                c => text.push(c),
            }
        }
        text.trim().to_string()
    }

    /// Whom the line is about: `mailto:jan@example.com`, or a place on Apple's server and the address beside it.
    fn address(&self) -> Option<Address> {
        let own = self.value.trim();
        let mail = own.get(..7).filter(|scheme| scheme.eq_ignore_ascii_case("mailto:")).map(|_| &own[7..]);
        let email = mail.or_else(|| self.param("EMAIL")).unwrap_or(own).trim();
        address::valid(email)
            .then(|| Address::new(self.param("CN").unwrap_or_default().trim_matches('\'').trim(), email))
            .map(|address| if address.same(&address.name) { Address::new("", address.email) } else { address })
    }
}

/// Splits outside of quotes.
fn split(text: &str, at: char) -> Vec<&str> {
    let mut quoted = false;
    text.split(move |c| {
        quoted ^= c == '"';
        c == at && !quoted
    })
    .collect()
}

/// `^n`, `^'` and `^^` in a parameter (RFC 6868).
fn uncaret(text: &str) -> String {
    text.replace("^n", "\n").replace("^'", "\"").replace("^^", "^")
}

/// The lines of the file, with those that went on in the next one put together.
fn unfold(text: &str) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for line in text.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        match (line.strip_prefix([' ', '\t']), lines.last_mut()) {
            (Some(more), Some(last)) => last.push_str(more),
            _ if line.trim().is_empty() => {}
            _ => lines.push(line.to_string()),
        }
    }
    lines
}

/// `20261228`, `20261228T140000`.
fn date_time(text: &str) -> Option<(Date, Option<DateTime>)> {
    let digits = |range: Range<usize>| text.get(range).filter(|part| part.bytes().all(|byte| byte.is_ascii_digit()))?.parse::<i16>().ok();
    let date = Date::new(digits(0..4)?, digits(4..6)? as i8, digits(6..8)? as i8).ok()?;
    if text.as_bytes().get(8) != Some(&b'T') {
        return Some((date, None));
    }
    // A leap second is one jiff does not know.
    Some((date, Some(date.at(digits(9..11)?.min(23) as i8, digits(11..13)?.min(59) as i8, digits(13..15).unwrap_or(0).min(59) as i8, 0))))
}

/// `PT1H30M`, `P1D`, `-P2W`, in seconds.
fn duration(text: &str) -> Option<i64> {
    let (sign, text) = match text.trim().strip_prefix('-') {
        Some(rest) => (-1, rest),
        None => (1, text.trim().trim_start_matches('+')),
    };
    let (mut total, mut number) = (0i64, String::new());
    for c in text.strip_prefix('P')?.chars() {
        let unit = match c {
            '0'..='9' => {
                number.push(c);
                continue;
            }
            'T' => continue,
            'W' => 604_800,
            'D' => 86_400,
            'H' => 3600,
            'M' => 60,
            'S' => 1,
            _ => return None,
        };
        total += std::mem::take(&mut number).parse::<i64>().ok()? * unit;
    }
    Some(sign * total)
}

fn weekday(code: &str) -> Option<Weekday> {
    Some(match code {
        "MO" => Weekday::Monday,
        "TU" => Weekday::Tuesday,
        "WE" => Weekday::Wednesday,
        "TH" => Weekday::Thursday,
        "FR" => Weekday::Friday,
        "SA" => Weekday::Saturday,
        "SU" => Weekday::Sunday,
        _ => return None,
    })
}

/// `-1SU` is the last Sunday.
fn ranked(code: &str) -> Option<(i8, Weekday)> {
    let at = code.find(|c: char| c.is_ascii_alphabetic())?;
    Some((code[..at].parse().unwrap_or(0), weekday(&code[at..])?))
}

fn rule(text: &str) -> impl Fn(&str) -> Option<String> + '_ {
    move |name| text.split(';').filter_map(|part| part.split_once('=')).find(|(own, _)| own.eq_ignore_ascii_case(name)).map(|(_, value)| value.trim().to_ascii_uppercase())
}

/// One of the times a year the clocks of a zone change.
#[derive(Debug, Default)]
struct Change {
    from: i32,
    to: i32,
    first: DateTime,
    /// The month, and the day in it when that is a weekday.
    yearly: Option<(i8, Option<(i8, Weekday)>)>,
    until: Option<DateTime>,
    also: Vec<DateTime>,
}

impl Change {
    /// The last time it happened at `at` or before.
    fn before(&self, at: DateTime) -> Option<DateTime> {
        let in_year = |year: i16| {
            let (month, day) = self.yearly?;
            let date = match day {
                Some((nth, weekday)) if nth != 0 => Date::new(year, month, 1).ok()?.nth_weekday_of_month(nth, weekday).ok()?,
                _ => Date::new(year, month, self.first.day()).ok()?,
            };
            Some(date.to_datetime(self.first.time()))
        };
        let yearly = [at.year(), at.year() - 1].into_iter().filter_map(in_year);
        yearly.chain([self.first]).chain(self.also.iter().copied()).filter(|date| *date <= at && *date >= self.first && self.until.is_none_or(|until| *date <= until)).max()
    }
}

/// A zone as the file describes it, for the names no one else knows.
#[derive(Debug, Default)]
struct Zone {
    id: String,
    changes: Vec<Change>,
}

impl Zone {
    fn read(lines: &[String]) -> Zone {
        let mut zone = Zone::default();
        for line in lines.iter().filter_map(|line| Line::read(line)) {
            let offset = || {
                let (sign, digits) = line.value.split_at_checked(1)?;
                let part = |range: Range<usize>| digits.get(range)?.parse::<i32>().ok();
                Some((part(0..2)? * 3600 + part(2..4)? * 60 + part(4..6).unwrap_or(0)) * if sign == "-" { -1 } else { 1 })
            };
            match (line.name.as_str(), line.value.as_str()) {
                ("TZID", id) => zone.id = id.to_string(),
                ("BEGIN", "STANDARD" | "DAYLIGHT") => zone.changes.push(Change::default()),
                _ => {}
            }
            let Some(change) = zone.changes.last_mut() else { continue };
            match line.name.as_str() {
                "TZOFFSETFROM" => change.from = offset().unwrap_or_default(),
                "TZOFFSETTO" => change.to = offset().unwrap_or_default(),
                "DTSTART" => change.first = date_time(&line.value).and_then(|(_, time)| time).unwrap_or_default(),
                "RDATE" => change.also.extend(line.value.split(',').filter_map(|date| date_time(date)?.1)),
                "RRULE" => {
                    let rule = rule(&line.value);
                    let month = rule("BYMONTH").and_then(|month| month.parse().ok()).unwrap_or(change.first.month());
                    change.yearly = Some((month, rule("BYDAY").and_then(|day| ranked(&day))));
                    change.until = rule("UNTIL").and_then(|until| date_time(&until)?.1);
                }
                _ => {}
            }
        }
        zone
    }

    /// How far the clocks there are ahead of UTC when they show `at`, in seconds.
    fn offset(&self, at: DateTime) -> Option<i32> {
        let last = self.changes.iter().filter_map(|change| Some((change.before(at)?, change.to))).max_by_key(|(date, _)| *date);
        last.map(|(_, to)| to).or_else(|| self.changes.iter().min_by_key(|change| change.first).map(|change| change.from))
    }
}

/// The moment a clock in the zone called `id` shows `at`. Without a name it is a clock wherever the user is.
fn moment(at: DateTime, id: Option<&str>, zones: &[Zone]) -> Option<i64> {
    let known = |id: &str| TimeZone::get(id).ok();
    let Some(id) = id else { return Some(at.to_zoned_datetime(TimeZone::system()).ok()?.timestamp().as_second()) };
    // `/example.com/20260101/Europe/Warsaw` has the name everyone knows at its end.
    let tail = || id.rmatch_indices('/').nth(1).and_then(|(slash, _)| known(&id[slash + 1..]));
    let own = |id: &str| zones.iter().find(|zone| zone.id == id).and_then(|zone| zone.offset(at)).and_then(|seconds| Offset::from_seconds(seconds).ok()).map(TimeZone::fixed);
    let common = if id.contains('/') { known(id).or_else(tail) } else { None };
    let zone = common.or_else(|| own(id)).or_else(|| known(id)).unwrap_or_else(TimeZone::system);
    Some(at.to_zoned_datetime(zone).ok()?.timestamp().as_second())
}

fn when(line: &Line, zones: &[Zone]) -> Option<When> {
    let value = line.value.trim();
    let (date, time) = date_time(value)?;
    let Some(time) = time else { return Some(When::Day(date)) };
    if value.ends_with(['Z', 'z']) {
        return Some(When::At(time.to_zoned_datetime(TimeZone::UTC).ok()?.timestamp().as_second()));
    }
    moment(time, line.param("TZID"), zones).map(When::At)
}

fn repeat(text: &str) -> Option<Repeat> {
    let rule = rule(text);
    let every = match rule("FREQ")?.as_str() {
        "DAILY" => Every::Day,
        "WEEKLY" => Every::Week,
        "MONTHLY" => Every::Month,
        "YEARLY" => Every::Year,
        _ => return None,
    };
    let days: Vec<Weekday> = rule("BYDAY").map(|days| days.split(',').filter_map(|day| Some(ranked(day)?.1)).collect()).unwrap_or_default();
    // Every Monday to Friday is often written as something that comes daily.
    let every = if every == Every::Day && !days.is_empty() { Every::Week } else { every };
    let until = rule("UNTIL").and_then(|until| when(&Line { value: until, ..Line::default() }, &[]));
    Some(Repeat {
        every,
        step: rule("INTERVAL").and_then(|step| step.parse().ok()).unwrap_or(1).max(1),
        days: if every == Every::Week { days } else { Vec::new() },
        until,
        times: rule("COUNT").and_then(|times| times.parse().ok()),
    })
}

/// The first address in `text` that leads into a meeting held on the network.
fn meeting(text: &str) -> Option<String> {
    const HALLS: [&str; 9] = ["meet.google.com/", "zoom.us/", "zoom.com/", "teams.microsoft.com/", "teams.live.com/", "webex.com/", "whereby.com/", "meet.jit.si/", "facetime.apple.com/"];
    let ends = |c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"' | '\'' | ')' | ']' | '|');
    text.match_indices("https://")
        .map(|(at, _)| text[at..].split(ends).next().unwrap_or_default().trim_end_matches(['.', ',', ';']))
        .find(|link| {
            HALLS.iter().any(|hall| {
                link.split_once("//")
                    .is_some_and(|(_, rest)| rest.starts_with(hall) || rest.split('/').next().is_some_and(|host| hall.strip_suffix('/').is_some_and(|hall| host.ends_with(&format!(".{hall}")))))
            })
        })
        .map(str::to_string)
}

fn event(lines: &[String], range: Range<usize>, zones: &[Zone]) -> Event {
    let mut event = Event { lines: range.clone(), ..Event::default() };
    let (mut depth, mut lasts, mut address, mut link) = (0, None, None, None);
    for line in lines[range].iter().filter_map(|line| Line::read(line)) {
        // The alarms inside an event have texts and times of their own.
        match line.name.as_str() {
            "BEGIN" => depth += 1,
            "END" => depth -= 1,
            _ if depth > 1 => continue,
            _ => {}
        }
        match line.name.as_str() {
            "UID" => event.uid = line.value.trim().to_string(),
            "SEQUENCE" => event.sequence = line.value.trim().parse().unwrap_or_default(),
            "SUMMARY" => event.title = line.text().replace('\n', " "),
            "LOCATION" => event.place = line.text().replace('\n', ", "),
            "DESCRIPTION" => event.text = line.text(),
            "COMMENT" => event.comment = line.text(),
            "DTSTART" => event.start = when(&line, zones),
            "DTEND" => event.end = when(&line, zones),
            "DURATION" => lasts = duration(&line.value),
            "RECURRENCE-ID" => event.instance = when(&line, zones),
            "RRULE" => event.repeat = repeat(&line.value),
            "STATUS" => event.cancelled = line.value.trim().eq_ignore_ascii_case("CANCELLED"),
            "ORGANIZER" => event.organizer = line.address(),
            "ATTENDEE" => event.guests.extend(line.address().map(|address| Guest {
                address,
                answer: line.param("PARTSTAT").and_then(Answer::named),
                optional: line.param("ROLE").is_some_and(|role| role.eq_ignore_ascii_case("OPT-PARTICIPANT")),
                thing: line.param("CUTYPE").is_some_and(|kind| kind.eq_ignore_ascii_case("ROOM") || kind.eq_ignore_ascii_case("RESOURCE")),
            })),
            "URL" => address = Some(line.value.trim().to_string()),
            "CONFERENCE" | "X-GOOGLE-CONFERENCE" | "X-MICROSOFT-SKYPETEAMSMEETINGURL" | "X-MICROSOFT-ONLINEMEETINGEXTERNALLINK" => {
                link = link.or(Some(line.value.trim().to_string()).filter(|link| link.starts_with("https://")))
            }
            _ => {}
        }
    }
    if event.text.contains("</") || event.text.contains("<br") {
        event.text = html::to_text(&event.text).trim().to_string();
    }
    event.link = link.or_else(|| [event.place.as_str(), address.as_deref().unwrap_or_default(), event.text.as_str()].into_iter().find_map(meeting));
    event.end = match (event.start, event.end, lasts) {
        // The day after the last one, in the file.
        (Some(When::Day(start)), Some(When::Day(end)), _) => Some(When::Day(end.yesterday().unwrap_or(end).max(start))),
        (_, Some(end), _) => Some(end),
        (Some(When::At(start)), None, Some(lasts)) => Some(When::At(start + lasts)),
        (Some(When::Day(start)), None, Some(lasts)) => Some(When::Day(start.checked_add((lasts / 86_400 - 1).max(0).days()).unwrap_or(start))),
        (Some(When::Day(start)), None, None) => Some(When::Day(start)),
        _ => None,
    };
    event
}

impl Calendar {
    pub fn read(bytes: &[u8]) -> Option<Calendar> {
        let text = String::from_utf8_lossy(bytes);
        let lines = unfold(text.trim_start_matches('\u{feff}'));
        let mut calendar = Calendar::default();
        let (mut open, mut events) = (Vec::new(), Vec::new());
        for (at, line) in lines.iter().enumerate() {
            let Some(line) = Line::read(line) else { continue };
            let value = line.value.trim().to_ascii_uppercase();
            match line.name.as_str() {
                "BEGIN" => open.push((value, at)),
                "END" => {
                    let Some((_, from)) = open.iter().rposition(|(kind, _)| *kind == value).map(|depth| open.split_off(depth).swap_remove(0)) else { continue };
                    match value.as_str() {
                        "VEVENT" => events.push(from..at + 1),
                        "VTIMEZONE" => calendar.zones.push(from..at + 1),
                        _ => {}
                    }
                }
                "METHOD" if open.len() == 1 => {
                    calendar.method = match value.as_str() {
                        "REQUEST" => Method::Request,
                        "REPLY" => Method::Reply,
                        "CANCEL" => Method::Cancel,
                        "COUNTER" => Method::Counter,
                        _ => Method::Publish,
                    }
                }
                _ => {}
            }
        }
        let zones: Vec<Zone> = calendar.zones.iter().map(|range| Zone::read(&lines[range.clone()])).collect();
        calendar.events = events.into_iter().map(|range| event(&lines, range, &zones)).filter(|event| event.start.is_some() || calendar.method == Method::Reply).collect();
        calendar.lines = lines;
        (!calendar.events.is_empty()).then_some(calendar)
    }

    /// The event the file is about: the series rather than one date of it.
    pub fn event(&self) -> &Event {
        self.events.iter().find(|event| event.instance.is_none()).unwrap_or(&self.events[0])
    }

    /// What the program of the organizer gets back: which event, and what `me` says to it.
    pub fn answer(&self, me: &Address, answer: Answer, now: i64) -> String {
        const KEPT: [&str; 8] = ["UID", "SEQUENCE", "RECURRENCE-ID", "DTSTART", "DTEND", "DURATION", "SUMMARY", "ORGANIZER"];
        let event = self.event();
        let mut lines = begun(Some("REPLY"));
        lines.extend(self.zones.iter().flat_map(|zone| self.lines[zone.clone()].iter().cloned()));
        lines.push("BEGIN:VEVENT".into());
        lines.push(format!("DTSTAMP:{}", utc(now)));
        lines.extend(self.lines[event.lines.clone()].iter().filter(|line| Line::read(line).is_some_and(|line| KEPT.contains(&line.name.as_str()))).cloned());
        lines.push(attendee(me, answer));
        lines.extend(["END:VEVENT".into(), "END:VCALENDAR".into()]);
        written(&lines)
    }

    /// The file for the user's own calendar: an event like any other, with what they said to it.
    pub fn kept(&self, said: Option<(&Address, Answer)>) -> String {
        let lines = self.lines.iter().filter_map(|text| {
            let Some(line) = Line::read(text) else { return Some(text.clone()) };
            match (line.name.as_str(), said) {
                ("METHOD", _) => None,
                ("ATTENDEE", Some((me, answer))) if line.address().is_some_and(|address| address.same(&me.email)) => Some(attendee(me, answer)),
                _ => Some(text.clone()),
            }
        });
        written(&lines.collect::<Vec<_>>())
    }
}

/// A file with one event, such as one the user makes out of a date in a message.
pub fn made(title: &str, place: &str, text: &str, start: When, end: Option<When>, now: i64) -> String {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).expect("the system has random numbers");
    let id: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    let time = |name: &str, when: When| match when {
        When::Day(day) => format!("{name};VALUE=DATE:{}", day.strftime("%Y%m%d")),
        When::At(at) => format!("{name}:{}", utc(at)),
    };
    let mut lines = begun(None);
    lines.extend(["BEGIN:VEVENT".into(), format!("UID:{id}@betterletter"), format!("DTSTAMP:{}", utc(now)), time("DTSTART", start)]);
    // A day ends with the next one begun.
    lines.extend(end.map(|end| time("DTEND", if let When::Day(day) = end { When::Day(day.tomorrow().unwrap_or(day)) } else { end })));
    for (name, value) in [("SUMMARY", title), ("LOCATION", place), ("DESCRIPTION", text)] {
        if !value.trim().is_empty() {
            lines.push(format!("{name}:{}", escaped(value.trim())));
        }
    }
    lines.extend(["END:VEVENT".into(), "END:VCALENDAR".into()]);
    written(&lines)
}

/// What a calendar file that goes along with a message is for, as the header of its part says it.
pub fn method_of(file: &str) -> Option<&str> {
    file.lines().find_map(|line| line.strip_prefix("METHOD:")).map(str::trim)
}

fn begun(method: Option<&str>) -> Vec<String> {
    let mut lines = vec!["BEGIN:VCALENDAR".to_string(), "PRODID:-//BetterLetter//BetterLetter//EN".into(), "VERSION:2.0".into(), "CALSCALE:GREGORIAN".into()];
    lines.extend(method.map(|method| format!("METHOD:{method}")));
    lines
}

fn attendee(me: &Address, answer: Answer) -> String {
    // A quote cannot stand in a parameter at all.
    let name: String = me.display().chars().filter(|c| *c != '"' && !c.is_control()).collect();
    format!("ATTENDEE;PARTSTAT={};CN=\"{name}\":mailto:{}", answer.name(), me.email)
}

fn utc(at: i64) -> String {
    Timestamp::from_second(at).unwrap_or_default().strftime("%Y%m%dT%H%M%SZ").to_string()
}

fn escaped(text: &str) -> String {
    text.replace('\\', "\\\\").replace(';', "\\;").replace(',', "\\,").replace("\r\n", "\\n").replace(['\r', '\n'], "\\n")
}

/// The lines as a file has them: none longer than 75 bytes.
fn written(lines: &[String]) -> String {
    let mut file = String::new();
    for line in lines {
        let mut left = 75;
        for c in line.chars() {
            if c.len_utf8() > left {
                file.push_str("\r\n ");
                left = 74;
            }
            left -= c.len_utf8();
            file.push(c);
        }
        file.push_str("\r\n");
    }
    file
}

#[cfg(test)]
mod tests {
    use jiff::civil::{Weekday, date};
    use jiff::tz::TimeZone;

    use super::{Answer, Calendar, Every, Method, Repeat, When, duration, made, meeting, method_of};
    use crate::Address;

    fn at(text: &str) -> When {
        When::At(text.parse::<jiff::Timestamp>().unwrap().as_second())
    }

    const GOOGLE: &str = "BEGIN:VCALENDAR\r\nPRODID:-//Google Inc//Google Calendar 70.9054//EN\r\nVERSION:2.0\r\nCALSCALE:GREGORIAN\r\nMETHOD:REQUEST\r\n\
        BEGIN:VTIMEZONE\r\nTZID:Europe/Warsaw\r\nBEGIN:DAYLIGHT\r\nTZOFFSETFROM:+0100\r\nTZOFFSETTO:+0200\r\nTZNAME:CEST\r\nDTSTART:19700329T020000\r\nRRULE:FREQ=YEARLY;BYMONTH=3;BYDAY=-1SU\r\nEND:DAYLIGHT\r\n\
        BEGIN:STANDARD\r\nTZOFFSETFROM:+0200\r\nTZOFFSETTO:+0100\r\nTZNAME:CET\r\nDTSTART:19701025T030000\r\nRRULE:FREQ=YEARLY;BYMONTH=10;BYDAY=-1SU\r\nEND:STANDARD\r\nEND:VTIMEZONE\r\n\
        BEGIN:VEVENT\r\nDTSTART;TZID=Europe/Warsaw:20270112T100000\r\nDTEND;TZID=Europe/Warsaw:20270112T110000\r\nRRULE:FREQ=WEEKLY;INTERVAL=2;BYDAY=TU,TH;UNTIL=20270401T215959Z\r\nDTSTAMP:20261228T090000Z\r\n\
        ORGANIZER;CN=Piotr Wrona:mailto:piotr@example.org\r\nUID:abc123@google.com\r\nATTENDEE;CUTYPE=INDIVIDUAL;ROLE=REQ-PARTICIPANT;PARTSTAT=NEEDS-ACTION;RSVP=\r\n TRUE;CN=anna@example.org;X-NUM-GUESTS=0:mailto:anna@example.org\r\n\
        ATTENDEE;CUTYPE=INDIVIDUAL;ROLE=OPT-PARTICIPANT;PARTSTAT=ACCEPTED;CN=\"Lis, Ewa\":mailto:ewa@example.org\r\nATTENDEE;CUTYPE=RESOURCE;PARTSTAT=ACCEPTED;CN=Sala 2:mailto:sala2@resource.example.org\r\n\
        X-GOOGLE-CONFERENCE:https://meet.google.com/abc-defg-hij\r\nDESCRIPTION:Plan na <b>I kwarta\u{142}</b><br>Prosz\u{119} o uwagi\\, najlepiej dzi\u{15b}.\r\nLOCATION:Warszawa\\, ul. D\u{142}uga 5\r\nSEQUENCE:2\r\nSTATUS:CONFIRMED\r\nSUMMARY:Plan\\; przegl\u{105}d\r\n\
        BEGIN:VALARM\r\nACTION:DISPLAY\r\nDESCRIPTION:This is an event reminder\r\nTRIGGER:-P0DT0H10M0S\r\nEND:VALARM\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";

    #[test]
    fn an_invitation_tells_what_when_where_and_who() {
        let calendar = Calendar::read(GOOGLE.as_bytes()).unwrap();
        let event = calendar.event();
        assert_eq!((calendar.method, event.uid.as_str(), event.sequence), (Method::Request, "abc123@google.com", 2));
        assert_eq!((event.title.as_str(), event.place.as_str()), ("Plan; przegl\u{105}d", "Warszawa, ul. D\u{142}uga 5"));
        assert_eq!(event.text, "Plan na I kwarta\u{142}\nProsz\u{119} o uwagi, najlepiej dzi\u{15b}.");
        assert_eq!((event.start, event.end), (Some(at("2027-01-12T09:00:00Z")), Some(at("2027-01-12T10:00:00Z"))));
        assert_eq!(event.link.as_deref(), Some("https://meet.google.com/abc-defg-hij"));
        assert_eq!(event.organizer, Some(Address::new("Piotr Wrona", "piotr@example.org")));
        assert_eq!(event.repeat, Some(Repeat { every: Every::Week, step: 2, days: vec![Weekday::Tuesday, Weekday::Thursday], until: Some(at("2027-04-01T21:59:59Z")), times: None }));
        let [anna, ewa, room] = event.guests.as_slice() else { panic!("three guests") };
        assert_eq!((anna.address.clone(), anna.answer), (Address::new("", "anna@example.org"), None));
        assert_eq!((ewa.address.name.as_str(), ewa.answer, ewa.optional, ewa.thing), ("Lis, Ewa", Some(Answer::Accepted), true, false));
        assert!(room.thing && !anna.thing && !anna.optional);
        assert_eq!(event.guest(|email| email == "anna@example.org"), Some(anna));
    }

    #[test]
    fn a_zone_only_the_file_knows_counts_as_the_file_says() {
        let zone = "BEGIN:VTIMEZONE\r\nTZID:Central European Standard Time\r\nBEGIN:STANDARD\r\nDTSTART:16010101T030000\r\nTZOFFSETFROM:+0200\r\nTZOFFSETTO:+0100\r\nRRULE:FREQ=YEARLY;INTERVAL=1;BYDAY=-1SU;BYMONTH=10\r\nEND:STANDARD\r\n\
            BEGIN:DAYLIGHT\r\nDTSTART:16010101T020000\r\nTZOFFSETFROM:+0100\r\nTZOFFSETTO:+0200\r\nRRULE:FREQ=YEARLY;INTERVAL=1;BYDAY=-1SU;BYMONTH=3\r\nEND:DAYLIGHT\r\nEND:VTIMEZONE\r\n";
        let start = |time: &str| {
            let file = format!(
                "BEGIN:VCALENDAR\r\nMETHOD:REQUEST\r\n{zone}BEGIN:VEVENT\r\nUID:1\r\nDTSTART;TZID=\"Central European Standard Time\":{time}\r\nDURATION:PT1H30M\r\nEND:VEVENT\r\nEND:VCALENDAR"
            );
            let calendar = Calendar::read(file.as_bytes()).unwrap();
            let event = calendar.event().clone();
            let (Some(When::At(start)), Some(When::At(end))) = (event.start, event.end) else { panic!("a time") };
            assert_eq!(end - start, 5400);
            event.start.unwrap()
        };
        assert_eq!(start("20270112T100000"), at("2027-01-12T09:00:00Z"));
        assert_eq!(start("20270712T100000"), at("2027-07-12T08:00:00Z"));
        // The day of the change itself, before and after it.
        assert_eq!([start("20270328T013000"), start("20270328T040000")], [at("2027-03-28T00:30:00Z"), at("2027-03-28T02:00:00Z")]);
        assert_eq!([start("20271031T013000"), start("20271031T040000")], [at("2027-10-30T23:30:00Z"), at("2027-10-31T03:00:00Z")]);
        let long = "BEGIN:VCALENDAR\nBEGIN:VEVENT\nUID:1\nDTSTART;TZID=/example.com/20260101/America/New_York:20270112T100000\nEND:VEVENT\nEND:VCALENDAR";
        assert_eq!(Calendar::read(long.as_bytes()).unwrap().event().start, Some(at("2027-01-12T15:00:00Z")));
    }

    #[test]
    fn whole_days_end_on_the_last_of_them() {
        let days = |lines: &str| {
            let calendar = Calendar::read(format!("BEGIN:VCALENDAR\nBEGIN:VEVENT\nUID:1\nSUMMARY:Urlop\n{lines}\nEND:VEVENT\nEND:VCALENDAR").as_bytes()).unwrap();
            assert_eq!(calendar.method, Method::Publish);
            (calendar.event().start.unwrap(), calendar.event().end.unwrap())
        };
        let day = |day: i8| When::Day(date(2027, 1, day));
        assert_eq!(days("DTSTART;VALUE=DATE:20270104\nDTEND;VALUE=DATE:20270109"), (day(4), day(8)));
        assert_eq!(days("DTSTART;VALUE=DATE:20270104"), (day(4), day(4)));
        assert_eq!(days("DTSTART;VALUE=DATE:20270104\nDURATION:P2D"), (day(4), day(5)));
        let (evening, zone) = (at("2027-01-05T22:00:00Z"), TimeZone::UTC);
        let When::At(now) = evening else { unreachable!() };
        assert!(day(4).is_past(now, &zone) && !day(5).is_past(now, &zone) && evening.is_past(now, &zone));
        assert_eq!([duration("PT1H30M"), duration("P1W"), duration("-P1DT1M"), duration("1H")], [Some(5400), Some(604_800), Some(-86_460), None]);
    }

    #[test]
    fn an_answer_names_the_event_and_only_the_one_who_answers() {
        let calendar = Calendar::read(GOOGLE.as_bytes()).unwrap();
        let me = Address::new("Anna \"Ania\" Nowak", "anna@example.org");
        let file = calendar.answer(&me, Answer::Tentative, 1_798_450_000);
        assert_eq!(method_of(&file), Some("REPLY"));
        assert!(file.lines().all(|line| line.len() <= 75), "{file}");
        assert!(file.contains("\r\nDTSTART;TZID=Europe/Warsaw:20270112T100000\r\n") && file.contains("BEGIN:VTIMEZONE") && !file.contains("VALARM") && !file.contains("ewa@"), "{file}");
        let back = Calendar::read(file.as_bytes()).unwrap();
        let event = back.event();
        assert_eq!((back.method, event.uid.as_str(), event.sequence, event.start), (Method::Reply, "abc123@google.com", 2, calendar.event().start));
        assert_eq!(event.guests.len(), 1);
        assert_eq!((event.guests[0].address.name.as_str(), event.guests[0].answer), ("Anna Ania Nowak", Some(Answer::Tentative)));
        // For the user's own calendar it is an event with everything in it.
        let own = Calendar::read(calendar.kept(Some((&me, Answer::Accepted))).as_bytes()).unwrap();
        assert_eq!((own.method, own.event().guests.len(), own.event().guests[0].answer), (Method::Publish, 3, Some(Answer::Accepted)));
        assert_eq!(own.event().text, calendar.event().text);
    }

    #[test]
    fn answers_and_cancellations_come_back_from_others() {
        let reply =
            "BEGIN:VCALENDAR\nMETHOD:REPLY\nBEGIN:VEVENT\nUID:1\nATTENDEE;PARTSTAT=declined;CN=Ewa Lis;EMAIL=ewa@example.org:/principals/ewa/\nCOMMENT:Jestem na urlopie\nEND:VEVENT\nEND:VCALENDAR";
        let calendar = Calendar::read(reply.as_bytes()).unwrap();
        let event = calendar.event();
        assert_eq!((calendar.method, event.guests[0].answer, event.comment.as_str()), (Method::Reply, Some(Answer::Declined), "Jestem na urlopie"));
        assert_eq!(event.guests[0].address, Address::new("Ewa Lis", "ewa@example.org"));
        let gone = "BEGIN:VCALENDAR\nMETHOD:CANCEL\nBEGIN:VEVENT\nUID:1\nSTATUS:CANCELLED\nDTSTART:20270112T090000Z\nEND:VEVENT\nEND:VCALENDAR";
        let calendar = Calendar::read(gone.as_bytes()).unwrap();
        assert!(calendar.method == Method::Cancel && calendar.event().cancelled);
        assert_eq!([Calendar::read(b"no calendar"), Calendar::read(b"BEGIN:VCALENDAR\nEND:VCALENDAR")], [None, None]);
    }

    #[test]
    fn an_event_of_ones_own_reads_back_the_same() {
        let text = "Spotkanie; w \\ kawiarni,\nprzy oknie. ".repeat(6);
        let file = made("Kawa, a potem ciasto", "ul. D\u{142}uga 5", &text, at("2027-01-12T09:00:00Z"), Some(at("2027-01-12T10:00:00Z")), 0);
        assert!(file.split("\r\n").all(|line| line.len() <= 75) && method_of(&file).is_none(), "{file}");
        let calendar = Calendar::read(file.as_bytes()).unwrap();
        let event = calendar.event();
        assert_eq!((event.title.as_str(), event.place.as_str(), event.text.as_str()), ("Kawa, a potem ciasto", "ul. D\u{142}uga 5", text.trim()));
        assert_eq!((event.start, event.end), (Some(at("2027-01-12T09:00:00Z")), Some(at("2027-01-12T10:00:00Z"))));
        let day = When::Day(date(2027, 1, 4));
        let calendar = Calendar::read(made("Urlop", "", "", day, Some(day), 0).as_bytes()).unwrap();
        assert_eq!((calendar.event().start, calendar.event().end), (Some(day), Some(day)));
    }

    #[test]
    fn a_meeting_on_the_network_is_found_in_the_words() {
        assert_eq!(meeting("Join: https://us02web.zoom.us/j/123?pwd=a>.").as_deref(), Some("https://us02web.zoom.us/j/123?pwd=a"));
        assert_eq!(meeting("See https://example.org/zoom.us/ and https://teams.microsoft.com/l/meetup-join/x.").as_deref(), Some("https://teams.microsoft.com/l/meetup-join/x"));
        assert_eq!(meeting("https://notzoom.us/j/1"), None);
    }
}
