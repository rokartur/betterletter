//! A search as typed: words and conditions such as `from:jan` or `is:unread`, in English and Polish, joined by `OR` and
//! turned round by `NOT` or `-`. The same query runs on this computer, on an IMAP server and in Gmail's own language.

use jiff::civil::Date;
use jiff::{ToSpan as _, ZonedDateTime};

use crate::model::{Color, Priority};
use crate::store::fold;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Term {
    /// Words anywhere in the message, next to each other when they were quoted.
    Text(String),
    /// Words in the text of the message alone.
    Body(String),
    From(String),
    To(String),
    Subject(String),
    /// The name of an attachment.
    File(String),
    Attachment,
    Unread,
    Read,
    Answered,
    Flagged(Option<Color>),
    /// From a VIP.
    Vip,
    Priority(Priority),
    /// Older than the start of this day.
    Before(Date),
    /// Not older than the start of this day.
    After(Date),
    /// From the start of the first day to the end of the second.
    Between(Date, Date),
    /// In bytes.
    Larger(u64),
    Smaller(u64),
    Not(Box<Term>),
    /// One of them is enough.
    Any(Vec<Term>),
}

/// Every term must fit.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Query(pub Vec<Term>);

impl Query {
    pub fn parse(text: &str) -> Query {
        let words = words(text);
        let mut terms: Vec<Term> = Vec::new();
        let (mut not, mut or) = (false, false);
        let mut at = 0;
        while at < words.len() {
            let word = words[at].as_str();
            at += 1;
            match word {
                "AND" | "ORAZ" => continue,
                "NOT" | "NIE" => {
                    not = true;
                    continue;
                }
                "OR" | "LUB" if !terms.is_empty() => {
                    or = true;
                    continue;
                }
                _ => {}
            }
            let bare = word.strip_prefix('-').filter(|rest| rest.starts_with('"') || rest.chars().next().is_some_and(char::is_alphanumeric));
            // `04/02/23 to 04/19/23`: a span of days.
            let span = match words.get(at).map(String::as_str) {
                Some("to" | "do" | "-" | "–") => day(word).zip(words.get(at + 1).and_then(|word| day(word))),
                _ => None,
            };
            let term = match span {
                Some((from, to)) => {
                    at += 2;
                    Some(Term::Between(from.min(to), from.max(to)))
                }
                None => term(bare.unwrap_or(word)),
            };
            let Some(term) = term else { continue };
            let term = if std::mem::take(&mut not) != bare.is_some() { Term::Not(Box::new(term)) } else { term };
            match terms.last_mut() {
                Some(last) if std::mem::take(&mut or) => match last {
                    Term::Any(terms) => terms.push(term),
                    last => *last = Term::Any(vec![last.clone(), term]),
                },
                _ => terms.push(term),
            }
        }
        Query(terms)
    }

    /// IMAP SEARCH keys, each with the string it takes. What IMAP knows nothing of is left out, so a server may find too
    /// much but never too little.
    pub fn criteria(&self) -> Vec<(String, Option<String>)> {
        self.0.iter().flat_map(|term| criteria(term).unwrap_or_default()).collect()
    }

    pub fn gmail(&self) -> String {
        self.0.iter().filter_map(gmail).collect::<Vec<_>>().join(" ")
    }
}

/// One search key; with `None` the server cannot tell.
fn criteria(term: &Term) -> Option<Vec<(String, Option<String>)>> {
    // Dates in IMAP are English whatever the server speaks.
    let date = |date: &Date| date.strftime("%-d-%b-%Y").to_string();
    let next = |date: &Date| date.checked_add(1.day()).unwrap_or(*date);
    let (key, text) = match term {
        Term::Text(text) => ("TEXT".to_string(), Some(text)),
        Term::Body(text) => ("BODY".into(), Some(text)),
        Term::From(text) => ("FROM".into(), Some(text)),
        Term::To(text) => ("TO".into(), Some(text)),
        Term::Subject(text) => ("SUBJECT".into(), Some(text)),
        Term::Unread => ("UNSEEN".into(), None),
        Term::Read => ("SEEN".into(), None),
        Term::Answered => ("ANSWERED".into(), None),
        Term::Flagged(_) => ("FLAGGED".into(), None),
        Term::Before(day) => (format!("BEFORE {}", date(day)), None),
        Term::After(day) => (format!("SINCE {}", date(day)), None),
        Term::Between(from, to) => (format!("(SINCE {} BEFORE {})", date(from), date(&next(to))), None),
        Term::Larger(size) => (format!("LARGER {size}"), None),
        Term::Smaller(size) => (format!("SMALLER {size}"), None),
        Term::Attachment | Term::File(_) | Term::Vip | Term::Priority(_) => return None,
        // The colour is not asked for, so the opposite would leave out flags of other colours.
        Term::Not(inner) if matches!(**inner, Term::Flagged(Some(_))) => return None,
        Term::Not(inner) => {
            let mut keys = criteria(inner)?;
            keys[0].0.insert_str(0, "NOT ");
            return Some(keys);
        }
        Term::Any(terms) => {
            let mut keys: Vec<(String, Option<String>)> = Vec::new();
            for (at, term) in terms.iter().enumerate() {
                let mut own = criteria(term)?;
                if at + 1 < terms.len() {
                    own[0].0.insert_str(0, "OR ");
                }
                keys.extend(own);
            }
            return Some(keys);
        }
    };
    Some(vec![(key, text.cloned())])
}

