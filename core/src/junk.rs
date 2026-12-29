//! A junk filter that learns from the user. How often a word was in junk and in good mail gives the odds of a message
//! with it; Fisher's way of joining the odds, as SpamBayes does it, turns them into one number and says when it does not
//! know.

use std::collections::{BTreeSet, HashMap};

use crate::mime::Body;
use crate::model::Message;
use crate::store::fold;

/// Above this a message is junk.
pub const JUNK: f64 = 0.95;
/// So many messages of both kinds have to be learnt from before the filter says anything.
pub const ENOUGH: u32 = 15;

/// Words that say the most count; the rest of a long message only blurs them.
const STRONGEST: usize = 150;
/// Of a message's words so many are looked at.
const MOST: usize = 1200;

/// What the filter sees of a message: its words, who sent it, where its links lead.
pub fn words(message: &Message, body: &Body) -> Vec<String> {
    let mut words = BTreeSet::new();
    for word in split(&message.subject) {
        words.insert(format!("s:{word}"));
    }
    let email = message.from.email.to_lowercase();
    if let Some((_, domain)) = email.rsplit_once('@') {
        words.insert(format!("d:{domain}"));
    }
    words.insert(format!("f:{email}"));
    if message.reply_to.first().is_some_and(|reply| !reply.same(&message.from.email)) {
        words.insert("x:reply-elsewhere".into());
    }
    if message.to.is_empty() {
        words.insert("x:to-nobody".into());
    }
    let letters = message.subject.chars().filter(|c| c.is_alphabetic()).count();
    if letters > 5 && message.subject.chars().filter(|c| c.is_uppercase()).count() * 2 > letters {
        words.insert("x:shouting".into());
    }
    if let Some(html) = &body.html {
        if body.text.trim().len() < 40 && html.contains("<img") {
            words.insert("x:only-pictures".into());
        }
        for host in hosts(html) {
            words.insert(format!("h:{host}"));
        }
    }
    for word in split(&body.text) {
        if words.len() >= MOST {
            break;
        }
        words.insert(word);
    }
    words.into_iter().collect()
}

fn split(text: &str) -> impl Iterator<Item = String> {
    let folded = fold(text);
    let words: Vec<String> = folded
        .split(|c: char| !c.is_alphanumeric() && !matches!(c, '$' | '€' | '%' | '!' | '\''))
        .map(|word| word.trim_matches('\''))
        .filter(|word| (3..=20).contains(&word.chars().count()) || word.contains(['$', '€', '%']))
        .map(str::to_string)
        .collect();
    words.into_iter()
}

/// The hosts the links of a page lead to, without the first part of long names, which is often made up for each letter.
fn hosts(html: &str) -> BTreeSet<String> {
    let mut hosts = BTreeSet::new();
    for (at, _) in html.match_indices("://").take(400) {
        let host: String = html[at + 3..].chars().take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-')).take(80).collect();
        let parts: Vec<&str> = host.split('.').collect();
        if parts.len() >= 2 {
            hosts.insert(parts[parts.len().saturating_sub(3)..].join(".").to_ascii_lowercase());
        }
    }
    hosts
}

/// How likely a message with these words is junk: 0 is good mail, 1 is junk, near a half nobody knows. `learnt` counts
/// the messages of good mail and of junk the words come from.
pub fn score(learnt: (u32, u32), words: &HashMap<String, (u32, u32)>) -> f64 {
    let (good, junk) = (f64::from(learnt.0), f64::from(learnt.1));
    if learnt.0 < ENOUGH || learnt.1 < ENOUGH {
        return 0.5;
    }
    let mut odds: Vec<f64> = words
        .values()
        .filter(|(in_good, in_junk)| in_good + in_junk > 0)
        .map(|(in_good, in_junk)| {
            let (g, j) = (f64::from(*in_good) / good, f64::from(*in_junk) / junk);
            let raw = j / (j + g);
            // A word met once or twice says little yet.
            let count = f64::from(in_good + in_junk);
            (0.45 * 0.5 + count * raw) / (0.45 + count)
        })
        .filter(|odds| (odds - 0.5).abs() >= 0.1)
        .collect();
    odds.sort_by(|a, b| (b - 0.5).abs().total_cmp(&(a - 0.5).abs()));
    odds.truncate(STRONGEST);
    if odds.is_empty() {
        return 0.5;
    }
    let degrees = odds.len() * 2;
    let for_junk = 1.0 - chi_square(-2.0 * odds.iter().map(|odds| (1.0 - odds).ln()).sum::<f64>(), degrees);
    let for_good = 1.0 - chi_square(-2.0 * odds.iter().map(|odds| odds.ln()).sum::<f64>(), degrees);
    (1.0 + for_junk - for_good) / 2.0
}

