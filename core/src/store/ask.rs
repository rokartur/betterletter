//! Questions to the store in SQL: what a search, a smart mailbox, a rule or a filter asks of the row `m` of a message.

use jiff::ToSpan as _;
use jiff::civil::Date;

use super::fold;
use crate::condition::{Condition, Conditions, Test, What};
use crate::model::{Account, Color, Filter, Priority};
use crate::query::{Query, Term};

/// The texts bound to `?1`, `?2`… of a statement, in order.
#[derive(Debug, Default)]
pub(super) struct Values(pub Vec<String>);

impl Values {
    fn bind(&mut self, value: impl Into<String>) -> String {
        self.0.push(value.into());
        format!("?{}", self.0.len())
    }
}

const DAY: i64 = 86_400;

/// The first second of a day here.
pub(super) fn midnight(date: Date) -> i64 {
    date.to_zoned_datetime(jiff::tz::TimeZone::system()).map_or(0, |start| start.timestamp().as_second())
}

const FROM: [&str; 2] = ["fold(m.from_name)", "fold(m.from_email)"];

/// Whether any of `columns` holds the text.
fn holds(columns: &[&str], text: &str, values: &mut Values) -> String {
    let value = values.bind(fold(text));
    format!("({})", columns.iter().map(|column| format!("instr({column}, {value}) > 0")).collect::<Vec<_>>().join(" OR "))
}

/// Whether someone under `keys` of the people has a name or an address that fits `fits`.
fn anyone(keys: &[&str], fits: impl Fn(&str) -> String) -> String {
    let own = keys.iter().map(|key| format!("EXISTS (SELECT 1 FROM json_each(m.people, '$.{key}') p WHERE {} OR {})", fits("fold(p.value ->> 'name')"), fits("fold(p.value ->> 'email')")));
    format!("({})", own.collect::<Vec<_>>().join(" OR "))
}

/// Words for the text index: every one must be there in this order, the last one maybe not typed to its end. None when
/// there is nothing to look for.
fn phrase(column: &str, text: &str) -> Option<String> {
    let folded = fold(text);
    // The index splits words the same way: at everything that is not a letter or a digit.
    let words: Vec<&str> = folded.split(|c: char| !c.is_alphanumeric()).filter(|word| !word.is_empty()).collect();
    (!words.is_empty()).then(|| format!("{column}\"{}\" *", words.join(" ")))
}

fn found(phrase: &str, values: &mut Values) -> String {
    let value = values.bind(phrase);
    format!("m.id IN (SELECT rowid FROM search WHERE search MATCH {value})")
}

const VIP: &str = "m.from_email COLLATE NOCASE IN (SELECT email FROM senders WHERE vip = 1)";

fn flagged(color: Option<Color>) -> String {
    match color {
        // Seven is no colour, so it counts as red.
        Some(Color::Red) => "m.flags & 1794 IN (2, 1794)".into(),
        Some(color) => format!("m.flags & 1794 = {}", color.bits().0),
        None => "m.flags & 2 != 0".into(),
    }
}

/// A search. When not `strict` it lets through what only the text of a message could tell: for messages a server found
/// and whose text is not here.
pub(super) fn query(query: &Query, strict: bool, values: &mut Values) -> Option<String> {
    let mut conditions = Vec::new();
    let mut words = Vec::new();
    for own in &query.0 {
        match own {
            // Plain words go to the index together, which finds them faster than one after another.
            Term::Text(text) => words.extend(phrase("", text)),
            Term::Body(text) => words.extend(phrase("body : ", text)),
            Term::Subject(text) => words.extend(phrase("subject : ", text)),
            other => conditions.extend(term(other, strict, values)),
        }
    }
    let empty = conditions.is_empty() && words.is_empty();
    if strict && !words.is_empty() {
        conditions.push(found(&words.join(" AND "), values));
    }
    (!empty).then(|| if conditions.is_empty() { "1".into() } else { conditions.join(" AND ") })
}

