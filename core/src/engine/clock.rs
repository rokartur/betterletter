//! What happens by itself when its time comes: reminders, sent mail that waits for an answer, junk and trash that are
//! emptied after some days, and lessons for the junk filter.

use std::time::{Duration, Instant};

use super::worker::{Command, Job};
use super::{Event, Inner};
use crate::error::Result;
use crate::html;
use crate::junk;
use crate::model::Role;
use crate::oauth;
use crate::store::{Change, fold};

const DAY: i64 = 24 * 3600;
/// How long an answer may take, and after how long asking for one makes no sense any more.
const PATIENCE: (i64, i64) = (3 * DAY, 14 * DAY);
/// What does not have to be on time is looked at so often.
const NOW_AND_THEN: Duration = Duration::from_secs(10 * 60);

#[derive(Default)]
pub(super) struct Clock {
    looked: Option<Instant>,
}

impl Clock {
    pub fn tick(&mut self, inner: &Inner) {
        if let Err(error) = remind(inner) {
            eprintln!("betterletter: reminders: {error}");
        }
        if self.looked.is_none_or(|looked| looked.elapsed() >= NOW_AND_THEN) {
            self.looked = Some(Instant::now());
            for (what, done) in [("follow-ups", follow_up(inner)), ("emptying", expire(inner)), ("junk filter", learn(inner))] {
                if let Err(error) = done {
                    eprintln!("betterletter: {what}: {error}");
                }
            }
        }
    }
}

fn remind(inner: &Inner) -> Result<()> {
    let due = inner.store.remind_due(oauth::now())?;
    if !due.is_empty() {
        for message in &due {
            if let Some(message) = inner.store.message(*message)? {
                inner.emit(Event::Mail(message.account));
            }
        }
        inner.emit(Event::Reminded(due));
    }
    Ok(())
}

fn follow_up(inner: &Inner) -> Result<()> {
    if !inner.options().follow_up {
        return Ok(());
    }
    let now = oauth::now();
    let (mut raise, mut settle) = (Vec::new(), Vec::new());
    for (id, text) in inner.store.unanswered(now - PATIENCE.1, now - PATIENCE.0)? {
        let Some(message) = inner.store.message(id)? else { continue };
        let Some(account) = inner.store.account(message.account)? else { continue };
        let people = message.to.iter().filter(|to| !account.is_me(&to.email) && !to.email.to_ascii_lowercase().contains("reply")).count();
        if (1..=5).contains(&people) && wants_answer(&text) { raise.push(id) } else { settle.push(id) }
    }
    if !raise.is_empty() || !settle.is_empty() {
        inner.store.follow_up(&raise, &settle, now)?;
        for account in inner.store.accounts()?.iter().filter(|_| !raise.is_empty()) {
            inner.emit(Event::Mail(account.id));
        }
    }
    Ok(())
}

/// Whether a letter asks for something. Only what the user wrote counts, not what they quoted.
pub(super) fn wants_answer(text: &str) -> bool {
    let (own, _) = html::split_quote(text);
    let own = fold(own);
    const ASKING: &[&str] = &[
        "let me know",
        "could you",
        "can you",
        "would you",
        "please send",
        "please confirm",
        "please reply",
        "looking forward to",
        "waiting for",
        "what do you think",
        "daj znac",
        "dajcie znac",
        "prosze o",
        "poprosze o",
        "czekam na",
        "czy mozesz",
        "czy moglbys",
        "czy moglabys",
        "czy moga",
        "co sadzisz",
        "co myslisz",
        "potwierdz",
        "bede wdzieczn",
        "gib mir bescheid",
        "konnten sie",
        "kannst du",
        "pourriez-vous",
        "peux-tu",
    ];
    let question = own.split_whitespace().any(|word| word.trim_end_matches(['"', '\'', ')', '!', '*', '_']).ends_with('?') && !word.contains("://"));
    question || ASKING.iter().any(|phrase| own.contains(phrase))
}

/// Deletes for good what has been in the junk or the trash for as long as the account says.
fn expire(inner: &Inner) -> Result<()> {
    let now = oauth::now();
    for account in inner.store.accounts()? {
        for (role, days) in [(Role::Junk, account.junk_days), (Role::Trash, account.trash_days)] {
            // Nought days means on quitting.
            let Some(days) = days.filter(|days| *days > 0) else { continue };
            let old = inner.store.filed_before(account.id, role, now - i64::from(days) * DAY)?;
            if !old.is_empty() {
                inner.store.change(&old, Change::Delete)?;
                inner.tell(account.id, Command::Do(Job::Push));
                inner.emit(Event::Mail(account.id));
            }
        }
    }
    Ok(())
}

/// The first lessons: the junk that is there already, and as much good mail.
fn learn(inner: &Inner) -> Result<()> {
    if !inner.options().junk.on {
        return Ok(());
    }
    let ((good, bad), _) = inner.store.words(&[])?;
    const LESSONS: u32 = junk::ENOUGH * 10;
    for (as_junk, learnt) in [(true, bad), (false, good)] {
        if learnt < LESSONS {
            // Without any junk there is nothing to tell good mail from.
            let samples = inner.store.samples(as_junk, (LESSONS - learnt).min(50) as usize)?;
            if as_junk && samples.is_empty() && bad == 0 {
                return Ok(());
            }
            inner.learn(&samples, as_junk)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tells_letters_that_wait_for_an_answer() {
        assert!(wants_answer("Cześć,\nczy możesz jutro o 10?\n\nAnna"));
        assert!(wants_answer("Proszę o potwierdzenie terminu."));
        assert!(wants_answer("Let me know what works for you."));
        assert!(!wants_answer("Dzięki, wszystko gra."));
        assert!(!wants_answer("Zobacz https://a.example/?q=1 w wolnej chwili."));
        assert!(!wants_answer("Dzięki!\n\nW dniu 1.12.2026 Jan pisze:\n> Czy możesz jutro?"));
    }
}
