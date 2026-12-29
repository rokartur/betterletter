//! What the app reads: the lists, a conversation, the search and the people to write to.

use std::collections::{HashMap, HashSet};

use rusqlite::{Connection, OptionalExtension as _, params};

use super::ask::{self, Values};
use super::{MESSAGE, People, Store, accounts, ids, message, raised};
use crate::address::Address;
use crate::category::Category;
use crate::condition::{Smart, SmartId};
use crate::error::Result;
use crate::model::{Account, AccountId, Addressed, Color, Contact, Conversation, Flags, FolderId, Listing, Message, MessageId, Person, Place, Priority, Role, Seal, Sort, ThreadId};
use crate::query::Query;

/// Lower case without accents, for a search that finds `Wysłane` by `wyslane`.
pub fn fold(text: &str) -> String {
    let mut folded = String::with_capacity(text.len());
    for c in text.chars() {
        if c.is_ascii() {
            folded.push(c.to_ascii_lowercase());
            continue;
        }
        let c = c.to_lowercase().next().unwrap_or(c);
        match c {
            'à'..='å' | 'ā' | 'ă' | 'ą' | 'ǎ' => folded.push('a'),
            'ç' | 'ć' | 'ĉ' | 'ċ' | 'č' => folded.push('c'),
            'ď' | 'đ' | 'ð' => folded.push('d'),
            'è'..='ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' => folded.push('e'),
            'ĝ' | 'ğ' | 'ġ' | 'ģ' => folded.push('g'),
            'ì'..='ï' | 'ĩ' | 'ī' | 'ĭ' | 'į' | 'ı' => folded.push('i'),
            'ķ' => folded.push('k'),
            'ĺ' | 'ļ' | 'ľ' | 'ŀ' | 'ł' => folded.push('l'),
            'ñ' | 'ń' | 'ņ' | 'ň' => folded.push('n'),
            'ò'..='ö' | 'ø' | 'ō' | 'ŏ' | 'ő' => folded.push('o'),
            'ŕ' | 'ŗ' | 'ř' => folded.push('r'),
            'ś' | 'ŝ' | 'ş' | 'š' | 'ș' => folded.push('s'),
            'ţ' | 'ť' | 'ŧ' | 'ț' => folded.push('t'),
            'ù'..='ü' | 'ũ' | 'ū' | 'ŭ' | 'ů' | 'ű' | 'ų' => folded.push('u'),
            'ý' | 'ÿ' => folded.push('y'),
            'ź' | 'ż' | 'ž' => folded.push('z'),
            'ß' => folded.push_str("ss"),
            'æ' => folded.push_str("ae"),
            'œ' => folded.push_str("oe"),
            // Combining marks of decomposed letters, as macOS writes file names.
            '\u{300}'..='\u{36f}' => {}
            c => folded.push(c),
        }
    }
    folded
}

/// The roles whose folders hold what the user threw away.
const THROWN: &str = "SELECT id FROM folders WHERE role IN ('junk', 'trash', 'opened')";
/// The accounts that are on.
const SHOWN: &str = "SELECT id FROM accounts WHERE hidden = 0";