fn term(term: &Term, strict: bool, values: &mut Values) -> Option<String> {
    Some(match term {
        Term::Text(_) | Term::Body(_) | Term::Subject(_) if !strict => "1".into(),
        Term::Text(text) => found(&phrase("", text)?, values),
        Term::Body(text) => found(&phrase("body : ", text)?, values),
        Term::Subject(text) => found(&phrase("subject : ", text)?, values),
        Term::From(text) => holds(&FROM, text, values),
        Term::To(text) => {
            let value = values.bind(fold(text));
            anyone(&["to", "cc", "bcc"], |column| format!("instr({column}, {value}) > 0"))
        }
        Term::File(name) => {
            let value = values.bind(fold(name));
            format!("EXISTS (SELECT 1 FROM attachments a WHERE a.message = m.id AND a.inline = 0 AND instr(fold(a.name), {value}) > 0)")
        }
        Term::Attachment => "m.attachments > 0".into(),
        Term::Unread => "m.flags & 1 = 0".into(),
        Term::Read => "m.flags & 1 != 0".into(),
        Term::Answered => "m.flags & 4 != 0".into(),
        Term::Flagged(color) => flagged(*color),
        Term::Vip => VIP.into(),
        Term::Priority(priority) => format!("m.priority = {}", *priority as i64),
        Term::Before(date) => format!("m.date < {}", midnight(*date)),
        Term::After(date) => format!("m.date >= {}", midnight(*date)),
        Term::Between(from, to) => format!("m.date >= {} AND m.date < {}", midnight(*from), midnight(to.checked_add(1.day()).unwrap_or(*to))),
        Term::Larger(size) => format!("m.size > {size}"),
        Term::Smaller(size) => format!("m.size < {size}"),
        // Without the text nobody can say that it lacks a word.
        Term::Not(inner) if !strict && matches!(**inner, Term::Text(_) | Term::Body(_) | Term::Subject(_)) => "1".into(),
        Term::Not(inner) => format!("NOT ({})", self::term(inner, strict, values)?),
        Term::Any(terms) => {
            let own: Vec<String> = terms.iter().filter_map(|own| self::term(own, strict, values)).map(|own| format!("({own})")).collect();
            (!own.is_empty()).then(|| format!("({})", own.join(" OR ")))?
        }
    })
}

/// What a rule or a smart mailbox asks. Conditions that are not complete ask nothing; without any nothing fits.
pub(super) fn conditions(conditions: &Conditions, values: &mut Values) -> String {
    let own: Vec<String> = conditions.list.iter().filter(|condition| condition.is_complete()).map(|own| format!("({})", condition(own, values))).collect();
    if own.is_empty() { "0".into() } else { format!("({})", own.join(if conditions.all { " AND " } else { " OR " })) }
}