fn gmail(term: &Term) -> Option<String> {
    let quoted = |text: &str| format!("\"{}\"", text.replace('"', ""));
    let next = |date: &Date| date.checked_add(1.day()).unwrap_or(*date);
    Some(match term {
        Term::Text(text) | Term::Body(text) if text.contains(char::is_whitespace) => quoted(text),
        Term::Text(text) | Term::Body(text) => text.clone(),
        Term::From(text) => format!("from:{}", quoted(text)),
        Term::To(text) => format!("to:{}", quoted(text)),
        Term::Subject(text) => format!("subject:{}", quoted(text)),
        Term::File(name) => format!("filename:{}", quoted(name)),
        Term::Attachment => "has:attachment".into(),
        Term::Unread => "is:unread".into(),
        Term::Read => "is:read".into(),
        Term::Flagged(_) => "is:starred".into(),
        Term::Before(date) => format!("before:{}", date.strftime("%Y/%m/%d")),
        Term::After(date) => format!("after:{}", date.strftime("%Y/%m/%d")),
        Term::Between(from, to) => format!("after:{} before:{}", from.strftime("%Y/%m/%d"), next(to).strftime("%Y/%m/%d")),
        Term::Larger(size) => format!("larger:{size}"),
        Term::Smaller(size) => format!("smaller:{size}"),
        Term::Answered | Term::Vip | Term::Priority(_) => return None,
        Term::Not(inner) if matches!(**inner, Term::Flagged(Some(_))) => return None,
        Term::Not(inner) => format!("-({})", gmail(inner)?),
        Term::Any(terms) => format!("({})", terms.iter().map(gmail).collect::<Option<Vec<_>>>()?.join(" OR ")),
    })
}

/// Splits at spaces outside quotes: `from:jan "plan na jutro"`.
fn words(text: &str) -> Vec<String> {
    let (mut words, mut word, mut quoted) = (Vec::new(), String::new(), false);
    for c in text.chars() {
        match c {
            '"' | '„' | '”' | '“' => {
                quoted = !quoted;
                word.push('"');
            }
            c if c.is_whitespace() && !quoted => words.push(std::mem::take(&mut word)),
            c => word.push(c),
        }
    }
    words.push(word);
    words.retain(|word| !word.is_empty());
    // `priority: high` is `priority:high` with a slip of the finger.
    let mut joined: Vec<String> = Vec::new();
    for word in words {
        match joined.last_mut() {
            Some(last) if last.strip_suffix(':').is_some_and(|key| KEYS.contains(&fold(key.trim_start_matches('-')).as_str())) => last.push_str(&word),
            _ => joined.push(word),
        }
    }
    joined
}

const KEYS: &[&str] = &[
    "from",
    "od",
    "to",
    "do",
    "subject",
    "temat",
    "message",
    "body",
    "tresc",
    "wiadomosc",
    "has",
    "ma",
    "is",
    "jest",
    "before",
    "przed",
    "after",
    "since",
    "po",
    "date",
    "data",
    "on",
    "dnia",
    "priority",
    "priorytet",
    "filename",
    "file",
    "plik",
    "larger",
    "wieksze",
    "smaller",
    "mniejsze",
    "flag",
    "flaga",
];