/// What a place holds. None when there is nothing to ask for, as with an empty search.
fn place(db: &Connection, place: &Place, also: &HashSet<MessageId>, values: &mut Values) -> Result<Option<String>> {
    let there = match place {
        Place::Folder(folder) => return Ok(Some(within(db, *folder)?)),
        Place::Several(folders) => {
            let own = folders.iter().map(|folder| within(db, *folder)).collect::<Result<Vec<_>>>()?;
            return Ok((!own.is_empty()).then(|| format!("({})", own.join(" OR "))));
        }
        Place::Role(Role::Inbox) => format!("(m.folder IN (SELECT id FROM folders WHERE role = 'inbox') OR {})", raised_elsewhere("")),
        Place::Role(role) => format!("m.folder IN (SELECT id FROM folders WHERE role = '{}')", role.name()),
        Place::Flagged(color) => {
            let color = color.map(|color| format!(" AND m.flags & 1794 = {}", color.bits().0)).unwrap_or_default();
            format!("m.flags & 2 != 0{color} AND m.folder NOT IN ({THROWN})")
        }
        Place::Vip(None) => "m.from_email COLLATE NOCASE IN (SELECT email FROM senders WHERE vip = 1) AND m.folder IN (SELECT id FROM folders WHERE role = 'inbox')".into(),
        Place::Vip(Some(email)) => {
            values.0.push(email.clone());
            format!("m.from_email = ?{} COLLATE NOCASE AND m.folder IN (SELECT id FROM folders WHERE role = 'inbox')", values.0.len())
        }
        Place::Reminders => "m.remind IS NOT NULL".into(),
        Place::Smart(id) => {
            let Some(smart) = smart(db, *id)? else { return Ok(None) };
            let mut left_out = Vec::new();
            if !smart.trash {
                left_out.extend(["'junk'", "'trash'"]);
            }
            if !smart.sent {
                left_out.push("'sent'");
            }
            // Drafts are not mail yet, and Gmail's views would show everything twice.
            left_out.extend(["'drafts'", "'view'"]);
            format!("{} AND m.folder NOT IN (SELECT id FROM folders WHERE role IN ({}))", ask::conditions(&smart.conditions, values), left_out.join(", "))
        }
        Place::Search { query, scope } => {
            let query = Query::parse(query);
            let Some(asked) = ask::query(&query, true, values) else { return Ok(None) };
            // A place of its own says what is in it, also when it is the trash.
            let within = match &scope.inside {
                Some(inside) => match self::place(db, inside, also, values)? {
                    Some(there) => there,
                    None => return Ok(None),
                },
                None => {
                    let left_out: Vec<&str> = [(scope.junk, "'junk'"), (scope.trash, "'trash'")].iter().filter(|(on, _)| !on).map(|(_, role)| *role).collect();
                    format!("m.folder NOT IN (SELECT id FROM folders WHERE role IN ({}))", left_out.join(", "))
                }
            };
            let mut there = format!("({asked}) AND {within}");
            if !also.is_empty() {
                // A server may understand less than was asked: what can be told here has to fit as well.
                let loose = ask::query(&query, false, values).unwrap_or_default();
                there = format!("({there} OR m.id IN ({}) AND ({loose}) AND {within})", also.iter().map(i64::to_string).collect::<Vec<_>>().join(","));
            }
            match scope.account {
                Some(account) => format!("{there} AND m.account = {account}"),
                None => there,
            }
        }
    };
    Ok(Some(format!("{there} AND m.folder NOT IN (SELECT id FROM folders WHERE role = 'opened') AND m.account IN ({SHOWN})")))
}

/// A folder's messages; an inbox has those too that came back to its top.
fn within(db: &Connection, folder: FolderId) -> Result<String> {
    let inbox: bool = db.prepare_cached("SELECT COUNT(*) FROM folders WHERE id = ?1 AND role = 'inbox'")?.query_row([folder], |row| row.get(0))?;
    let own = format!("m.folder = {folder}");
    Ok(if inbox { format!("({own} OR {})", raised_elsewhere(&format!(" AND m.account = (SELECT account FROM folders WHERE id = {folder})"))) } else { own })
}

/// Reminders of what was filed away, and sent mail that waits for an answer.
fn raised_elsewhere(account: &str) -> String {
    format!("(m.raised IS NOT NULL AND m.folder NOT IN ({THROWN}){account})")
}

fn smart(db: &Connection, id: SmartId) -> Result<Option<Smart>> {
    let data: Option<String> = db.prepare_cached("SELECT data FROM smart WHERE id = ?1")?.query_row([id], |row| row.get(0)).optional()?;
    Ok(data.and_then(|data| serde_json::from_str(&data).ok()))
}