fn condition(condition: &Condition, values: &mut Values) -> String {
    let Condition { what, test, value } = condition;
    let (test, value) = (*test, value.trim());
    let number = value.parse::<i64>().unwrap_or(0);
    // Two questions out of three are the opposite of another one.
    let (question, turned) = match test {
        Test::Lacks => (Test::Contains, true),
        Test::IsNot => (Test::Is, true),
        Test::No => (Test::Yes, true),
        other => (other, false),
    };
    let mut compare = |columns: &[&str], text: &str| {
        let value = values.bind(fold(text));
        let own = columns.iter().map(|column| fits(question, column, &value));
        format!("({})", own.collect::<Vec<_>>().join(" OR "))
    };
    let people = |keys: &[&str], values: &mut Values| {
        let value = values.bind(fold(value));
        anyone(keys, |column| fits(question, column, &value))
    };
    let sql = match what {
        What::From => compare(&FROM, value),
        What::Subject => compare(&["fold(m.subject)"], value),
        What::List => compare(&["fold(m.list)"], value),
        What::To => people(&["to"], values),
        What::Cc => people(&["cc"], values),
        What::Recipient => people(&["to", "cc", "bcc"], values),
        What::Content if question == Test::Contains => phrase("body : ", value).map_or("0".into(), |words| found(&words, values)),
        What::Content => {
            let value = values.bind(fold(value));
            format!("EXISTS (SELECT 1 FROM bodies b WHERE b.message = m.id AND {})", fits(question, "fold(b.text)", &value))
        }
        What::Message => query(&Query::parse(value), true, values).unwrap_or("0".into()),
        What::Header => {
            let (name, text) = value.split_once(':').unwrap_or((value, ""));
            let (name, text) = (values.bind(name.trim()), values.bind(fold(text.trim())));
            format!("EXISTS (SELECT 1 FROM headers h WHERE h.message = m.id AND {})", fits(question, &format!("header(h.text, {name})"), &text))
        }
        What::FileName => {
            let value = values.bind(fold(value));
            format!("EXISTS (SELECT 1 FROM attachments a WHERE a.message = m.id AND a.inline = 0 AND {})", fits(question, "fold(a.name)", &value))
        }
        // `pdf` is the end of a name as well as the end of `application/pdf`.
        What::FileKind => {
            let kind = values.bind(fold(value.trim_start_matches('.')));
            let own = ["fold(a.mime)", "fold(replace(a.name, rtrim(a.name, replace(a.name, '.', '')), ''))"].map(|column| fits(question, column, &kind));
            format!("EXISTS (SELECT 1 FROM attachments a WHERE a.message = m.id AND a.inline = 0 AND ({}))", own.join(" OR "))
        }
        What::Date | What::Viewed => {
            let column = if *what == What::Date { "m.date" } else { "COALESCE(m.viewed, 0)" };
            // `Within 1 day` is today, from midnight on.
            let start = midnight(jiff::ZonedDateTime::now().date()) - (number - 1).max(0) * DAY;
            if test == Test::Beyond { format!("{column} < {start}") } else { format!("{column} >= {start}") }
        }
        What::Size => format!("m.size {} {}", if test == Test::Below { "<" } else { ">" }, number.saturating_mul(1 << 20)),
        What::Account => format!("m.account = {number}"),
        What::Folder => format!("m.folder = {number}"),
        What::Attachments => "m.attachments > 0".into(),
        What::Priority => {
            let priority = match value {
                "high" => Priority::High,
                "low" => Priority::Low,
                _ => Priority::Normal,
            };
            format!("m.priority = {}", priority as i64)
        }
        What::Flag => flagged(Color::named(value)),
        What::Category => format!("m.category = {}", crate::category::Category::named(value).unwrap_or_default() as i64),
        What::Unread => "m.flags & 1 = 0".into(),
        What::Answered => "m.flags & 4 != 0".into(),
        What::Forwarded => "m.flags & 32 != 0".into(),
        What::Junk => "m.flags & 64 != 0 OR m.folder IN (SELECT id FROM folders WHERE role = 'junk')".into(),
        // PGP is neither checked nor opened here, but its messages can be told.
        What::Signed => "m.seal IN (1, 2) OR instr(COALESCE(m.structure, ''), 'multipart/signed') > 0".into(),
        What::Encrypted => "m.seal = 3 OR instr(COALESCE(m.structure, ''), 'multipart/encrypted') > 0".into(),
        What::Vip => VIP.into(),
        What::Known => "m.from_email COLLATE NOCASE IN (SELECT email FROM senders WHERE known = 1)".into(),
        What::Group => format!("m.from_email COLLATE NOCASE IN (SELECT email FROM circles WHERE name = {})", values.bind(value.to_string())),
        What::Met => "m.from_email COLLATE NOCASE IN (SELECT email FROM contacts WHERE weight >= 20)".into(),
        What::FullName => {
            let own = "(SELECT fold(a.data ->> 'name') FROM accounts a WHERE a.id = m.account)";
            let named = ["to", "cc"].map(|key| format!("EXISTS (SELECT 1 FROM json_each(m.people, '$.{key}') p WHERE fold(p.value ->> 'name') = {own})"));
            format!("{own} != '' AND ({})", named.join(" OR "))
        }
        What::Every => "1".into(),
    };
    if turned { format!("NOT ({sql})") } else { sql }
}

fn fits(test: Test, column: &str, value: &str) -> String {
    match test {
        Test::Begins => format!("substr({column}, 1, length({value})) = {value}"),
        Test::Ends => format!("substr({column}, -length({value})) = {value}"),
        Test::Is => format!("{column} = {value}"),
        _ => format!("instr({column}, {value}) > 0"),
    }
}

