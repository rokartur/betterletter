//! What the user made of the mail: VIPs and blocked senders, smart mailboxes, rules, reminders, and what the junk filter
//! learnt.

use std::collections::HashMap;

use rusqlite::{OptionalExtension as _, Row, params};

use super::ask::{self, Values};
use super::{FOLLOW_UP, REMINDER, Store, ids};
use crate::address::Address;
use crate::category::Category;
use crate::condition::{Conditions, Rule, RuleId, Smart, SmartId};
use crate::error::Result;
use crate::model::{AccountId, Color, MessageId, ThreadId};

/// What the user thinks of a sender.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Sender {
    pub address: Address,
    pub vip: bool,
    pub blocked: bool,
    /// Their pictures load without asking.
    pub trusted: bool,
    /// In the address book of this computer.
    pub known: bool,
    pub category: Option<Category>,
}

/// How often a word was in good mail, and how often in junk.
type Counts = (u32, u32);

/// One thing to change about a sender.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    Vip(bool),
    Blocked(bool),
    Trusted(bool),
    Category(Option<Category>),
}

fn sender(row: &Row<'_>) -> rusqlite::Result<Sender> {
    Ok(Sender {
        address: Address { name: row.get(0)?, email: row.get(1)? },
        vip: row.get(2)?,
        blocked: row.get(3)?,
        trusted: row.get(4)?,
        known: row.get(5)?,
        category: row.get::<_, Option<i64>>(6)?.map(Category::of),
    })
}

const SENDER: &str = "SELECT name, email, vip, blocked, trusted, known, category FROM senders";

impl Store {
    /// What is known of a sender; nothing special about most of them.
    pub fn sender(&self, email: &str) -> Result<Sender> {
        let known = self.read(|db| Ok(db.prepare_cached(&format!("{SENDER} WHERE email = ?1"))?.query_row([email], sender).optional()?))?;
        Ok(known.unwrap_or_else(|| Sender { address: Address::new("", email), ..Sender::default() }))
    }

    /// The senders with a mark of their own, by name: the VIPs, the blocked ones, those whose pictures load.
    pub fn senders(&self) -> Result<Vec<Sender>> {
        self.read(|db| {
            let mut statement = db.prepare_cached(&format!("{SENDER} WHERE vip OR blocked OR trusted OR category IS NOT NULL"))?;
            let mut senders = statement.query_map([], sender)?.collect::<rusqlite::Result<Vec<_>>>()?;
            senders.sort_by_cached_key(|sender| super::fold(sender.address.short()));
            Ok(senders)
        })
    }

    pub fn mark_sender(&self, address: &Address, mark: Mark) -> Result<()> {
        let (column, value) = match mark {
            Mark::Vip(on) => ("vip", Some(on as i64)),
            Mark::Blocked(on) => ("blocked", Some(on as i64)),
            Mark::Trusted(on) => ("trusted", Some(on as i64)),
            Mark::Category(category) => ("category", category.map(|category| category as i64)),
        };
        self.write(|db| {
            db.execute(
                &format!("INSERT INTO senders (email, name, {column}) VALUES (?1, ?2, ?3) ON CONFLICT (email) DO UPDATE SET {column} = excluded.{column}, name = CASE WHEN excluded.name != '' THEN excluded.name ELSE name END"),
                params![address.email, address.name, value],
            )?;
            // A VIP who is blocked would be neither.
            match mark {
                Mark::Vip(true) => db.execute("UPDATE senders SET blocked = 0 WHERE email = ?1", [&address.email])?,
                Mark::Blocked(true) => db.execute("UPDATE senders SET vip = 0 WHERE email = ?1", [&address.email])?,
                Mark::Category(Some(category)) => db.execute("UPDATE messages SET category = ?2 WHERE from_email = ?1 COLLATE NOCASE", params![address.email, category as i64])?,
                _ => 0,
            };
            Ok(())
        })
    }