/// The order of a list; the newest first among equals.
fn order(sort: Sort, ascending: bool) -> String {
    let column = match sort {
        Sort::Date => return format!("latest {0}, thread {0}, id {0}", if ascending { "ASC" } else { "DESC" }),
        Sort::From => "fold(CASE WHEN from_name = '' THEN from_email ELSE from_name END)",
        Sort::To => "fold(COALESCE(NULLIF(people ->> '$.to[0].name', ''), people ->> '$.to[0].email', ''))",
        Sort::Subject => "bare(subject)",
        Sort::Size => "size",
        Sort::Flag => "flagged",
        Sort::Unread => "unread",
        Sort::Attachments => "files",
        // Sent mail is called one thing by one server and another by the next, and the app shows one name for it.
        Sort::Mailbox => "(SELECT COALESCE(role, leaf(path, delimiter)) FROM folders WHERE id = folder)",
        Sort::Account => "(SELECT position FROM accounts WHERE id = account)",
        Sort::Priority => "priority",
    };
    format!("{column} {}, latest DESC, thread DESC, id DESC", if ascending { "ASC" } else { "DESC" })
}

/// The lines of what `there` says, a condition over the messages `m` with its `values`. `date` is what a line is sorted
/// by.
fn lines(db: &Connection, there: &str, mut values: Values, date: &str, listing: &Listing, keep: Option<i64>, limit: usize) -> Result<Vec<Conversation>> {
    let accounts = accounts(db)?;
    let filter = if listing.filter.is_on() {
        let own: Vec<Account> = accounts.values().cloned().collect();
        format!("SUM({}) > 0", ask::filter(&listing.filter, &own, &mut values))
    } else {
        "1".into()
    };
    let keep = match keep {
        Some(key) if key < 0 => format!("m.id = {}", -key),
        Some(key) => format!("m.thread = {key}"),
        None => "0".into(),
    };
    let only = match listing.only {
        Some(key) if key < 0 => format!(" AND m.id = {}", -key),
        Some(key) => format!(" AND m.thread = {key}"),
        None => String::new(),
    };
    let group = if listing.single { "m.id" } else { "m.thread" };
    let category = listing.category.map(|category| format!("WHERE category = {} OR kept", category as i64)).unwrap_or_default();
    // SQLite takes the columns beside MAX(…) from the row with the newest date, as long as no other MIN or MAX is
    // there.
    let mut statement = db.prepare_cached(&format!(
        "SELECT thread, account, subject, snippet, date, priority, category, paint, raised, why, size, lines, folder, id, seal FROM (
            SELECT m.thread AS thread, m.account AS account, m.subject AS subject, m.snippet AS snippet, MAX({date}) AS latest, m.date AS date, m.priority AS priority, m.category AS category,
                m.paint AS paint, m.raised AS raised, m.why AS why, m.seal AS seal, SUM(m.size) AS size, GROUP_CONCAT(m.id || ' ' || m.flags || ' ' || m.attachments || ' ' || COALESCE(m.remind, 0)) AS lines,
                m.folder AS folder, m.id AS id, m.from_name AS from_name, m.from_email AS from_email, m.people AS people, SUM(m.flags & 2 != 0) AS flagged, SUM(m.flags & 1 = 0) AS unread,
                SUM(m.attachments) AS files, {keep} AS kept
            FROM messages m WHERE {there}{only} AND m.deleted = 0 AND m.flags & 16 = 0 GROUP BY {group} HAVING {filter} OR {keep}
         ) {category} ORDER BY {} LIMIT {limit}",
        order(listing.sort, listing.ascending)
    ))?;
    let rows = statement.query_map(rusqlite::params_from_iter(values.0), |row| {
        let mut conversation = Conversation {
            thread: row.get(0)?,
            account: row.get(1)?,
            subject: row.get(2)?,
            snippet: row.get(3)?,
            date: row.get(4)?,
            priority: Priority::of(row.get(5)?),
            category: Category::of(row.get(6)?),
            paint: row.get::<_, Option<String>>(7)?.and_then(|name| Color::named(&name)),
            raised: raised(row.get(8)?, row.get(9)?),
            size: row.get::<_, i64>(10)? as u64,
            seal: Seal::of(row.get(14)?),
            ..Conversation::default()
        };
        let mut color = None;
        let latest: MessageId = row.get(13)?;
        for line in row.get::<_, String>(11)?.split(',') {
            let parts: Vec<i64> = line.split(' ').filter_map(|part| part.parse().ok()).collect();
            let [id, flags, files, remind] = parts[..] else { continue };
            let flags = Flags(flags as u32);
            conversation.unread |= !flags.has(Flags::SEEN);
            conversation.draft |= flags.has(Flags::DRAFT);
            conversation.muted |= flags.has(Flags::MUTED);
            conversation.attachments |= files > 0;
            conversation.remind = conversation.remind.max(Some(remind).filter(|at| *at > 0));
            if let Some(own) = flags.color().filter(|_| color.is_none_or(|(known, _)| id > known)) {
                color = Some((id, own));
            }
            if id == latest {
                (conversation.answered, conversation.forwarded) = (flags.has(Flags::ANSWERED), flags.has(Flags::FORWARDED) || flags.has(Flags::REDIRECTED));
            }
            conversation.messages.push(id);
        }
        conversation.color = color.map(|(_, color)| color);
        conversation.single = listing.single.then_some(latest);
        Ok((conversation, row.get::<_, i64>(12)?, latest))
    })?;
    let rows = rows.collect::<rusqlite::Result<Vec<_>>>()?;
    describe(db, &accounts, rows)
}