/// How likely a chi-square value this large is by chance, for an even number of degrees of freedom.
fn chi_square(value: f64, degrees: usize) -> f64 {
    let half = value / 2.0;
    let mut term = (-half).exp();
    let mut sum = term;
    for at in 1..degrees / 2 {
        term *= half / at as f64;
        sum += term;
    }
    sum.min(1.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::address::Address;

    fn letter(from: &str, subject: &str, text: &str) -> Vec<String> {
        let message = Message { from: Address::new("", from), to: vec![Address::new("", "me@example.com")], subject: subject.into(), ..Message::default() };
        words(&message, &Body { text: text.into(), html: None })
    }

    /// Learns from letters and judges another one.
    fn judge(good: &[Vec<String>], junk: &[Vec<String>], asked: &[String]) -> f64 {
        let mut counts: HashMap<String, (u32, u32)> = HashMap::new();
        for word in good.iter().flatten() {
            counts.entry(word.clone()).or_default().0 += 1;
        }
        for word in junk.iter().flatten() {
            counts.entry(word.clone()).or_default().1 += 1;
        }
        let known = asked.iter().filter_map(|word| Some((word.clone(), *counts.get(word)?))).collect();
        score((good.len() as u32, junk.len() as u32), &known)
    }

    #[test]
    fn learns_what_is_junk_and_what_is_not() {
        let good: Vec<_> = (0..20).map(|at| letter("ola@example.com", "Spotkanie w czwartek", &format!("Cześć, przesyłam notatki ze spotkania numer {at}. Do zobaczenia w biurze!"))).collect();
        let junk: Vec<_> = (0..20).map(|at| letter(&format!("win{at}@prize.example"), "You WON 1000000$", "Claim your prize now, dear winner! Transfer fee required, bitcoin accepted.")).collect();
        assert!(judge(&good, &junk, &letter("x@other.example", "Winner", "Dear winner, claim your bitcoin prize now")) > JUNK);
        assert!(judge(&good, &junk, &letter("jan@example.com", "Spotkanie", "Notatki ze spotkania w biurze")) < 0.2);
        let unknown = judge(&good, &junk, &letter("x@third.example", "Zupełnie nowy temat", "Nieznane wyrazy bez historii"));
        assert!((0.3..0.7).contains(&unknown), "{unknown}");
    }

    #[test]
    fn says_nothing_before_it_learnt_enough() {
        let junk = vec![letter("a@prize.example", "Prize", "Claim your prize"); 100];
        assert_eq!(judge(&[], &junk, &letter("a@prize.example", "Prize", "Claim your prize")), 0.5);
    }

    #[test]
    fn sees_where_links_lead_and_what_is_odd() {
        let message = Message { from: Address::new("", "a@b.example"), reply_to: vec![Address::new("", "c@d.example")], subject: "FREE MONEY now".into(), ..Message::default() };
        let words = words(&message, &Body { text: "x".into(), html: Some("<img src=\"https://k83jd.track.bad.example/1.png\">".into()) });
        for expected in ["h:track.bad.example", "x:only-pictures", "x:reply-elsewhere", "x:shouting", "x:to-nobody", "s:free", "d:b.example"] {
            assert!(words.iter().any(|word| word == expected), "{expected}: {words:?}");
        }
    }
}