    /// The people in the address book of this computer and the groups they are in, in place of those known before.
    pub fn set_known(&self, people: &[Address], groups: &[(String, Vec<Address>)]) -> Result<()> {
        self.write(|db| {
            db.execute("UPDATE senders SET known = 0 WHERE known = 1", [])?;
            // Whoever only the address book knew goes with it; no mail makes their `last` more than 0.
            db.execute("DELETE FROM contacts WHERE last = 0", [])?;
            db.execute("DELETE FROM circles", [])?;
            let mut add = db.prepare(
                "INSERT INTO senders (email, name, known) VALUES (?1, ?2, 1) ON CONFLICT (email) DO UPDATE SET known = 1, name = CASE WHEN excluded.name != '' THEN excluded.name ELSE name END",
            )?;
            // People in the address book complete too, behind those the user wrote to.
            let mut meet =
                db.prepare("INSERT INTO contacts (email, name, folded, weight, last) VALUES (?1, ?2, ?3, 10, 0) ON CONFLICT (email) DO UPDATE SET name = excluded.name, folded = excluded.folded")?;
            for address in people.iter().filter(|address| crate::address::valid(&address.email)) {
                add.execute(params![address.email, address.name])?;
                meet.execute(params![address.email, address.name, super::fold(&format!("{} {}", address.name, address.email))])?;
            }
            let mut join = db.prepare("INSERT OR IGNORE INTO circles (name, email) VALUES (?1, ?2)")?;
            for (name, address) in groups.iter().flat_map(|(name, people)| people.iter().map(move |address| (name, address))) {
                join.execute(params![name, address.email])?;
            }
            Ok(())
        })
    }

    /// Offers the address no more while others are typed, until there is mail with it again.
    pub fn forget_contact(&self, email: &str) -> Result<()> {
        self.write(|db| {
            db.execute("DELETE FROM contacts WHERE email = ?1", [email])?;
            Ok(())
        })
    }

    pub fn smarts(&self) -> Result<Vec<Smart>> {
        self.stored("smart", |id, smart: Smart| Smart { id, ..smart })
    }

    pub fn save_smart(&self, smart: &mut Smart) -> Result<()> {
        smart.id = self.keep("smart", smart.id, serde_json::to_string(smart)?)?;
        Ok(())
    }

    pub fn remove_smart(&self, id: SmartId) -> Result<()> {
        self.forget("smart", id)
    }

    pub fn order_smarts(&self, order: &[SmartId]) -> Result<()> {
        self.order("smart", order)
    }

    /// The rules in the order they are asked.
    pub fn rules(&self) -> Result<Vec<Rule>> {
        self.stored("rules", |id, rule: Rule| Rule { id, ..rule })
    }

    pub fn save_rule(&self, rule: &mut Rule) -> Result<()> {
        rule.id = self.keep("rules", rule.id, serde_json::to_string(rule)?)?;
        Ok(())
    }

    pub fn remove_rule(&self, id: RuleId) -> Result<()> {
        self.forget("rules", id)
    }

    pub fn order_rules(&self, order: &[RuleId]) -> Result<()> {
        self.order("rules", order)
    }