impl Store {
    /// The lines of a list. `keep` stays listed even when the filter no longer fits it, so that opening an unread
    /// conversation does not take it away under the cursor. `also` are messages a server found for a search.
    pub fn list(&self, listing: &Listing, keep: Option<i64>, also: &HashSet<MessageId>, limit: usize) -> Result<Vec<Conversation>> {
        let found = self.read(|db| {
            let mut values = Values::default();
            // Where nothing comes back to the top, its own date counts.
            let raises = matches!(listing.place, Place::Role(Role::Inbox) | Place::Folder(_) | Place::Several(_) | Place::Vip(_));
            match place(db, &listing.place, also, &mut values)? {
                Some(there) => lines(db, &there, values, if raises { "COALESCE(m.raised, m.date)" } else { "m.date" }, listing, keep, limit),
                None => Ok(Vec::new()),
            }
        })?;
        Ok(found.into_iter().map(|line| self.uncovered(line)).collect())
    }

    /// What the reader shows of a line, the oldest first: the whole conversation, or without the `related` messages of
    /// other mailboxes only those the line stands for, and the drafts.
    pub fn shown(&self, line: &Conversation, place: &Place, related: bool) -> Result<Vec<Message>> {
        let mut messages = self.conversation(line.thread, place)?;
        if let Some(one) = line.single {
            messages.retain(|message| message.id == one);
            if messages.is_empty() {
                // Of two copies of a message the conversation shows only one, which may not be the one of this line.
                messages.extend(self.message(one)?);
            }
        } else if !related {
            messages.retain(|message| line.messages.contains(&message.id) || message.flags.has(Flags::DRAFT));
        }
        Ok(messages)
    }

    /// The same messages of several conversations of a list as lines of their own: what stands under a conversation that
    /// is unfolded there. They go the way the list goes when it is sorted by date, else the newest is first.
    pub fn parts(&self, of: &[&Conversation], listing: &Listing, related: bool) -> Result<HashMap<ThreadId, Vec<Conversation>>> {
        let mut inside = Vec::new();
        for line in of {
            inside.extend(self.shown(line, &listing.place, related)?.iter().map(|message| message.id));
        }
        let mut parts: HashMap<ThreadId, Vec<Conversation>> = HashMap::new();
        if inside.is_empty() {
            return Ok(parts);
        }
        let own = Listing { single: true, ascending: listing.sort == Sort::Date && listing.ascending, ..Listing::of(listing.place.clone()) };
        let there = format!("m.id IN ({})", ids(&inside));
        for part in self.read(|db| lines(db, &there, Values::default(), "m.date", &own, None, inside.len()))? {
            parts.entry(part.thread).or_default().push(self.uncovered(part));
        }
        Ok(parts)
    }

    /// How many unread messages a place has, for the sidebar.
    pub fn count_unread(&self, place: &Place) -> Result<u32> {
        self.read(|db| {
            let mut values = Values::default();
            let Some(there) = self::place(db, place, &HashSet::new(), &mut values)? else { return Ok(0) };
            let mut statement = db.prepare_cached(&format!("SELECT COUNT(DISTINCT m.message_id) FROM messages m WHERE {there} AND m.deleted = 0 AND m.flags & 17 = 0"))?;
            Ok(statement.query_row(rusqlite::params_from_iter(values.0), |row| row.get(0))?)
        })
    }