fn term(word: &str) -> Option<Term> {
    let bare = |text: &str| text.replace('"', "").trim().to_string();
    let text = || Some(bare(word)).filter(|text| text.chars().any(char::is_alphanumeric)).map(Term::Text);
    // A link has a colon too, and so has what someone is still typing.
    let Some((key, value)) = word.split_once(':').map(|(key, value)| (fold(key), bare(value))).filter(|(_, value)| !value.is_empty() && !value.starts_with("//")) else { return text() };
    let folded = fold(&value);
    match (key.as_str(), folded.as_str()) {
        ("from" | "od", _) => Some(Term::From(value)),
        ("to" | "do", _) => Some(Term::To(value)),
        ("subject" | "temat", _) => Some(Term::Subject(value)),
        ("message" | "body" | "tresc" | "wiadomosc", _) => Some(Term::Body(value)),
        ("filename" | "file" | "plik", _) => Some(Term::File(value)),
        ("has" | "ma", kind) if kind.starts_with("attach") || kind.starts_with("zalacz") || kind == "file" || kind == "plik" => Some(Term::Attachment),
        ("is" | "jest", "unread" | "nieprzeczytane") => Some(Term::Unread),
        ("is" | "jest", "read" | "przeczytane") => Some(Term::Read),
        ("is" | "jest", "answered" | "replied" | "odpowiedziane") => Some(Term::Answered),
        ("is" | "jest", "vip") => Some(Term::Vip),
        ("is" | "jest", "starred" | "flagged" | "gwiazdka" | "oznaczone" | "oflagowane") => Some(Term::Flagged(None)),
        ("flag" | "flaga", color) => self::color(color).map(|color| Term::Flagged(Some(color))).or_else(text),
        ("priority" | "priorytet", "high" | "wysoki") => Some(Term::Priority(Priority::High)),
        ("priority" | "priorytet", "low" | "niski") => Some(Term::Priority(Priority::Low)),
        ("priority" | "priorytet", "normal" | "normalny") => Some(Term::Priority(Priority::Normal)),
        ("larger" | "wieksze", _) => size(&folded).map(Term::Larger).or_else(text),
        ("smaller" | "mniejsze", _) => size(&folded).map(Term::Smaller).or_else(text),
        ("before" | "przed", _) => day(&value).map(Term::Before).or_else(text),
        ("after" | "since" | "po", _) => day(&value).map(Term::After).or_else(text),
        ("date" | "data" | "on" | "dnia", _) => span(&value).map(|(from, to)| Term::Between(from, to)).or_else(text),
        _ => text(),
    }
}

fn color(name: &str) -> Option<Color> {
    let polish = match name {
        "czerwona" | "czerwony" => "red",
        "pomaranczowa" | "pomaranczowy" => "orange",
        "zolta" | "zolty" => "yellow",
        "zielona" | "zielony" => "green",
        "niebieska" | "niebieski" => "blue",
        "fioletowa" | "fioletowy" => "purple",
        "szara" | "szary" | "grey" => "gray",
        name => name,
    };
    Color::named(polish)
}

/// `5M`, `200 kb`, `1000`.
fn size(text: &str) -> Option<u64> {
    let digits = text.find(|c: char| !c.is_ascii_digit()).unwrap_or(text.len());
    let unit = match text[digits..].trim() {
        "" | "b" => 1,
        "k" | "kb" => 1 << 10,
        "m" | "mb" => 1 << 20,
        "g" | "gb" => 1 << 30,
        _ => return None,
    };
    text[..digits].parse::<u64>().ok()?.checked_mul(unit)
}

/// One day or two with a dash between them, as in `8/01/21-9/05/21`.
fn span(text: &str) -> Option<(Date, Date)> {
    if let Some(day) = day(text) {
        return Some((day, day));
    }
    let (from, to) = text.split_once(['–', '-']).filter(|(from, to)| !from.contains('-') && !to.contains('-'))?;
    let (from, to) = (day(from.trim())?, day(to.trim())?);
    Some((from.min(to), from.max(to)))
}