    fn stored<T: serde::de::DeserializeOwned>(&self, table: &str, with: impl Fn(i64, T) -> T) -> Result<Vec<T>> {
        self.read(|db| {
            let mut statement = db.prepare_cached(&format!("SELECT id, data FROM {table} ORDER BY position, id"))?;
            let rows = statement.query_map([], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
            // One a newer version wrote is left alone, not lost.
            Ok(rows.into_iter().filter_map(|(id, data)| Some(with(id, serde_json::from_str(&data).ok()?))).collect())
        })
    }

    fn keep(&self, table: &str, id: i64, data: String) -> Result<i64> {
        self.write(|db| {
            if id > 0 && db.execute(&format!("UPDATE {table} SET data = ?2 WHERE id = ?1"), params![id, data])? > 0 {
                return Ok(id);
            }
            db.execute(&format!("INSERT INTO {table} (position, data) VALUES ((SELECT COALESCE(MAX(position), 0) + 1 FROM {table}), ?1)"), [data])?;
            Ok(db.last_insert_rowid())
        })
    }

    fn forget(&self, table: &str, id: i64) -> Result<()> {
        self.write(|db| {
            db.execute(&format!("DELETE FROM {table} WHERE id = ?1"), [id])?;
            Ok(())
        })
    }

    fn order(&self, table: &str, order: &[i64]) -> Result<()> {
        self.write(|db| {
            for (position, id) in order.iter().enumerate() {
                db.execute(&format!("UPDATE {table} SET position = ?2 WHERE id = ?1"), params![id, position as i64])?;
            }
            Ok(())
        })
    }

    /// Those of `messages` that fit `conditions`.
    pub fn fitting(&self, messages: &[MessageId], conditions: &Conditions) -> Result<Vec<MessageId>> {
        let mut values = Values::default();
        let asked = ask::conditions(conditions, &mut values);
        self.read(|db| {
            let mut statement = db.prepare(&format!("SELECT m.id FROM messages m WHERE m.id IN ({}) AND m.deleted = 0 AND {asked}", ids(messages)))?;
            Ok(statement.query_map(rusqlite::params_from_iter(values.0), |row| row.get(0))?.collect::<rusqlite::Result<_>>()?)
        })
    }

    /// Gives lines of the list a colour, as rules do.
    pub fn paint(&self, messages: &[MessageId], color: Option<Color>) -> Result<()> {
        self.write(|db| {
            db.execute(&format!("UPDATE messages SET paint = ?1 WHERE id IN ({})", ids(messages)), [color.map(Color::name)])?;
            Ok(())
        })
    }

    /// Whether answering it by itself would answer a machine or a crowd.
    pub fn is_bulk(&self, message: MessageId) -> Result<bool> {
        self.read(|db| Ok(db.query_row("SELECT bulk FROM messages WHERE id = ?1", [message], |row| row.get(0)).optional()?.unwrap_or(true)))
    }

    /// The user looked at these just now.
    pub fn viewed(&self, messages: &[MessageId], now: i64) -> Result<()> {
        self.write(|db| {
            db.execute(&format!("UPDATE messages SET viewed = ?1 WHERE id IN ({})", ids(messages)), [now])?;
            Ok(())
        })
    }

    /// Every message of a conversation, wherever it is.
    pub fn thread(&self, thread: ThreadId) -> Result<Vec<MessageId>> {
        self.read(|db| {
            let mut statement = db.prepare_cached("SELECT id FROM messages WHERE thread = ?1 AND deleted = 0 ORDER BY date, id")?;
            Ok(statement.query_map([thread], |row| row.get(0))?.collect::<rusqlite::Result<_>>()?)
        })
    }

    /// Brings back what the user wanted to be reminded of by now.
    pub fn remind_due(&self, now: i64) -> Result<Vec<MessageId>> {
        if self.next_reminder()?.is_none_or(|at| at > now) {
            return Ok(Vec::new());
        }
        self.write(|db| {
            let mut statement = db.prepare_cached("UPDATE messages SET raised = remind, why = ?2, remind = NULL WHERE remind <= ?1 AND deleted = 0 RETURNING id")?;
            Ok(statement.query_map(params![now, REMINDER], |row| row.get(0))?.collect::<rusqlite::Result<_>>()?)
        })
    }

    pub fn next_reminder(&self) -> Result<Option<i64>> {
        self.read(|db| Ok(db.prepare_cached("SELECT MIN(remind) FROM messages WHERE remind IS NOT NULL")?.query_row([], |row| row.get(0))?))
    }

    /// Mail the user sent between `from` and `to` that nobody answered and nobody looked into yet, with its text.
    pub fn unanswered(&self, from: i64, to: i64) -> Result<Vec<(MessageId, String)>> {
        self.read(|db| {
            let mut statement = db.prepare_cached(
                "SELECT m.id, b.text FROM messages m JOIN bodies b ON b.message = m.id JOIN folders f ON f.id = m.folder
                 WHERE f.role = 'sent' AND m.settled = 0 AND m.raised IS NULL AND m.deleted = 0 AND m.date BETWEEN ?1 AND ?2
                    AND NOT EXISTS (SELECT 1 FROM messages t WHERE t.thread = m.thread AND t.date > m.date AND t.message_id != m.message_id) LIMIT 100",
            )?;
            Ok(statement.query_map([from, to], |row| Ok((row.get(0)?, row.get(1)?)))?.collect::<rusqlite::Result<_>>()?)
        })
    }

    /// Books what was found out about sent mail: some comes back to the top, about the rest nobody asks again.
    pub fn follow_up(&self, raise: &[MessageId], settle: &[MessageId], now: i64) -> Result<()> {
        self.write(|db| {
            db.execute(&format!("UPDATE messages SET raised = ?1, why = ?2 WHERE id IN ({})", ids(raise)), params![now, FOLLOW_UP])?;
            db.execute(&format!("UPDATE messages SET settled = 1 WHERE id IN ({})", ids(settle)), [])?;
            Ok(())
        })
    }

    pub fn headers(&self, message: MessageId) -> Result<Option<String>> {
        self.read(|db| Ok(db.query_row("SELECT text FROM headers WHERE message = ?1", [message], |row| row.get(0)).optional()?))
    }

    pub fn set_headers(&self, message: MessageId, text: &str) -> Result<()> {
        self.write(|db| {
            db.execute("INSERT OR REPLACE INTO headers (message, text) SELECT id, ?2 FROM messages WHERE id = ?1", params![message, text])?;
            Ok(())
        })
    }

    /// How often each of `words` was in good mail and in junk, and how many messages of both were learnt from.
    pub fn words(&self, words: &[String]) -> Result<(Counts, HashMap<String, Counts>)> {
        self.read(|db| {
            let mut statement = db.prepare_cached("SELECT good, junk FROM words WHERE word = ?1")?;
            let mut count = |word: &str| statement.query_row([word], |row| Ok((row.get(0)?, row.get(1)?))).optional();
            let learnt = count("")?.unwrap_or((0, 0));
            let mut found = HashMap::new();
            for word in words {
                if let Some(counts) = count(word)? {
                    found.insert(word.clone(), counts);
                }
            }
            Ok((learnt, found))
        })
    }

    /// What the junk filter learnt from a message before: true for junk.
    pub fn learnt(&self, message: MessageId) -> Result<Option<bool>> {
        let learnt: i64 = self.read(|db| Ok(db.query_row("SELECT learnt FROM messages WHERE id = ?1", [message], |row| row.get(0)).optional()?.unwrap_or(0)))?;
        Ok((learnt > 0).then_some(learnt == 2))
    }

    /// Books the words of a message as good or as junk, or with `None` takes back what was booked before.
    pub fn learn(&self, message: MessageId, words: &[String], junk: bool, add: bool) -> Result<()> {
        let column = if junk { "junk" } else { "good" };
        self.write(|db| {
            let mut book = db.prepare_cached(&if add {
                format!("INSERT INTO words (word, {column}) VALUES (?1, 1) ON CONFLICT (word) DO UPDATE SET {column} = {column} + 1")
            } else {
                format!("UPDATE words SET {column} = MAX(0, {column} - 1) WHERE word = ?1")
            })?;
            for word in std::iter::once("").chain(words.iter().map(String::as_str)) {
                book.execute([word])?;
            }
            let state = if !add { 0 } else { 1 + junk as i64 };
            db.execute("UPDATE messages SET learnt = ?2 WHERE id = ?1", params![message, state])?;
            Ok(())
        })
    }

    pub fn forget_words(&self) -> Result<()> {
        self.write(|db| {
            db.execute("DELETE FROM words", [])?;
            db.execute("UPDATE messages SET learnt = 0 WHERE learnt != 0", [])?;
            Ok(())
        })
    }

    /// The newest messages the junk filter can start with: what is in the junk, or good mail the user read and kept.
    pub fn samples(&self, junk: bool, limit: usize) -> Result<Vec<MessageId>> {
        let from = if junk {
            "f.role = 'junk' AND m.flags & 128 = 0"
        } else {
            "f.role IN ('inbox', 'archive', 'all') AND m.flags & 1 AND m.flags & 64 = 0 AND NOT EXISTS (SELECT 1 FROM senders s WHERE s.email = m.from_email AND s.blocked)"
        };
        self.read(|db| {
            let mut statement =
                db.prepare(&format!("SELECT m.id FROM messages m JOIN folders f ON f.id = m.folder WHERE {from} AND m.body = 1 AND m.learnt = 0 AND m.deleted = 0 ORDER BY m.date DESC LIMIT ?1"))?;
            Ok(statement.query_map([limit as i64], |row| row.get(0))?.collect::<rusqlite::Result<_>>()?)
        })
    }

    /// Whether the provider's own filter called it junk.
    pub fn is_spam(&self, message: MessageId) -> Result<bool> {
        self.read(|db| Ok(db.query_row("SELECT spam FROM messages WHERE id = ?1", [message], |row| row.get(0)).optional()?.unwrap_or(false)))
    }

    /// What a POP server has that was fetched before, and when.
    pub fn fetched(&self, account: AccountId) -> Result<HashMap<String, i64>> {
        self.read(|db| {
            let mut statement = db.prepare_cached("SELECT uidl, at FROM fetched WHERE account = ?1")?;
            Ok(statement.query_map([account], |row| Ok((row.get(0)?, row.get(1)?)))?.collect::<rusqlite::Result<_>>()?)
        })
    }

    pub fn set_fetched(&self, account: AccountId, uidl: &str, at: i64) -> Result<()> {
        self.write(|db| {
            db.execute("INSERT OR IGNORE INTO fetched (account, uidl, at) VALUES (?1, ?2, ?3)", params![account, uidl, at])?;
            Ok(())
        })
    }

    /// Forgets what the server no longer has.
    pub fn retain_fetched(&self, account: AccountId, there: &[String]) -> Result<()> {
        let there = serde_json::to_string(there)?;
        self.write(|db| {
            db.execute("DELETE FROM fetched WHERE account = ?1 AND uidl NOT IN (SELECT value FROM json_each(?2))", params![account, there])?;
            Ok(())
        })
    }
}