    /// The colours in use, and how many messages each has.
    pub fn colors(&self) -> Result<Vec<(Color, u32)>> {
        self.read(|db| {
            let mut statement = db.prepare_cached(&format!(
                "SELECT m.flags & 1794, COUNT(DISTINCT m.message_id) FROM messages m WHERE m.flags & 2 != 0 AND m.deleted = 0 AND m.folder NOT IN ({THROWN}) AND m.account IN ({SHOWN}) GROUP BY 1"
            ))?;
            let rows = statement.query_map([], |row| Ok((Flags(row.get(0)?).color().unwrap_or_default(), row.get::<_, u32>(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
            let mut colors: Vec<(Color, u32)> = Vec::new();
            for (color, count) in rows {
                match colors.iter_mut().find(|(own, _)| *own == color) {
                    Some((_, own)) => *own += count,
                    None => colors.push((color, count)),
                }
            }
            colors.sort_unstable();
            Ok(colors)
        })
    }

    /// How many messages wait for their reminder.
    pub fn reminders(&self) -> Result<u32> {
        self.read(|db| Ok(db.prepare_cached("SELECT COUNT(*) FROM messages WHERE remind IS NOT NULL AND deleted = 0")?.query_row([], |row| row.get(0))?))
    }

    /// Unread mail in each category of an inbox.
    pub fn categories(&self, place: &Place) -> Result<[u32; 4]> {
        self.read(|db| {
            let mut values = Values::default();
            let mut counts = [0; 4];
            let Some(there) = self::place(db, place, &HashSet::new(), &mut values)? else { return Ok(counts) };
            let mut statement = db.prepare_cached(&format!("SELECT m.category, COUNT(*) FROM messages m WHERE {there} AND m.deleted = 0 AND m.flags & 17 = 0 GROUP BY 1"))?;
            for row in statement.query_map(rusqlite::params_from_iter(values.0), |row| Ok((row.get::<_, i64>(0)?, row.get::<_, u32>(1)?)))? {
                let (category, count) = row?;
                counts[Category::of(category) as usize] += count;
            }
            Ok(counts)
        })
    }

    /// Every message of a thread, oldest first, each once. What was thrown away shows only where the list shows it.
    pub fn conversation(&self, thread: ThreadId, place: &Place) -> Result<Vec<Message>> {
        self.read(|db| {
            let roles = roles(db)?;
            let mut statement = db.prepare_cached(&format!("SELECT {MESSAGE} FROM messages m WHERE m.thread = ?1 AND m.deleted = 0 AND m.flags & 16 = 0 ORDER BY m.date, m.id"))?;
            let messages = statement.query_map([thread], message)?.collect::<rusqlite::Result<Vec<_>>>()?;
            let here = |message: &Message| match place {
                Place::Folder(folder) => message.folder == *folder,
                Place::Several(folders) => folders.contains(&message.folder),
                Place::Role(role) => roles.get(&message.folder) == Some(role),
                Place::Vip(_) => roles.get(&message.folder) == Some(&Role::Inbox),
                Place::Flagged(_) | Place::Search { .. } | Place::Smart(_) | Place::Reminders => false,
            };
            let thrown = |message: &Message| matches!(roles.get(&message.folder), Some(Role::Junk | Role::Trash));
            let any_here = messages.iter().any(here);
            // Of the copies of one message the listed one counts, then the inbox's, and Gmail's All Mail last.
            let rank = |message: &Message| {
                (
                    !here(message),
                    thrown(message),
                    roles.get(&message.folder).map_or(3, |role| match role {
                        Role::Inbox => 0,
                        Role::All | Role::View => 9,
                        _ => 1,
                    }),
                )
            };
            let mut best: HashMap<&str, &Message> = HashMap::new();
            for message in &messages {
                let own = best.entry(&message.message_id).or_insert(message);
                if rank(message) < rank(own) {
                    *own = message;
                }
            }
            let chosen: HashSet<MessageId> = best.values().map(|message| message.id).collect();
            // In the trash a conversation is what is in the trash; elsewhere it is everything but that.
            let in_trash = any_here && messages.iter().filter(|message| here(message)).all(thrown);
            let only_thrown = messages.iter().all(thrown);
            Ok(messages.iter().filter(|message| chosen.contains(&message.id) && (only_thrown || thrown(message) == in_trash)).cloned().map(|message| self.revealed(message)).collect())
        })
    }

    /// Where the user would put a message: the folder of their own with the rest of its conversation, or with most of the
    /// mail from its sender.
    pub fn usual_folder(&self, message: MessageId) -> Result<Option<FolderId>> {
        self.read(|db| {
            let mut statement = db.prepare_cached(
                "SELECT m.folder FROM messages m JOIN messages own ON own.id = ?1
                 WHERE m.account = own.account AND m.deleted = 0 AND m.folder != own.folder AND (m.thread = own.thread OR own.from_email != '' AND m.from_email = own.from_email COLLATE NOCASE)
                     AND m.folder IN (SELECT id FROM folders WHERE role IS NULL AND selectable = 1)
                 GROUP BY m.folder ORDER BY MAX(m.thread = own.thread) DESC, COUNT(*) DESC, MAX(m.date) DESC LIMIT 1",
            )?;
            Ok(statement.query_row([message], |row| row.get(0)).optional()?)
        })
    }

    /// The people `typed` may mean, those the user writes to most first.
    pub fn contacts(&self, typed: &str, limit: usize) -> Result<Vec<Contact>> {
        let folded = fold(typed.trim()).replace(['%', '_'], "");
        self.read(|db| {
            let mut statement = db.prepare_cached(
                "SELECT name, email, weight, email IN (SELECT email FROM senders WHERE known = 1) FROM contacts WHERE folded LIKE ?1 || '%' OR folded LIKE '% ' || ?1 || '%' OR folded LIKE '%@' || ?1 || '%' OR folded LIKE '%.' || ?1 || '%'
                 ORDER BY weight DESC, last DESC LIMIT ?2",
            )?;
            let row = |row: &rusqlite::Row<'_>| Ok(Contact { address: Address { name: row.get(0)?, email: row.get(1)? }, weight: row.get(2)?, known: row.get(3)? });
            Ok(statement.query_map(params![folded, limit as i64], row)?.collect::<rusqlite::Result<_>>()?)
        })
    }

    /// Whether the user ever wrote to this address: its pictures may load when the settings say so.
    pub fn knows(&self, email: &str) -> Result<bool> {
        self.read(|db| Ok(db.query_row("SELECT COUNT(*) FROM contacts WHERE email = ?1 AND weight >= 20", [email], |row| row.get::<_, i64>(0))? > 0))
    }

    /// Unread messages in every inbox, for the Dock badge.
    pub fn unread(&self) -> Result<u32> {
        let hidden: HashSet<AccountId> = self.accounts()?.into_iter().filter(|account| account.off).map(|account| account.id).collect();
        Ok(self.folders()?.iter().filter(|folder| folder.role == Some(Role::Inbox) && !hidden.contains(&folder.account)).map(|folder| folder.unread).sum())
    }
}

fn roles(db: &Connection) -> Result<HashMap<FolderId, Role>> {
    let mut statement = db.prepare_cached("SELECT id, role FROM folders WHERE role IS NOT NULL")?;
    let rows = statement.query_map([], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows.into_iter().filter_map(|(id, role)| Some((id, Role::named(&role)?))).collect())
}

/// Fills in who takes part in each conversation and how long it is.
fn describe(db: &Connection, accounts: &HashMap<AccountId, Account>, rows: Vec<(Conversation, FolderId, MessageId)>) -> Result<Vec<Conversation>> {
    struct Row {
        id: MessageId,
        message_id: String,
        from: Address,
        flags: Flags,
        thrown: bool,
    }
    let roles = roles(db)?;
    let marked = |column: &str| -> Result<HashSet<String>> {
        let mut statement = db.prepare_cached(&format!("SELECT lower(email) FROM senders WHERE {column} = 1"))?;
        Ok(statement.query_map([], |row| row.get(0))?.collect::<rusqlite::Result<_>>()?)
    };
    let (vips, blocked) = (marked("vip")?, marked("blocked")?);
    let threads: Vec<ThreadId> = rows.iter().map(|(conversation, ..)| conversation.thread).collect();
    let mut inside: HashMap<ThreadId, Vec<Row>> = HashMap::new();
    let mut statement = db.prepare(&format!(
        "SELECT thread, message_id, from_name, from_email, flags, folder, id FROM messages WHERE thread IN ({}) AND deleted = 0 AND flags & 16 = 0 ORDER BY date, id",
        ids(&threads)
    ))?;
    let mut found = statement.query([])?;
    while let Some(row) = found.next()? {
        inside.entry(row.get(0)?).or_default().push(Row {
            id: row.get(6)?,
            message_id: row.get(1)?,
            from: Address { name: row.get(2)?, email: row.get(3)? },
            flags: Flags(row.get(4)?),
            thrown: matches!(roles.get(&row.get(5)?), Some(Role::Junk | Role::Trash)),
        });
    }
    let mut recipients = db.prepare_cached("SELECT people FROM messages WHERE id = ?1")?;
    // The user is who they are in whichever of their accounts a message is.
    let is_me = |address: &Address| accounts.values().any(|account| account.is_me(&address.email));
    rows.into_iter()
        .map(|(mut conversation, folder, latest)| {
            let nobody = Account::default();
            let me = accounts.get(&conversation.account).unwrap_or(&nobody);
            let role = roles.get(&folder);
            let thrown = matches!(role, Some(Role::Junk | Role::Trash));
            let own = |row: &&Row| conversation.single.map_or(row.thrown == thrown, |single| single == row.id);
            let rows: Vec<&Row> = inside.get(&conversation.thread).map(|rows| rows.iter().filter(own).collect()).unwrap_or_default();
            conversation.count = rows.iter().map(|row| row.message_id.as_str()).collect::<HashSet<_>>().len().max(1) as u32;
            // GROUP_CONCAT keeps no order; the ids grow with time closely enough for the newest to be last.
            conversation.messages.sort_unstable();
            conversation.messages.retain(|id| *id != latest);
            conversation.messages.push(latest);
            conversation.outgoing = matches!(role, Some(Role::Sent | Role::Drafts));
            conversation.folder = folder;
            let people: People = serde_json::from_str(&recipients.query_row([latest], |row| row.get::<_, String>(0))?).unwrap_or_default();
            let mine = |addresses: &[Address]| addresses.iter().any(|address| me.is_me(&address.email));
            conversation.addressed = if mine(&people.to) {
                Addressed::To
            } else if mine(&people.cc) {
                Addressed::Cc
            } else {
                Addressed::Else
            };
            conversation.to = people.to.clone();
            conversation.writer = rows.iter().rfind(|row| row.id == latest).or(rows.last()).map(|row| row.from.clone()).unwrap_or_default();
            if conversation.outgoing {
                conversation.people = people.to.into_iter().chain(people.cc).chain(people.bcc).map(|address| Person { me: is_me(&address), address, unread: false }).collect();
                return Ok(conversation);
            }
            conversation.vip = rows.iter().any(|row| vips.contains(&row.from.email.to_lowercase()));
            conversation.blocked = rows.last().is_some_and(|row| blocked.contains(&row.from.email.to_lowercase()));
            for row in rows {
                let unread = !row.flags.has(Flags::SEEN);
                match conversation.people.iter_mut().find(|person| person.address.same(&row.from.email)) {
                    Some(person) => person.unread |= unread,
                    None => conversation.people.push(Person { me: is_me(&row.from), address: row.from.clone(), unread }),
                }
            }
            Ok(conversation)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folding_makes_accents_and_case_not_matter() {
        assert_eq!(fold("Zażółć GĘŚLĄ Jaźń"), "zazolc gesla jazn");
        assert_eq!(fold("Straße Ærø Привет"), "strasse aero привет");
        assert_eq!(fold("Z\u{307}o\u{301}ł"), "zol");
    }
}