/// `2026-12-07`, `2026/12/07`, `7.12.2026`, `7/12/26`, `today` or `yesterday`.
fn day(text: &str) -> Option<Date> {
    match fold(text).as_str() {
        "today" | "dzis" | "dzisiaj" => return Some(ZonedDateTime::now().date()),
        "yesterday" | "wczoraj" => return ZonedDateTime::now().date().yesterday().ok(),
        _ => {}
    }
    let parts: Vec<i16> = text.split(['-', '/', '.']).map(|part| part.parse().ok()).collect::<Option<_>>()?;
    let [first, second, last] = parts[..] else { return None };
    let (year, month, day) = if first > 31 {
        (first, second, last)
    } else if second > 12 {
        // The American way, which only shows when the second number is no month.
        (last, first, second)
    } else {
        (last, second, first)
    };
    let year = if (0..100).contains(&year) { 2000 + year } else { year };
    Date::new(year, month.try_into().ok()?, day.try_into().ok()?).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(text: &str) -> Term {
        Term::Text(text.into())
    }

    #[test]
    fn reads_operators_in_both_languages() {
        let query = Query::parse("faktura \"plan na jutro\" od:Jan has:attachment is:unread temat:\"nowe zamówienie\" przed:1.02.2026 after:2026-01-01");
        assert_eq!(
            query.0,
            [
                text("faktura"),
                text("plan na jutro"),
                Term::From("Jan".into()),
                Term::Attachment,
                Term::Unread,
                Term::Subject("nowe zamówienie".into()),
                Term::Before(Date::constant(2026, 2, 1)),
                Term::After(Date::constant(2026, 1, 1)),
            ]
        );
        assert_eq!(query.gmail(), "faktura \"plan na jutro\" from:\"Jan\" has:attachment is:unread subject:\"nowe zamówienie\" before:2026/02/01 after:2026/01/01");
        let criteria = query.criteria();
        assert_eq!(criteria.iter().map(|(key, _)| key.as_str()).collect::<Vec<_>>(), ["TEXT", "TEXT", "FROM", "UNSEEN", "SUBJECT", "BEFORE 1-Feb-2026", "SINCE 1-Jan-2026"]);
        assert_eq!(criteria[2].1.as_deref(), Some("Jan"));
    }

    #[test]
    fn what_is_no_operator_is_text() {
        assert_eq!(Query::parse("https://a.pl from: is:nic przed:jutro").0, [text("https://a.pl"), Term::From("is:nic".into()), text("przed:jutro")]);
        assert_eq!(Query::parse(" \" ( * "), Query::default());
        assert_eq!(Query::parse("e-mail -").0, [text("e-mail")]);
    }

    #[test]
    fn words_are_joined_and_turned_round() {
        let query = Query::parse("faktura OR paragon LUB rachunek -od:sklep NOT is:unread AND Gdynia");
        assert_eq!(query.0, [Term::Any(vec![text("faktura"), text("paragon"), text("rachunek")]), Term::Not(Box::new(Term::From("sklep".into()))), Term::Not(Box::new(Term::Unread)), text("Gdynia")]);
        let keys: Vec<String> = query.criteria().into_iter().map(|(key, text)| text.map_or(key.clone(), |text| format!("{key} {text}"))).collect();
        assert_eq!(keys, ["OR TEXT faktura", "OR TEXT paragon", "TEXT rachunek", "NOT FROM sklep", "NOT UNSEEN", "TEXT Gdynia"]);
        assert_eq!(query.gmail(), "(faktura OR paragon OR rachunek) -(from:\"sklep\") -(is:unread) Gdynia");
        // The word in small letters is a word.
        assert_eq!(Query::parse("to or not").0, [text("to"), text("or"), text("not")]);
    }

    #[test]
    fn days_and_spans_of_days_read_as_people_write_them() {
        let (first, last) = (Date::constant(2023, 4, 2), Date::constant(2023, 4, 19));
        assert_eq!(Query::parse("2.04.2023 to 19.04.2023").0, [Term::Between(first, last)]);
        assert_eq!(Query::parse("data:2/04/23-19/04/23").0, [Term::Between(first, last)]);
        assert_eq!(Query::parse("date:4/19/23").0, [Term::Between(last, last)]);
        assert_eq!(Query::parse("date:2023-04-19").criteria(), [("(SINCE 19-Apr-2023 BEFORE 20-Apr-2023)".to_string(), None)]);
        let today = ZonedDateTime::now().date();
        assert_eq!(Query::parse("data:dziś").0, [Term::Between(today, today)]);
    }

    #[test]
    fn priority_size_and_colour_have_words_of_their_own() {
        assert_eq!(Query::parse("priority: high").0, [Term::Priority(Priority::High)]);
        assert_eq!(Query::parse("larger:5M mniejsze:200kb").0, [Term::Larger(5 << 20), Term::Smaller(200 << 10)]);
        assert_eq!(Query::parse("flaga:zielona is:flagged jest:vip").0, [Term::Flagged(Some(Color::Green)), Term::Flagged(None), Term::Vip]);
        // The server is asked for every flag; which colour it has is seen here.
        assert_eq!(Query::parse("flag:green -flag:red is:vip").criteria(), [("FLAGGED".to_string(), None)]);
    }
}