/// What the filter of a list lets through.
pub(super) fn filter(filter: &Filter, accounts: &[Account], values: &mut Values) -> String {
    let mut conditions: Vec<String> = Vec::new();
    let mut when = |on: bool, condition: &str| {
        if on {
            conditions.push(condition.to_string());
        }
    };
    when(filter.unread, "m.flags & 1 = 0");
    when(filter.flagged, "m.flags & 2 != 0");
    when(filter.attachments, "m.attachments > 0");
    when(filter.vip, VIP);
    when(filter.today, &format!("m.date >= {}", midnight(jiff::ZonedDateTime::now().date())));
    if !filter.accounts.is_empty() {
        when(true, &format!("m.account IN ({})", super::ids(&filter.accounts)));
    }
    let mut mine = |keys: &[&str]| {
        let own = accounts.iter().map(|account| {
            let emails: Vec<String> = account.identities().iter().map(|own| values.bind(own.email.to_lowercase())).collect();
            let there = keys.iter().map(|key| format!("EXISTS (SELECT 1 FROM json_each(m.people, '$.{key}') p WHERE lower(p.value ->> 'email') IN ({}))", emails.join(", ")));
            format!("m.account = {} AND ({})", account.id, there.collect::<Vec<_>>().join(" OR "))
        });
        format!("({})", own.collect::<Vec<_>>().join(" OR "))
    };
    let mut addressed = Vec::new();
    if filter.to_me && !accounts.is_empty() {
        addressed.push(mine(&["to"]));
    }
    if filter.cc_me && !accounts.is_empty() {
        addressed.push(mine(&["cc"]));
    }
    // To me and copied to me together mean either.
    if !addressed.is_empty() {
        conditions.push(format!("({})", addressed.join(" OR ")));
    }
    if conditions.is_empty() { "1".into() } else { conditions.join(" AND ") }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asked(text: &str, strict: bool) -> (Option<String>, Vec<String>) {
        let mut values = Values::default();
        let sql = query(&Query::parse(text), strict, &mut values);
        (sql, values.0)
    }

    #[test]
    fn a_query_becomes_words_and_conditions() {
        let (sql, values) = asked("faktura \"plan na jutro\" od:jan has:attachment is:unread temat:Zamówienie", true);
        assert_eq!(
            sql.unwrap(),
            "(instr(fold(m.from_name), ?1) > 0 OR instr(fold(m.from_email), ?1) > 0) AND m.attachments > 0 AND m.flags & 1 = 0 AND m.id IN (SELECT rowid FROM search WHERE search MATCH ?2)"
        );
        assert_eq!(values, ["jan", "\"faktura\" * AND \"plan na jutro\" * AND subject : \"zamowienie\" *"]);
        assert_eq!(asked("https://a.pl", true).1, ["\"https a pl\" *"]);
        assert_eq!(asked(" \" ( * ", true).0, None);
    }

    #[test]
    fn what_a_server_found_only_has_to_fit_what_can_be_seen_here() {
        let (sql, values) = asked("faktura -gratis is:unread flag:green", false);
        assert_eq!((sql.unwrap().as_str(), values.len()), ("1 AND m.flags & 1 = 0 AND m.flags & 1794 = 770", 0));
        assert_eq!(asked("faktura", false).0.as_deref(), Some("1"));
    }

    #[test]
    fn conditions_that_are_not_complete_ask_nothing() {
        let mut values = Values::default();
        let mut own = Conditions { all: true, list: vec![Condition::new(What::Subject, Test::Contains, " ")] };
        assert_eq!(conditions(&own, &mut values), "0");
        own.list.push(Condition::new(What::Subject, Test::IsNot, "Ślub"));
        own.list.push(Condition::new(What::Every, Test::Yes, ""));
        assert_eq!(conditions(&own, &mut values), "((NOT ((fold(m.subject) = ?1))) AND (1))");
        assert_eq!(values.0, ["slub"]);
    }
}
