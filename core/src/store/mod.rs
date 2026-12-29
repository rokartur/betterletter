//! The local copy of the mail, in SQLite. Everything the app shows comes from here; the sync engine keeps it in step
//! with the servers.
//!
//! A message row holds two states: `folder`, `flags` and `deleted` are what the user sees and wants, `server_folder`,
//! `uid` and `server_flags` are what the server was last known to have. A change writes only the first, at once and
//! offline too; the engine then makes the server agree. An undo writes the first back and needs nothing else.

mod ask;
mod drafts;
mod list;
mod marks;
mod seals;

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use rusqlite::functions::FunctionFlags;
use rusqlite::{Connection, OptionalExtension as _, Row, Transaction, TransactionBehavior, params};
use sha2::{Digest as _, Sha256};

use crate::address::Address;
use crate::category::{self, Category};
use crate::error::{Error, Reason, Result};
use crate::html;
use crate::imap::structure::Part;
use crate::imap::utf7;
use crate::mime::{self, Attachment, Body, Headers, Unsubscribe};
use crate::model::{Account, AccountId, AttachmentId, BodyState, Color, File, Flags, Folder, FolderId, Message, MessageId, Priority, Raise, Role, Seal, ThreadId};
use crate::smime;

pub use list::fold;
pub use marks::{Mark, Sender};
pub(crate) use seals::{Inside, Read};
pub use seals::{Opened, Signed, Standing};

pub struct Store {
    path: PathBuf,
    writer: Mutex<Connection>,
    readers: Mutex<Vec<Connection>>,
    table: Mutex<seals::Table>,
}

const SCHEMA: &str = "
CREATE TABLE accounts (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    position INTEGER NOT NULL,
    email TEXT NOT NULL UNIQUE COLLATE NOCASE,
    data TEXT NOT NULL,
    -- Turned off: nothing of it is listed.
    hidden INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE folders (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    account INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    path TEXT NOT NULL,
    delimiter TEXT,
    role TEXT,
    selectable INTEGER NOT NULL DEFAULT 1,
    -- Made here; the server does not have it yet.
    pending INTEGER NOT NULL DEFAULT 0,
    uid_validity INTEGER NOT NULL DEFAULT 0,
    uid_next INTEGER NOT NULL DEFAULT 0,
    modseq INTEGER NOT NULL DEFAULT 0,
    messages INTEGER NOT NULL DEFAULT 0,
    unseen INTEGER NOT NULL DEFAULT 0,
    -- Unread messages on the server that are older than the ones here.
    unseen_older INTEGER NOT NULL DEFAULT 0,
    low INTEGER NOT NULL DEFAULT 0,
    high INTEGER NOT NULL DEFAULT 0,
    complete INTEGER NOT NULL DEFAULT 0,
    -- Where the user put it among those beside it.
    position INTEGER,
    UNIQUE (account, path)
);
CREATE TABLE messages (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    account INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    folder INTEGER NOT NULL REFERENCES folders(id) ON DELETE CASCADE,
    flags INTEGER NOT NULL,
    deleted INTEGER NOT NULL DEFAULT 0,
    server_folder INTEGER REFERENCES folders(id) ON DELETE CASCADE,
    uid INTEGER,
    server_flags INTEGER NOT NULL,
    thread INTEGER NOT NULL,
    message_id TEXT NOT NULL,
    refs TEXT NOT NULL DEFAULT '',
    date INTEGER NOT NULL,
    subject TEXT NOT NULL,
    from_name TEXT NOT NULL,
    from_email TEXT NOT NULL,
    people TEXT NOT NULL,
    size INTEGER NOT NULL,
    snippet TEXT NOT NULL DEFAULT '',
    attachments INTEGER NOT NULL DEFAULT 0,
    structure TEXT,
    unsubscribe TEXT,
    body INTEGER NOT NULL DEFAULT 0,
    priority INTEGER NOT NULL DEFAULT 0,
    category INTEGER NOT NULL DEFAULT 0,
    list TEXT NOT NULL DEFAULT '',
    -- Written by a machine or sent to many: no rule answers it.
    bulk INTEGER NOT NULL DEFAULT 0,
    -- The provider's own filter says junk.
    spam INTEGER NOT NULL DEFAULT 0,
    viewed INTEGER,
    -- When to remind of it, and since when and why it is back at the top.
    remind INTEGER,
    raised INTEGER,
    why TEXT,
    -- Nobody has to be asked for an answer to it any more.
    settled INTEGER NOT NULL DEFAULT 0,
    paint TEXT,
    -- What the junk filter learnt from it: 1 good, 2 junk.
    learnt INTEGER NOT NULL DEFAULT 0,
    -- New in the inbox, so that the junk filter and the rules have yet to look at it: 1 to be announced, 2 too old for it.
    fresh INTEGER NOT NULL DEFAULT 0,
    -- Since when it is in its folder here, for a trash that is emptied after some days.
    filed INTEGER NOT NULL DEFAULT 0,
    -- S/MIME: 1 signed, 2 signed or packed so that the words have to be taken out, 3 encrypted.
    seal INTEGER NOT NULL DEFAULT 0
);
CREATE UNIQUE INDEX messages_uid ON messages (server_folder, uid) WHERE uid IS NOT NULL;
CREATE INDEX messages_folder ON messages (folder, date);
CREATE INDEX messages_thread ON messages (thread);
CREATE INDEX messages_id ON messages (message_id);
CREATE INDEX messages_pending ON messages (account) WHERE flags != server_flags OR folder != server_folder OR deleted = 1;
CREATE INDEX messages_starred ON messages (date) WHERE flags & 2;
CREATE INDEX messages_from ON messages (from_email COLLATE NOCASE);
CREATE INDEX messages_remind ON messages (remind) WHERE remind IS NOT NULL;
CREATE INDEX messages_raised ON messages (raised) WHERE raised IS NOT NULL;
CREATE INDEX messages_fresh ON messages (account) WHERE fresh > 0;
CREATE INDEX messages_sealed ON messages (id) WHERE seal = 3;
-- The whole header of a message, once someone asked for it.
CREATE TABLE headers (
    message INTEGER PRIMARY KEY REFERENCES messages(id) ON DELETE CASCADE,
    text TEXT NOT NULL
);
-- What the user thinks of a sender.
CREATE TABLE senders (
    email TEXT PRIMARY KEY COLLATE NOCASE,
    name TEXT NOT NULL DEFAULT '',
    vip INTEGER NOT NULL DEFAULT 0,
    blocked INTEGER NOT NULL DEFAULT 0,
    -- Their pictures load without asking.
    trusted INTEGER NOT NULL DEFAULT 0,
    -- In the address book of this computer.
    known INTEGER NOT NULL DEFAULT 0,
    category INTEGER
) WITHOUT ROWID;
-- Who is in the groups of that address book.
CREATE TABLE circles (name TEXT NOT NULL, email TEXT NOT NULL COLLATE NOCASE, PRIMARY KEY (name, email)) WITHOUT ROWID;
-- What the user said to invitations, by the event and its version.
CREATE TABLE answers (event TEXT PRIMARY KEY, answer TEXT NOT NULL) WITHOUT ROWID;
CREATE TABLE smart (id INTEGER PRIMARY KEY AUTOINCREMENT, position INTEGER NOT NULL, data TEXT NOT NULL);
CREATE TABLE rules (id INTEGER PRIMARY KEY AUTOINCREMENT, position INTEGER NOT NULL, data TEXT NOT NULL);
-- How often the junk filter met a word in good mail and in junk; the row without a word counts the messages.
CREATE TABLE words (word TEXT PRIMARY KEY, good INTEGER NOT NULL DEFAULT 0, junk INTEGER NOT NULL DEFAULT 0) WITHOUT ROWID;
-- What a POP server has that was fetched already.
CREATE TABLE fetched (
    account INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    uidl TEXT NOT NULL,
    at INTEGER NOT NULL,
    PRIMARY KEY (account, uidl)
) WITHOUT ROWID;
CREATE TABLE thread_ids (
    account INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    message_id TEXT NOT NULL,
    thread INTEGER NOT NULL,
    PRIMARY KEY (account, message_id)
) WITHOUT ROWID;
CREATE INDEX thread_ids_thread ON thread_ids (thread);
CREATE TABLE bodies (
    message INTEGER PRIMARY KEY REFERENCES messages(id) ON DELETE CASCADE,
    text TEXT NOT NULL,
    html TEXT
);
CREATE TABLE attachments (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    message INTEGER NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
    section TEXT NOT NULL,
    name TEXT NOT NULL,
    mime TEXT NOT NULL,
    size INTEGER NOT NULL,
    encoding TEXT NOT NULL,
    cid TEXT,
    inline INTEGER NOT NULL,
    path TEXT
);
CREATE INDEX attachments_message ON attachments (message);
-- The signatures that were checked, which takes all of a message.
CREATE TABLE seals (
    message INTEGER PRIMARY KEY REFERENCES messages(id) ON DELETE CASCADE,
    data TEXT NOT NULL
);
-- The certificates others signed their mail with, to encrypt answers for them, each with those that vouch for it.
CREATE TABLE certificates (
    email TEXT NOT NULL COLLATE NOCASE,
    der BLOB NOT NULL,
    along BLOB NOT NULL,
    PRIMARY KEY (email, der)
) WITHOUT ROWID;
-- Messages made here that the server does not have yet: sent mail and drafts.
CREATE TABLE uploads (
    message INTEGER PRIMARY KEY REFERENCES messages(id) ON DELETE CASCADE,
    raw BLOB NOT NULL,
    not_before INTEGER NOT NULL,
    -- The server may file its own copy, so look for that one first.
    ask INTEGER NOT NULL
);
CREATE TABLE drafts (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    account INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    data TEXT NOT NULL,
    state TEXT NOT NULL DEFAULT 'editing',
    send_at INTEGER,
    error TEXT,
    updated INTEGER NOT NULL,
    -- Its line in the Drafts folder, and whether it ever had one.
    message INTEGER REFERENCES messages(id) ON DELETE SET NULL,
    shown INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE contacts (
    email TEXT PRIMARY KEY COLLATE NOCASE,
    name TEXT NOT NULL,
    folded TEXT NOT NULL,
    weight INTEGER NOT NULL,
    last INTEGER NOT NULL
) WITHOUT ROWID;
CREATE VIRTUAL TABLE search USING fts5 (subject, people, body, content = '', contentless_delete = 1, tokenize = 'unicode61 remove_diacritics 2');
CREATE TRIGGER messages_deleted AFTER DELETE ON messages BEGIN DELETE FROM search WHERE rowid = old.id; END;
";

/// How far a folder is known: everything from `low` up to `high` is here, less what was deleted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FolderState {
    pub uid_validity: u32,
    pub uid_next: u32,
    pub modseq: u64,
    pub messages: u32,
    pub unseen: u32,
    pub low: u32,
    pub high: u32,
    pub complete: bool,
}

/// A folder as the server lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub path: String,
    pub delimiter: Option<char>,
    pub role: Option<Role>,
    pub selectable: bool,
}

/// A message as the server describes it, before its body is fetched.
#[derive(Clone, Debug, Default)]
pub struct Arrived {
    pub uid: Option<u32>,
    pub flags: Flags,
    pub headers: Headers,
    pub internal_date: i64,
    pub size: u64,
    pub structure: Option<Part>,
    pub google_thread: Option<u64>,
}

/// A row whose wanted state differs from the server's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unsettled {
    pub id: MessageId,
    pub server_folder: FolderId,
    pub uid: u32,
    pub folder: FolderId,
    pub flags: Flags,
    pub server_flags: Flags,
    pub deleted: bool,
}

/// A message to file on the server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Upload {
    pub message: MessageId,
    pub folder: FolderId,
    pub message_id: String,
    pub flags: Flags,
    pub date: i64,
    pub raw: Vec<u8>,
    /// The server may have it already.
    pub ask: bool,
    /// The user has deleted it meanwhile, so what the server has is to go.
    pub deleted: bool,
}

/// What the user wants to happen to messages.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Add(Flags),
    Remove(Flags),
    /// A flag of this colour, or none.
    Flag(Option<Color>),
    Move(FolderId),
    Delete,
    /// Back to the top of the inbox at this time, or no longer.
    Remind(Option<i64>),
    /// Down from the top, where a reminder or a missing answer had brought it.
    Lower,
}

/// A row as it was before a change.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Before {
    id: MessageId,
    folder: FolderId,
    flags: Flags,
    deleted: bool,
    remind: Option<i64>,
    raised: Option<i64>,
    why: Option<String>,
    did: Did,
}

/// What a change did to a row. Only this is taken back: whatever else happened to the message since stays.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Did {
    flags: Flags,
    moved: bool,
    deleted: bool,
    /// The reminder, or the place at the top.
    waits: bool,
}

/// The rows a change touched, as they were before it, and what went to another account.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Undo {
    rows: Vec<Before>,
    /// Each with the folder it was in.
    carried: Vec<(MessageId, FolderId)>,
    /// Folders in which everything was marked as read, mail that is only on the server too.
    read: Vec<FolderId>,
}

impl Undo {
    /// These messages are about to go to another account.
    pub(crate) fn carried(carried: Vec<(MessageId, FolderId)>) -> Undo {
        Undo { carried, ..Undo::default() }
    }

    /// Everything in this folder is about to be read, on the server too.
    pub(crate) fn read(mut self, folder: FolderId) -> Undo {
        self.read.push(folder);
        self
    }

    pub(crate) fn to_unread(&self) -> &[FolderId] {
        &self.read
    }

    pub(crate) fn to_carry_back(&self) -> &[(MessageId, FolderId)] {
        &self.carried
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty() && self.carried.is_empty() && self.read.is_empty()
    }

    /// Joins the undo of a change made together with this one.
    pub fn and(mut self, other: Undo) -> Undo {
        let own: HashMap<MessageId, usize> = self.rows.iter().enumerate().map(|(at, row)| (row.id, at)).collect();
        for row in other.rows {
            match own.get(&row.id) {
                // The first of the two saw the message as it was.
                Some(at) => {
                    let (did, more) = (&mut self.rows[*at].did, row.did);
                    *did = Did { flags: did.flags.with(more.flags), moved: did.moved || more.moved, deleted: did.deleted || more.deleted, waits: did.waits || more.waits };
                }
                None => self.rows.push(row),
            }
        }
        self.carried.extend(other.carried);
        self.read.extend(other.read);
        self
    }

    /// The same for messages that have other numbers by now.
    pub(crate) fn renumbered(&self, now: impl Fn(MessageId) -> MessageId) -> Undo {
        Undo { rows: self.rows.iter().map(|row| Before { id: now(row.id), ..row.clone() }).collect(), ..self.clone() }
    }
}

#[derive(serde::Serialize, serde::Deserialize, Default)]
struct People {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    to: Vec<Address>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    cc: Vec<Address>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    bcc: Vec<Address>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    reply_to: Vec<Address>,
}

const MESSAGE: &str =
    "m.id, m.account, m.folder, m.thread, m.flags, m.message_id, m.refs, m.subject, m.from_name, m.from_email, m.people, m.date, m.size, m.snippet, m.attachments, m.body, m.unsubscribe,
    m.priority, m.category, m.list, m.remind, m.raised, m.why, m.seal";

fn message(row: &Row<'_>) -> rusqlite::Result<Message> {
    let people: People = serde_json::from_str(&row.get::<_, String>(10)?).unwrap_or_default();
    Ok(Message {
        id: row.get(0)?,
        account: row.get(1)?,
        folder: row.get(2)?,
        thread: row.get(3)?,
        flags: Flags(row.get(4)?),
        message_id: row.get(5)?,
        references: row.get::<_, String>(6)?.split_whitespace().map(str::to_string).collect(),
        subject: row.get(7)?,
        from: Address { name: row.get(8)?, email: row.get(9)? },
        to: people.to,
        cc: people.cc,
        bcc: people.bcc,
        reply_to: people.reply_to,
        date: row.get(11)?,
        size: row.get::<_, i64>(12)? as u64,
        snippet: row.get(13)?,
        attachments: row.get(14)?,
        body: match row.get(15)? {
            1 => BodyState::Here,
            2 => BodyState::Failed,
            3 => BodyState::Sealed,
            _ => BodyState::Missing,
        },
        seal: Seal::of(row.get(23)?),
        unsubscribe: row.get::<_, Option<String>>(16)?.and_then(|json| serde_json::from_str::<Unsubscribe>(&json).ok()),
        priority: Priority::of(row.get(17)?),
        category: Category::of(row.get(18)?),
        list: row.get(19)?,
        remind: row.get(20)?,
        raised: raised(row.get(21)?, row.get(22)?),
    })
}

fn raised(at: Option<i64>, why: Option<String>) -> Option<(i64, Raise)> {
    at.map(|at| (at, if why.as_deref() == Some(FOLLOW_UP) { Raise::FollowUp } else { Raise::Reminder }))
}

const REMINDER: &str = "reminder";
const FOLLOW_UP: &str = "follow-up";

/// `1,2,3` for an IN list. Ids are numbers, so nothing needs quoting.
fn ids(ids: &[i64]) -> String {
    ids.iter().map(i64::to_string).collect::<Vec<_>>().join(",")
}

impl Store {
    pub fn open(folder: &Path) -> Result<Store> {
        std::fs::create_dir_all(folder).map_err(|error| Error::file(folder, error))?;
        let path = folder.join("mail.db");
        let writer = connect(&path)?;
        let version: i64 = writer.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        match version {
            0 => writer.execute_batch(&format!("BEGIN; {SCHEMA} PRAGMA user_version = 1; COMMIT;"))?,
            1 => {}
            _ => return Err(Error::Store(Reason::Newer.into())),
        }
        // A send the app did not finish may have gone out; the outbox shows it and lets the user decide.
        writer.execute("UPDATE drafts SET state = 'failed', error = ?1 WHERE state = 'sending'", [serde_json::to_string(&Error::Unconfirmed(Reason::HungUp.into()))?])?;
        Ok(Store { path, writer: Mutex::new(writer), readers: Mutex::default(), table: Mutex::default() })
    }

    fn read<T>(&self, read: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        let waiting = self.readers.lock().unwrap().pop();
        let connection = match waiting {
            Some(connection) => connection,
            None => connect(&self.path)?,
        };
        // One picture of the mail for everything the closure asks: the sync writes in between.
        let result = connection.unchecked_transaction().map_err(Into::into).and_then(|picture| read(&picture));
        self.readers.lock().unwrap().push(connection);
        result
    }

    fn write<T>(&self, write: impl FnOnce(&Transaction<'_>) -> Result<T>) -> Result<T> {
        // A panic in another writer rolled its transaction back; the connection is still good.
        let mut connection = self.writer.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let result = write(&transaction)?;
        transaction.commit()?;
        Ok(result)
    }

    pub fn accounts(&self) -> Result<Vec<Account>> {
        self.read(|db| {
            let mut statement = db.prepare_cached("SELECT id, data FROM accounts ORDER BY position, id")?;
            let rows = statement.query_map([], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)))?;
            rows.map(|row| {
                let (id, data) = row?;
                Ok(Account { id, ..serde_json::from_str(&data)? })
            })
            .collect()
        })
    }

    pub fn account(&self, id: AccountId) -> Result<Option<Account>> {
        Ok(self.accounts()?.into_iter().find(|account| account.id == id))
    }

    pub fn add_account(&self, account: &Account) -> Result<AccountId> {
        self.write(|db| {
            if db.query_row("SELECT 1 FROM accounts WHERE email = ?1", [&account.email], |_| Ok(())).optional()?.is_some() {
                return Err(Error::Refused(Reason::AccountTwice(account.email.clone()).into()));
            }
            db.execute(
                "INSERT INTO accounts (position, email, data, hidden) VALUES ((SELECT COALESCE(MAX(position), 0) + 1 FROM accounts), ?1, ?2, ?3)",
                params![account.email, serde_json::to_string(account)?, account.off],
            )?;
            Ok(db.last_insert_rowid())
        })
    }

    pub fn update_account(&self, account: &Account) -> Result<()> {
        self.write(|db| {
            db.execute("UPDATE accounts SET data = ?2, hidden = ?3 WHERE id = ?1", params![account.id, serde_json::to_string(account)?, account.off])?;
            Ok(())
        })
    }

    pub fn order_accounts(&self, order: &[AccountId]) -> Result<()> {
        self.write(|db| {
            for (position, id) in order.iter().enumerate() {
                db.execute("UPDATE accounts SET position = ?2 WHERE id = ?1", params![id, position as i64])?;
            }
            Ok(())
        })
    }

    /// Forgets the account and its whole local copy; the server is not touched.
    pub fn remove_account(&self, id: AccountId) -> Result<()> {
        self.write(|db| {
            db.execute("DELETE FROM accounts WHERE id = ?1", [id])?;
            Ok(())
        })
    }

    pub fn folders(&self) -> Result<Vec<Folder>> {
        self.read(|db| {
            let mut statement = db.prepare_cached(
                "SELECT f.id, f.account, f.path, f.delimiter, f.role, f.selectable, f.complete, f.unseen_older,
                    (SELECT COUNT(*) FROM messages m WHERE m.folder = f.id AND m.deleted = 0 AND m.flags & 17 = 0),
                    (SELECT COUNT(*) FROM messages m WHERE m.folder = f.id AND m.deleted = 0), f.position
                 FROM folders f JOIN accounts a ON a.id = f.account ORDER BY a.position, a.id, f.id",
            )?;
            let folders = statement.query_map([], |row| Ok((folder(row)?, row.get(10)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(arranged(folders))
        })
    }

    pub fn folder(&self, id: FolderId) -> Result<Option<Folder>> {
        Ok(self.folders()?.into_iter().find(|folder| folder.id == id))
    }

    pub fn folder_with(&self, account: AccountId, role: Role) -> Result<Option<Folder>> {
        Ok(self.folders()?.into_iter().find(|folder| folder.account == account && folder.role == Some(role)))
    }

    /// Takes over the server's list of folders; true when something changed.
    pub fn sync_folders(&self, account: AccountId, found: &[Found]) -> Result<bool> {
        self.write(|db| {
            let mut changed = 0;
            for folder in found {
                let delimiter = folder.delimiter.map(String::from);
                changed += db.execute(
                    "INSERT INTO folders (account, path, delimiter, role, selectable) VALUES (?1, ?2, ?3, ?4, ?5)
                     ON CONFLICT (account, path) DO UPDATE SET delimiter = excluded.delimiter, role = excluded.role, selectable = excluded.selectable, pending = 0
                     WHERE delimiter IS NOT excluded.delimiter OR role IS NOT excluded.role OR selectable != excluded.selectable OR pending = 1",
                    params![account, folder.path, delimiter, folder.role.map(Role::name), folder.selectable],
                )?;
            }
            let known: HashSet<&str> = found.iter().map(|folder| folder.path.as_str()).collect();
            let mut statement = db.prepare("SELECT id, path FROM folders WHERE account = ?1 AND pending = 0")?;
            let own = statement.query_map([account], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
            for (id, _) in own.iter().filter(|(_, path)| !known.contains(path.as_str())) {
                // What was on its way there is still where it was.
                db.execute("UPDATE messages SET folder = server_folder WHERE folder = ?1 AND server_folder != ?1", [id])?;
                changed += db.execute("DELETE FROM folders WHERE id = ?1", [id])?;
            }
            Ok(changed > 0)
        })
    }

    /// The path and the role of a folder, without counting what is in it.
    pub fn spot(&self, folder: FolderId) -> Result<Option<(String, Option<Role>)>> {
        self.read(|db| {
            let row = |row: &Row<'_>| Ok((row.get(0)?, row.get::<_, Option<String>>(1)?.and_then(|role| Role::named(&role))));
            Ok(db.prepare_cached("SELECT path, role FROM folders WHERE id = ?1 AND selectable = 1")?.query_row([folder], row).optional()?)
        })
    }

    /// The folders to keep in step with the server, the inbox first, Gmail's views left out.
    pub fn synced(&self, account: AccountId) -> Result<Vec<(FolderId, Option<Role>)>> {
        self.read(|db| {
            let mut statement =
                db.prepare_cached("SELECT id, role FROM folders WHERE account = ?1 AND selectable = 1 AND pending = 0 AND role IS NOT 'view' ORDER BY role IS NOT 'inbox', role IS NULL, id")?;
            let rows = statement.query_map([account], |row| Ok((row.get(0)?, row.get::<_, Option<String>>(1)?.and_then(|role| Role::named(&role)))))?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
    }

    /// Adds a folder the server has yet to make. One that is already here is given back.
    pub fn make_folder(&self, account: AccountId, path: &str, delimiter: Option<char>, role: Option<Role>) -> Result<FolderId> {
        self.write(|db| {
            let known = db.query_row("SELECT id FROM folders WHERE account = ?1 AND path = ?2", params![account, path], |row| row.get(0)).optional()?;
            if let Some(id) = known {
                if let Some(role) = role {
                    db.execute("UPDATE folders SET role = ?2 WHERE id = ?1", params![id, role.name()])?;
                }
                return Ok(id);
            }
            db.execute("INSERT INTO folders (account, path, delimiter, role, pending) VALUES (?1, ?2, ?3, ?4, 1)", params![account, path, delimiter.map(String::from), role.map(Role::name)])?;
            Ok(db.last_insert_rowid())
        })
    }

    pub fn pending_folders(&self, account: AccountId) -> Result<Vec<(FolderId, String)>> {
        self.read(|db| {
            let mut statement = db.prepare_cached("SELECT id, path FROM folders WHERE account = ?1 AND pending = 1 ORDER BY path")?;
            Ok(statement.query_map([account], |row| Ok((row.get(0)?, row.get(1)?)))?.collect::<rusqlite::Result<_>>()?)
        })
    }

    pub fn folder_made(&self, folder: FolderId) -> Result<()> {
        self.write(|db| {
            db.execute("UPDATE folders SET pending = 0 WHERE id = ?1", [folder])?;
            Ok(())
        })
    }

    /// Forgets a folder; messages on their way into it go back to where the server has them.
    pub fn remove_folder(&self, folder: FolderId) -> Result<()> {
        self.write(|db| {
            db.execute("UPDATE messages SET folder = server_folder WHERE folder = ?1 AND server_folder != ?1", [folder])?;
            db.execute("DELETE FROM folders WHERE id = ?1", [folder])?;
            Ok(())
        })
    }

    /// Keeps the order the user gave folders that stand beside each other.
    pub fn order_folders(&self, order: &[FolderId]) -> Result<()> {
        self.write(|db| {
            for (position, id) in order.iter().enumerate() {
                db.execute("UPDATE folders SET position = ?2 WHERE id = ?1", params![id, position as i64])?;
            }
            Ok(())
        })
    }

    /// Where the user put a folder says nothing about where it is now.
    pub fn forget_position(&self, folder: FolderId) -> Result<()> {
        self.write(|db| {
            db.execute("UPDATE folders SET position = NULL WHERE id = ?1", [folder])?;
            Ok(())
        })
    }

    /// Follows a rename done by this app, so that the messages keep their rows.
    pub fn rename_folder(&self, account: AccountId, from: &str, to: &str, delimiter: Option<char>) -> Result<()> {
        self.write(|db| {
            db.execute("UPDATE folders SET path = ?3 WHERE account = ?1 AND path = ?2", params![account, from, to])?;
            if let Some(delimiter) = delimiter {
                let (from, to) = (format!("{from}{delimiter}"), format!("{to}{delimiter}"));
                db.execute("UPDATE folders SET path = ?3 || substr(path, length(?2) + 1) WHERE account = ?1 AND substr(path, 1, length(?2)) = ?2", params![account, from, to])?;
            }
            Ok(())
        })
    }

    pub fn folder_state(&self, folder: FolderId) -> Result<FolderState> {
        self.read(|db| {
            Ok(db.query_row("SELECT uid_validity, uid_next, modseq, messages, unseen, low, high, complete FROM folders WHERE id = ?1", [folder], |row| {
                Ok(FolderState {
                    uid_validity: row.get(0)?,
                    uid_next: row.get(1)?,
                    modseq: row.get::<_, i64>(2)? as u64,
                    messages: row.get(3)?,
                    unseen: row.get(4)?,
                    low: row.get(5)?,
                    high: row.get(6)?,
                    complete: row.get(7)?,
                })
            })?)
        })
    }

    pub fn set_folder_state(&self, folder: FolderId, state: &FolderState) -> Result<()> {
        self.write(|db| {
            db.execute(
                "UPDATE folders SET uid_validity = ?2, uid_next = ?3, modseq = ?4, messages = ?5, unseen = ?6, low = ?7, high = ?8, complete = ?9,
                    unseen_older = MAX(0, ?6 - (SELECT COUNT(*) FROM messages WHERE server_folder = ?1 AND server_flags & 17 = 0)) * (?9 = 0) WHERE id = ?1",
                params![folder, state.uid_validity, state.uid_next, state.modseq as i64, state.messages, state.unseen, state.low, state.high, state.complete],
            )?;
            Ok(())
        })
    }

    /// The server numbered the folder anew: its messages stay, and find their new numbers by their Message-ID.
    pub fn forget_uids(&self, folder: FolderId) -> Result<()> {
        self.write(|db| {
            db.execute("UPDATE messages SET uid = NULL WHERE server_folder = ?1", [folder])?;
            db.execute("UPDATE folders SET uid_validity = 0, uid_next = 0, modseq = 0, low = 0, high = 0, complete = 0 WHERE id = ?1", [folder])?;
            Ok(())
        })
    }

    /// Starts a folder over: the server is asked for everything in it again, the text too.
    pub fn rebuild(&self, folder: FolderId) -> Result<()> {
        self.write(|db| {
            db.execute("DELETE FROM bodies WHERE message IN (SELECT id FROM messages WHERE server_folder = ?1 AND id NOT IN (SELECT message FROM uploads))", [folder])?;
            db.execute("DELETE FROM headers WHERE message IN (SELECT id FROM messages WHERE server_folder = ?1)", [folder])?;
            db.execute("DELETE FROM seals WHERE message IN (SELECT id FROM messages WHERE server_folder = ?1)", [folder])?;
            db.execute("UPDATE messages SET body = 0 WHERE server_folder = ?1 AND id NOT IN (SELECT message FROM uploads)", [folder])?;
            Ok(())
        })?;
        self.forget_uids(folder)
    }

    /// Drops the rows that should be in `folder` but that the server did not list with everything else.
    pub fn drop_lost(&self, folder: FolderId) -> Result<usize> {
        self.write(|db| Ok(db.execute("DELETE FROM messages WHERE server_folder = ?1 AND uid IS NULL AND id NOT IN (SELECT message FROM uploads)", [folder])?))
    }

    /// The UIDs known in `folder` from `low` up.
    pub fn uids(&self, folder: FolderId, low: u32) -> Result<Vec<u32>> {
        self.read(|db| {
            let mut statement = db.prepare_cached("SELECT uid FROM messages WHERE server_folder = ?1 AND uid >= ?2 ORDER BY uid")?;
            Ok(statement.query_map(params![folder, low], |row| row.get(0))?.collect::<rusqlite::Result<_>>()?)
        })
    }

    /// Adds messages the server has in `folder`, or books them on the rows that were waiting for them. The ids come
    /// back in order, with whether each is new here.
    pub fn arrive(&self, account: AccountId, folder: FolderId, arrived: &[Arrived]) -> Result<Vec<(MessageId, bool)>> {
        let me = self.account(account)?.unwrap_or_default();
        self.write(|db| {
            let role: Option<String> = db.query_row("SELECT role FROM folders WHERE id = ?1", [folder], |row| row.get(0))?;
            let role = role.and_then(|role| Role::named(&role));
            arrived.iter().map(|message| arrive(db, &me, folder, role, message)).collect()
        })
    }

    /// Takes over the server's flags without losing changes that are still on their way there. What the server does not
    /// keep, because it is not in `kept`, is only known here and stays as it is.
    pub fn sync_flags(&self, folder: FolderId, flags: &[(u32, Flags)], kept: Flags) -> Result<usize> {
        self.write(|db| {
            let mut statement = db.prepare_cached(
                "UPDATE messages SET flags = (?3 | (server_flags & ~?4) | (flags & ~server_flags)) & ~(server_flags & ~flags), server_flags = ?3 | (server_flags & ~?4)
                 WHERE server_folder = ?1 AND uid = ?2 AND server_flags != (?3 | (server_flags & ~?4))",
            )?;
            let mut changed = 0;
            for (uid, flags) in flags {
                changed += statement.execute(params![folder, uid, flags.0, kept.0])?;
            }
            Ok(changed)
        })
    }

    /// Drops messages the server no longer has in `folder`.
    pub fn vanish(&self, folder: FolderId, uids: &[u32]) -> Result<usize> {
        self.write(|db| {
            let mut gone = 0;
            for uid in uids {
                gone += db.execute("DELETE FROM messages WHERE server_folder = ?1 AND uid = ?2", params![folder, uid])?;
            }
            Ok(gone)
        })
    }

    /// The rows behind the UIDs a search found in `folder`.
    pub fn rows(&self, folder: FolderId, uids: &[u32]) -> Result<Vec<(u32, MessageId)>> {
        self.read(|db| {
            let mut statement = db.prepare_cached("SELECT id FROM messages WHERE server_folder = ?1 AND uid = ?2")?;
            uids.iter().filter_map(|uid| statement.query_row(params![folder, uid], |row| row.get(0)).optional().transpose().map(|id| Ok((*uid, id?)))).collect()
        })
    }

    /// The new messages of an account that the junk filter and the rules have yet to look at, the oldest first, and
    /// whether the user should hear of each.
    pub fn fresh(&self, account: AccountId) -> Result<Vec<(MessageId, bool)>> {
        self.read(|db| {
            let mut statement = db.prepare_cached("SELECT id, fresh = 1 FROM messages WHERE account = ?1 AND fresh > 0 AND deleted = 0 ORDER BY date, id")?;
            Ok(statement.query_map([account], |row| Ok((row.get(0)?, row.get(1)?)))?.collect::<rusqlite::Result<_>>()?)
        })
    }

    /// Those of these messages that are in one mailbox of their account and no other.
    pub fn only_copies(&self, messages: &[MessageId]) -> Result<Vec<MessageId>> {
        self.read(|db| {
            let mut statement =
                db.prepare_cached("SELECT NOT EXISTS (SELECT 1 FROM messages o WHERE o.account = m.account AND o.message_id = m.message_id AND o.id != m.id) FROM messages m WHERE m.id = ?1")?;
            let mut only = Vec::new();
            for id in messages {
                if statement.query_row([id], |row| row.get(0)).optional()?.unwrap_or(false) {
                    only.push(*id);
                }
            }
            Ok(only)
        })
    }

    /// Books new messages to be looked at; `news` when the user should hear of them.
    pub fn set_fresh(&self, messages: &[MessageId], news: bool) -> Result<()> {
        self.write(|db| {
            db.execute(&format!("UPDATE messages SET fresh = ?1 WHERE id IN ({})", ids(messages)), [if news { 1 } else { 2 }])?;
            Ok(())
        })
    }

    pub fn settle_fresh(&self, messages: &[MessageId]) -> Result<()> {
        self.write(|db| {
            db.execute(&format!("UPDATE messages SET fresh = 0 WHERE id IN ({})", ids(messages)), [])?;
            Ok(())
        })
    }

    /// What has been in the folder of `role` since before `time`.
    pub fn filed_before(&self, account: AccountId, role: Role, time: i64) -> Result<Vec<MessageId>> {
        self.read(|db| {
            let mut statement =
                db.prepare_cached("SELECT id FROM messages WHERE account = ?1 AND deleted = 0 AND filed <= ?3 AND folder IN (SELECT id FROM folders WHERE account = ?1 AND role = ?2)")?;
            Ok(statement.query_map(params![account, role.name(), time], |row| row.get(0))?.collect::<rusqlite::Result<_>>()?)
        })
    }

    /// The next file to fetch before anyone asks, from mail newer than `since`, the newest first.
    pub fn next_file(&self, account: AccountId, since: i64, skipped: &HashSet<AttachmentId>) -> Result<Option<AttachmentId>> {
        self.read(|db| {
            let mut statement = db.prepare_cached(
                "SELECT a.id FROM attachments a JOIN messages m ON m.id = a.message
                 WHERE m.account = ?1 AND m.date >= ?2 AND m.deleted = 0 AND a.path IS NULL AND a.inline = 0 AND m.folder NOT IN (SELECT id FROM folders WHERE role IN ('junk', 'trash')) ORDER BY m.date DESC, a.id",
            )?;
            let mut rows = statement.query(params![account, since])?;
            while let Some(row) = rows.next()? {
                let id = row.get(0)?;
                if !skipped.contains(&id) {
                    return Ok(Some(id));
                }
            }
            Ok(None)
        })
    }

    /// How many messages of the server's folder are here.
    pub fn count(&self, folder: FolderId) -> Result<usize> {
        self.read(|db| Ok(db.prepare_cached("SELECT COUNT(*) FROM messages WHERE server_folder = ?1")?.query_row([folder], |row| row.get::<_, i64>(0))? as usize))
    }

    /// The messages the user sees in `folder`, or only the unread ones.
    pub fn inside(&self, folder: FolderId, unread: bool) -> Result<Vec<MessageId>> {
        self.read(|db| {
            let mut statement = db.prepare_cached("SELECT id FROM messages WHERE folder = ?1 AND deleted = 0 AND (?2 = 0 OR flags & 1 = 0)")?;
            Ok(statement.query_map(params![folder, unread], |row| row.get(0))?.collect::<rusqlite::Result<_>>()?)
        })
    }

    /// The server refused a change: the messages go back to how it has them.
    pub fn revert(&self, messages: &[MessageId]) -> Result<()> {
        self.write(|db| {
            db.execute(&format!("UPDATE messages SET folder = server_folder, flags = server_flags, deleted = 0 WHERE id IN ({}) AND server_folder IS NOT NULL", ids(messages)), [])?;
            Ok(())
        })
    }

    pub fn unsettled(&self, account: AccountId) -> Result<Vec<Unsettled>> {
        self.read(|db| {
            let mut statement = db.prepare_cached(
                "SELECT id, server_folder, uid, folder, flags, server_flags, deleted FROM messages
                 WHERE account = ?1 AND (flags != server_flags OR folder != server_folder OR deleted = 1) AND uid IS NOT NULL ORDER BY server_folder, uid",
            )?;
            let row = |row: &Row<'_>| {
                Ok(Unsettled { id: row.get(0)?, server_folder: row.get(1)?, uid: row.get(2)?, folder: row.get(3)?, flags: Flags(row.get(4)?), server_flags: Flags(row.get(5)?), deleted: row.get(6)? })
            };
            Ok(statement.query_map([account], row)?.collect::<rusqlite::Result<_>>()?)
        })
    }

    /// The server took these flags.
    pub fn settle_flags(&self, message: MessageId, flags: Flags) -> Result<()> {
        self.write(|db| {
            db.execute("UPDATE messages SET server_flags = ?2 WHERE id = ?1", params![message, flags.0])?;
            Ok(())
        })
    }

    /// The server moved the message; `uid` is its new number there, when it said so.
    pub fn settle_move(&self, message: MessageId, folder: FolderId, uid: Option<u32>) -> Result<()> {
        self.write(|db| {
            // Gmail's All Mail already has the message under that number: this row takes the place of that one.
            db.execute("DELETE FROM messages WHERE server_folder = ?1 AND uid = ?2 AND id != ?3", params![folder, uid, message])?;
            db.execute("UPDATE messages SET server_folder = ?2, uid = ?3 WHERE id = ?1", params![message, folder, uid])?;
            Ok(())
        })
    }

    pub fn delete_rows(&self, messages: &[MessageId]) -> Result<()> {
        self.write(|db| {
            db.execute(&format!("DELETE FROM messages WHERE id IN ({})", ids(messages)), [])?;
            Ok(())
        })
    }

    /// Changes what the user sees; the engine brings the server up to it afterwards. The same message in another folder
    /// of the account, as Gmail's All Mail has it, follows with its flags.
    pub fn change(&self, messages: &[MessageId], change: Change) -> Result<Undo> {
        self.write(|db| {
            let mut undo = Undo::default();
            let list = ids(messages);
            let which = match change {
                Change::Add(_) | Change::Remove(_) | Change::Flag(_) => {
                    format!("(m.id IN ({list}) OR EXISTS (SELECT 1 FROM messages t WHERE t.id IN ({list}) AND t.message_id = m.message_id AND t.account = m.account))")
                }
                _ => format!("m.id IN ({list})"),
            };
            let mut statement = db.prepare(&format!("SELECT m.id, m.folder, m.flags, m.deleted, m.remind, m.raised, m.why, m.account FROM messages m WHERE {which}"))?;
            let row = |row: &Row<'_>| {
                let (flags, did) = (Flags(row.get(2)?), Did::default());
                let before = Before { id: row.get(0)?, folder: row.get(1)?, flags, deleted: row.get(3)?, remind: row.get(4)?, raised: row.get(5)?, why: row.get(6)?, did };
                Ok((before, row.get::<_, i64>(7)?))
            };
            let rows = statement.query_map([], row)?.collect::<rusqlite::Result<Vec<_>>>()?;
            for (before, account) in rows {
                let (id, flags) = (before.id, before.flags);
                let new = match change {
                    Change::Add(added) => flags.with(added),
                    Change::Remove(removed) => flags.without(removed),
                    Change::Flag(color) => flags.colored(color),
                    _ => flags,
                };
                let mut did = Did::default();
                let touched = match change {
                    Change::Add(_) | Change::Remove(_) | Change::Flag(_) if new != flags => {
                        did.flags = Flags(new.0 ^ flags.0);
                        // The bits of a colour mean something only together.
                        if did.flags.0 & Flags::FLAG.0 != 0 {
                            did.flags = did.flags.with(Flags::FLAG);
                        }
                        db.execute("UPDATE messages SET flags = ?2 WHERE id = ?1", params![id, new.0])?
                    }
                    // A folder of another account is out of reach. What is filed away is no longer waiting at the top.
                    Change::Move(to) if before.folder != to => {
                        (did.moved, did.waits) = (true, before.raised.is_some());
                        db.execute(
                            "UPDATE messages SET folder = ?2, filed = ?4, raised = NULL, why = NULL WHERE id = ?1 AND EXISTS (SELECT 1 FROM folders WHERE id = ?2 AND account = ?3)",
                            params![id, to, account, crate::oauth::now()],
                        )?
                    }
                    Change::Delete if !before.deleted => {
                        did.deleted = true;
                        db.execute("UPDATE messages SET deleted = 1 WHERE id = ?1", [id])?
                    }
                    Change::Remind(at) if at != before.remind || before.raised.is_some() => {
                        did.waits = true;
                        db.execute("UPDATE messages SET remind = ?2, raised = NULL, why = NULL WHERE id = ?1", params![id, at])?
                    }
                    Change::Lower if before.raised.is_some() => {
                        did.waits = true;
                        db.execute("UPDATE messages SET raised = NULL, why = NULL, settled = 1 WHERE id = ?1", [id])?
                    }
                    _ => 0,
                };
                if touched > 0 {
                    undo.rows.push(Before { did, ..before });
                }
            }
            if change == Change::Delete {
                drop_unfiled(db, &list)?;
            }
            Ok(undo)
        })
    }

    pub fn undo(&self, undo: &Undo) -> Result<()> {
        self.write(|db| {
            for row in &undo.rows {
                if row.did.flags != Flags::default() {
                    db.execute("UPDATE messages SET flags = (flags & ~?3) | (?2 & ?3) WHERE id = ?1", params![row.id, row.flags.0, row.did.flags.0])?;
                }
                // A message that is in another account now has nothing to go back to there.
                if row.did.moved {
                    db.execute("UPDATE messages SET folder = ?2 WHERE id = ?1 AND EXISTS (SELECT 1 FROM folders WHERE id = ?2 AND account = messages.account)", params![row.id, row.folder])?;
                }
                if row.did.deleted {
                    db.execute("UPDATE messages SET deleted = 0 WHERE id = ?1", [row.id])?;
                }
                if row.did.waits {
                    db.execute("UPDATE messages SET remind = ?2, raised = ?3, why = ?4 WHERE id = ?1", params![row.id, row.remind, row.raised, row.why])?;
                }
            }
            Ok(())
        })
    }

    pub fn message(&self, id: MessageId) -> Result<Option<Message>> {
        Ok(self.message_kept(id)?.map(|message| self.revealed(message)))
    }

    fn message_kept(&self, id: MessageId) -> Result<Option<Message>> {
        self.read(|db| Ok(db.query_row(&format!("SELECT {MESSAGE} FROM messages m WHERE m.id = ?1"), [id], message).optional()?))
    }

    /// Where the message is on the server: its folder and its number there.
    pub fn place(&self, id: MessageId) -> Result<Option<(FolderId, u32)>> {
        self.read(|db| Ok(db.query_row("SELECT server_folder, uid FROM messages WHERE id = ?1 AND uid IS NOT NULL", [id], |row| Ok((row.get(0)?, row.get(1)?))).optional()?))
    }

    pub fn structure(&self, id: MessageId) -> Result<Option<Part>> {
        let json: Option<String> = self.read(|db| Ok(db.query_row("SELECT structure FROM messages WHERE id = ?1", [id], |row| row.get(0)).optional()?.flatten()))?;
        Ok(json.and_then(|json| serde_json::from_str(&json).ok()))
    }

    /// The newest messages of `folder` whose text is not here yet, from the newest `depth`. Text another copy of the
    /// message already has is taken over first.
    pub fn bodiless(&self, folder: FolderId, depth: usize, limit: usize) -> Result<Vec<(MessageId, u32, Option<Part>)>> {
        self.write(|db| {
            let mut statement = db.prepare_cached(
                "SELECT m.id, t.id FROM messages m JOIN messages t ON t.message_id = m.message_id AND t.account = m.account AND t.body = 1
                 WHERE m.server_folder = ?1 AND m.body = 0 AND m.uid IS NOT NULL AND m.seal < 2 GROUP BY m.id LIMIT 200",
            )?;
            let twins = statement.query_map([folder], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
            for (id, twin) in twins {
                let body: Option<Body> = db.query_row("SELECT text, html FROM bodies WHERE message = ?1", [twin], |row| Ok(Body { text: row.get(0)?, html: row.get(1)? })).optional()?;
                if let Some(body) = body {
                    set_body(db, id, &body)?;
                }
            }
            let mut statement = db.prepare_cached(
                "SELECT id, uid, structure FROM (SELECT id, uid, structure, body, date FROM messages WHERE server_folder = ?1 AND uid IS NOT NULL ORDER BY date DESC LIMIT ?2) WHERE body = 0 ORDER BY date DESC LIMIT ?3",
            )?;
            let rows = statement.query_map(params![folder, depth as i64, limit as i64], |row| Ok((row.get(0)?, row.get(1)?, row.get::<_, Option<String>>(2)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows.into_iter().map(|(id, uid, structure)| (id, uid, structure.and_then(|json| serde_json::from_str(&json).ok()))).collect())
        })
    }

    pub fn set_body(&self, message: MessageId, body: &Body) -> Result<()> {
        self.write(|db| set_body(db, message, body))
    }

    /// The server does not give the text; asking on every sync would not change that.
    pub fn fail_body(&self, message: MessageId) -> Result<()> {
        self.write(|db| {
            db.execute("UPDATE messages SET body = 2 WHERE id = ?1 AND body = 0", [message])?;
            Ok(())
        })
    }

    pub fn body(&self, message: MessageId) -> Result<Option<Body>> {
        if let Some(body) = self.under(message, |inside| inside.body().clone()) {
            return Ok(Some(body));
        }
        self.body_kept(message)
    }

    fn body_kept(&self, message: MessageId) -> Result<Option<Body>> {
        self.read(|db| Ok(db.query_row("SELECT text, html FROM bodies WHERE message = ?1", [message], |row| Ok(Body { text: row.get(0)?, html: row.get(1)? })).optional()?))
    }

    /// A message and its text the way the disk has them, whatever of it lies open: for all that writes something down or
    /// sends something on without the user.
    pub(crate) fn kept(&self, id: MessageId) -> Result<Option<(Message, Option<Body>)>> {
        let Some(message) = self.message_kept(id)? else { return Ok(None) };
        Ok(Some((message, self.body_kept(id)?)))
    }

    /// Replaces the files of a message whose structure only the whole message told.
    pub fn set_files(&self, message: MessageId, files: &[Attachment]) -> Result<()> {
        self.write(|db| {
            db.execute("DELETE FROM attachments WHERE message = ?1", [message])?;
            add_files(db, message, files)
        })
    }

    pub fn files(&self, message: MessageId) -> Result<Vec<File>> {
        if let Some(files) = self.under(message, |inside| inside.files().to_vec()) {
            return Ok(files);
        }
        self.read(|db| {
            let mut statement = db.prepare_cached("SELECT id, message, section, name, mime, size, encoding, cid, inline, path FROM attachments WHERE message = ?1 ORDER BY id")?;
            Ok(statement.query_map([message], file)?.collect::<rusqlite::Result<_>>()?)
        })
    }

    pub fn file(&self, id: AttachmentId) -> Result<Option<File>> {
        if id < 0 {
            return Ok(self.file_inside(id));
        }
        self.read(|db| Ok(db.query_row("SELECT id, message, section, name, mime, size, encoding, cid, inline, path FROM attachments WHERE id = ?1", [id], file).optional()?))
    }

    pub fn set_file_path(&self, id: AttachmentId, path: &Path, size: u64) -> Result<()> {
        if id < 0 {
            self.set_path_inside(id, path);
            return Ok(());
        }
        self.write(|db| {
            db.execute("UPDATE attachments SET path = ?2, size = ?3 WHERE id = ?1", params![id, path.to_string_lossy(), size as i64])?;
            Ok(())
        })
    }

    /// Adds a message made here to `folder`; it goes to the server from there. With `ask` the engine first looks for a
    /// copy the server filed on its own, and only after `not_before` files this one.
    pub fn add_local(&self, account: AccountId, folder: FolderId, raw: Vec<u8>, flags: Flags, not_before: i64, ask: bool) -> Result<MessageId> {
        let me = self.account(account)?.unwrap_or_default();
        let made = Made::of(raw, flags)?;
        self.write(|db| made.file(db, &me, folder, not_before, ask))
    }

    /// The messages to file on the server now, oldest first.
    pub fn uploads(&self, account: AccountId, now: i64) -> Result<Vec<Upload>> {
        self.read(|db| {
            let mut statement = db.prepare_cached(
                "SELECT m.id, m.folder, m.message_id, m.flags, m.date, u.raw, u.ask, m.deleted FROM uploads u JOIN messages m ON m.id = u.message WHERE m.account = ?1 AND u.not_before <= ?2 ORDER BY m.id LIMIT 20",
            )?;
            let row = |row: &Row<'_>| Ok(Upload { message: row.get(0)?, folder: row.get(1)?, message_id: row.get(2)?, flags: Flags(row.get(3)?), date: row.get(4)?, raw: row.get(5)?, ask: row.get(6)?, deleted: row.get(7)? });
            Ok(statement.query_map(params![account, now], row)?.collect::<rusqlite::Result<_>>()?)
        })
    }

    /// When the next upload is due, if one waits for its time.
    pub fn next_upload(&self, account: AccountId) -> Result<Option<i64>> {
        self.read(|db| Ok(db.query_row("SELECT MIN(u.not_before) FROM uploads u JOIN messages m ON m.id = u.message WHERE m.account = ?1", [account], |row| row.get(0))?))
    }

    /// The bytes of a message that is not on the server yet.
    pub fn upload(&self, message: MessageId) -> Result<Option<Vec<u8>>> {
        self.read(|db| Ok(db.query_row("SELECT raw FROM uploads WHERE message = ?1", [message], |row| row.get(0)).optional()?))
    }

    /// The upload may reach the server though its answer does not come: the next try looks for it first. False when the
    /// message was deleted a moment ago and need not go at all.
    pub fn ask_first(&self, message: MessageId) -> Result<bool> {
        self.write(|db| Ok(db.execute("UPDATE uploads SET ask = 1 WHERE message = ?1", [message])? > 0))
    }

    /// The server has the message now; with no `uid` the next sync of the folder finds it.
    pub fn uploaded(&self, message: MessageId, folder: FolderId, flags: Flags, uid: Option<u32>) -> Result<()> {
        self.write(|db| {
            db.execute("DELETE FROM uploads WHERE message = ?1", [message])?;
            // The folder was synced in between and brought the copy in as a stranger.
            db.execute("DELETE FROM messages WHERE server_folder = ?1 AND uid = ?2 AND id != ?3", params![folder, uid, message])?;
            db.execute(&format!("UPDATE messages SET server_folder = ?2, uid = ?3, server_flags = ?4, {ON_THE_SERVER} WHERE id = ?1"), params![message, folder, uid, flags.0])?;
            Ok(())
        })
    }

    /// Lets SQLite update its statistics and fold its log back into the database.
    pub fn tidy(&self) -> Result<()> {
        let connection = self.writer.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        connection.execute_batch("PRAGMA optimize; PRAGMA wal_checkpoint(TRUNCATE);")?;
        Ok(())
    }
}

fn connect(path: &Path) -> Result<Connection> {
    let connection = Connection::open(path)?;
    connection.busy_timeout(std::time::Duration::from_secs(10))?;
    connection.execute_batch("PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL; PRAGMA foreign_keys = ON; PRAGMA temp_store = MEMORY; PRAGMA cache_size = -16000;")?;
    connection.set_prepared_statement_cache_capacity(64);
    // The searches and the conditions compare letters without case and accents, which SQLite only knows for ASCII.
    let steady = FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC;
    connection.create_scalar_function("fold", 1, steady, |context| Ok(fold(context.get_raw(0).as_str_or_null()?.unwrap_or_default())))?;
    connection.create_scalar_function("bare", 1, steady, |context| Ok(fold(crate::compose::bare(context.get_raw(0).as_str_or_null()?.unwrap_or_default()))))?;
    // What a folder is called without those it is in.
    connection.create_scalar_function("leaf", 2, steady, |context| {
        let (path, delimiter) = (context.get_raw(0).as_str_or_null()?.unwrap_or_default(), context.get_raw(1).as_str_or_null()?.unwrap_or_default());
        Ok(fold(&utf7::decode(delimiter.chars().next().and_then(|delimiter| path.rsplit(delimiter).next()).unwrap_or(path))))
    })?;
    connection.create_scalar_function("header", 2, steady, |context| {
        let (text, name) = (context.get_raw(0).as_str_or_null()?.unwrap_or_default(), context.get_raw(1).as_str_or_null()?.unwrap_or_default());
        Ok(mime::header(text, name).map(|value| fold(&value)))
    })?;
    Ok(connection)
}

fn folder(row: &Row<'_>) -> rusqlite::Result<Folder> {
    let delimiter = row.get::<_, Option<String>>(3)?.and_then(|text| text.chars().next());
    Ok(Folder {
        id: row.get(0)?,
        account: row.get(1)?,
        path: row.get(2)?,
        delimiter,
        role: row.get::<_, Option<String>>(4)?.and_then(|role| Role::named(&role)),
        selectable: row.get(5)?,
        complete: row.get(6)?,
        unread: row.get::<_, u32>(7)? + row.get::<_, u32>(8)?,
        total: row.get(9)?,
        ..Folder::default()
    })
}

/// What a new folder's path starts with: Courier and Cyrus keep everything under `INBOX.`.
pub(crate) fn prefix<'a>(paths: impl Iterator<Item = &'a str>, delimiter: Option<char>) -> String {
    let Some(delimiter) = delimiter else { return String::new() };
    let start = format!("INBOX{delimiter}");
    let mut others = paths.filter(|path| !path.eq_ignore_ascii_case("INBOX")).peekable();
    if others.peek().is_some() && others.all(|path| path.starts_with(&start)) { start } else { String::new() }
}

/// One step on the way to a folder: a kind of mailbox, or where the user put the folder and what it is called.
type Step = (bool, Option<Role>, i64, String);

/// Names folders, finds the ones they are in and puts them in order. Accounts stay in theirs; in each the folders with a
/// role lead, wherever the server keeps them; the rest follow, first those the user put somewhere, then those that came
/// since, by name. What is in a folder comes right after it.
fn arranged(folders: Vec<(Folder, Option<i64>)>) -> Vec<Folder> {
    let mut accounts: Vec<AccountId> = Vec::new();
    for (folder, _) in &folders {
        if !accounts.contains(&folder.account) {
            accounts.push(folder.account);
        }
    }
    let of = |account: AccountId| folders.iter().map(|(folder, _)| folder).filter(move |folder| folder.account == account);
    // Where everything is in the inbox, that says nothing about anything.
    let rooted: HashSet<AccountId> =
        accounts.iter().copied().filter(|account| !prefix(of(*account).map(|folder| folder.path.as_str()), of(*account).find_map(|folder| folder.delimiter)).is_empty()).collect();
    let known: HashMap<(AccountId, &str), &(Folder, Option<i64>)> = folders.iter().map(|own| ((own.0.account, own.0.path.as_str()), own)).collect();
    let mut arranged: Vec<(usize, Vec<Step>, Folder)> = Vec::with_capacity(folders.len());
    for (mut folder, _) in folders.iter().cloned() {
        let ends: Vec<usize> =
            folder.delimiter.map(|delimiter| folder.path.match_indices(delimiter).map(|(at, _)| at).collect::<Vec<_>>()).unwrap_or_default().into_iter().chain([folder.path.len()]).collect();
        let mut way: Vec<Step> = Vec::new();
        let mut start = 0;
        for (at, end) in ends.iter().copied().enumerate() {
            let (part, own) = (&folder.path[start..end], end == folder.path.len());
            start = end + folder.delimiter.map_or(0, char::len_utf8);
            // Gmail's own folders are all under [Gmail], which says no more.
            let hidden = at == 0 && !own && (part.eq_ignore_ascii_case("INBOX") && rooted.contains(&folder.account) || part == "[Gmail]" || part == "[Google Mail]");
            if hidden {
                continue;
            }
            let (name, there) = (utf7::decode(part), known.get(&(folder.account, &folder.path[..end])));
            match there {
                Some((Folder { role: Some(role), .. }, _)) => way = vec![(false, Some(*role), 0, String::new())],
                there => way.push((true, None, there.and_then(|(_, position)| *position).unwrap_or(i64::MAX), fold(&name))),
            }
            if own {
                folder.name = name;
            } else {
                folder.parents.push(name);
                folder.parent = there.map_or(folder.parent, |(over, _)| Some(over.id));
            }
        }
        folder.nests = folder.delimiter.is_some()
            && match folder.role {
                None | Some(Role::Archive) => true,
                Some(Role::Inbox) => !rooted.contains(&folder.account),
                Some(_) => false,
            };
        arranged.push((accounts.iter().position(|own| *own == folder.account).unwrap_or(0), way, folder));
    }
    arranged.sort_by(|(account, way, _), (other, others, _)| (account, way).cmp(&(other, others)));
    arranged.into_iter().map(|(_, _, folder)| folder).collect()
}

fn file(row: &Row<'_>) -> rusqlite::Result<File> {
    Ok(File {
        id: row.get(0)?,
        message: row.get(1)?,
        section: row.get(2)?,
        name: row.get(3)?,
        mime: row.get(4)?,
        size: row.get::<_, i64>(5)? as u64,
        encoding: row.get(6)?,
        cid: row.get(7)?,
        inline: row.get(8)?,
        // A file someone deleted from disk is fetched again.
        path: row.get::<_, Option<String>>(9)?.map(PathBuf::from).filter(|path| path.is_file()),
    })
}

/// A Message-ID for a message without one: the same wherever the message goes, so that a moved one is found again.
fn made_up_id(arrived: &Arrived) -> String {
    let headers = &arrived.headers;
    let words = format!("{}\n{:?}\n{}\n{}", headers.from.email, headers.date, headers.subject, headers.to.iter().map(|to| to.email.as_str()).collect::<Vec<_>>().join(","));
    let digest: String = Sha256::digest(words.as_bytes()).iter().take(12).map(|byte| format!("{byte:02x}")).collect();
    format!("{digest}@no-id.invalid")
}

fn arrive(db: &Transaction<'_>, me: &Account, folder: FolderId, role: Option<Role>, arrived: &Arrived) -> Result<(MessageId, bool)> {
    let uid = arrived.uid;
    if let Some(id) = db.query_row("SELECT id FROM messages WHERE server_folder = ?1 AND uid = ?2", params![folder, uid], |row| row.get(0)).optional()? {
        return Ok((id, false));
    }
    let own_id = if arrived.headers.message_id.is_empty() { made_up_id(arrived) } else { arrived.headers.message_id.clone() };
    // A row that waits for its number: moved here, made here, or numbered anew.
    let waiting: Option<i64> = db
        .query_row(
            "SELECT id FROM messages WHERE account = ?1 AND message_id IN (?2, ?3) AND uid IS NULL AND (server_folder = ?4 OR server_folder IS NULL AND folder = ?4) LIMIT 1",
            params![me.id, own_id, arrived.headers.original_id.as_deref().unwrap_or(&own_id), folder],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(id) = waiting {
        db.execute("DELETE FROM uploads WHERE message = ?1", [id])?;
        // A row made here never had server flags, so the server's are the first to compare with.
        db.execute(
            &format!("UPDATE messages SET flags = CASE WHEN server_folder IS NULL THEN flags | ?3 ELSE (?3 | (flags & ~server_flags)) & ~(server_flags & ~flags) END, server_folder = ?2, uid = ?4, server_flags = ?3, {ON_THE_SERVER} WHERE id = ?1"),
            params![id, folder, arrived.flags.0, uid],
        )?;
        return Ok((id, false));
    }
    let id = insert(db, me, folder, uid, arrived)?;
    if !matches!(role, Some(Role::Junk | Role::Trash | Role::All | Role::View)) {
        meet(db, me, role, arrived)?;
    }
    follow_thread(db, me, id, &arrived.headers.from.email)?;
    Ok((id, true))
}

/// What a new message takes over from its conversation: it is muted with it, an answer to the user's own mail is worth
/// reading whatever it looks like, and nobody has to be asked for that answer any more.
fn follow_thread(db: &Transaction<'_>, me: &Account, id: MessageId, from: &str) -> Result<()> {
    let muted = Flags::MUTED.0;
    db.execute("UPDATE messages SET flags = flags | ?2 WHERE id = ?1 AND EXISTS (SELECT 1 FROM messages t WHERE t.thread = messages.thread AND t.id != ?1 AND t.flags & ?2)", params![id, muted])?;
    if me.is_me(from) {
        return Ok(());
    }
    db.execute("UPDATE messages SET raised = NULL, why = NULL, settled = 1 WHERE thread = (SELECT thread FROM messages WHERE id = ?1) AND why = ?2", params![id, FOLLOW_UP])?;
    let own: Vec<String> = me.identities().iter().map(|own| own.email.to_lowercase()).collect();
    let mut statement = db.prepare_cached("SELECT DISTINCT lower(from_email) FROM messages WHERE thread = (SELECT thread FROM messages WHERE id = ?1) AND id != ?1")?;
    let writers = statement.query_map([id], |row| row.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
    if writers.iter().any(|writer| own.contains(writer)) {
        db.execute("UPDATE messages SET category = 0 WHERE id = ?1", [id])?;
    }
    Ok(())
}

/// Remembers the people in a message for completion: those the user wrote to far above those who wrote.
fn meet(db: &Transaction<'_>, me: &Account, role: Option<Role>, arrived: &Arrived) -> Result<()> {
    let headers = &arrived.headers;
    let sent = role == Some(Role::Sent) || role != Some(Role::Drafts) && me.is_me(&headers.from.email);
    let people: Vec<(&Address, i64)> = if role == Some(Role::Drafts) {
        Vec::new()
    } else if sent {
        headers.to.iter().chain(&headers.cc).chain(&headers.bcc).map(|address| (address, 20)).collect()
    } else {
        vec![(&headers.from, 1)]
    };
    let mut statement = db.prepare_cached(
        "INSERT INTO contacts (email, name, folded, weight, last) VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT (email) DO UPDATE SET weight = weight + excluded.weight, last = MAX(last, excluded.last),
            folded = CASE WHEN excluded.name != '' AND (name = '' OR excluded.last >= last) THEN excluded.folded ELSE folded END,
            name = CASE WHEN excluded.name != '' AND (name = '' OR excluded.last >= last) THEN excluded.name ELSE name END",
    )?;
    for (address, weight) in people {
        let robot = ["noreply", "no-reply", "no_reply", "donotreply", "do-not-reply", "mailer-daemon", "bounce", "notifications@"].iter().any(|mark| address.email.to_ascii_lowercase().contains(mark));
        if crate::address::valid(&address.email) && !me.is_me(&address.email) && (sent || !robot) {
            statement.execute(params![address.email, address.name, fold(&format!("{} {}", address.name, address.email)), weight, date(arrived)])?;
        }
    }
    Ok(())
}

/// The date to sort by: the sender's, unless their clock is plainly wrong.
fn date(arrived: &Arrived) -> i64 {
    const DAY: i64 = 86_400;
    /// 1990.
    const FIRST: i64 = 631_152_000;
    match arrived.headers.date {
        Some(date) if date > FIRST && (arrived.internal_date == 0 || date <= arrived.internal_date + DAY) => date,
        _ => arrived.internal_date,
    }
}

/// Forgets those of the deleted messages that never reached the server. One that may be on its way there right now stays
/// until that is known: its copy would come back as another program's.
fn drop_unfiled(db: &Transaction<'_>, list: &str) -> Result<()> {
    db.execute(&format!("DELETE FROM messages WHERE id IN ({list}) AND server_folder IS NULL AND id NOT IN (SELECT message FROM uploads WHERE ask = 1)"), [])?;
    Ok(())
}

/// With its upload an encrypted message made here loses the bytes that were kept of it; they are fetched like all others.
const ON_THE_SERVER: &str = "body = CASE body WHEN 3 THEN 0 ELSE body END";

/// A message made here, read and ready to be filed.
struct Made {
    raw: Vec<u8>,
    arrived: Arrived,
    read: Read,
}

impl Made {
    fn of(raw: Vec<u8>, flags: Flags) -> Result<Made> {
        let whole = mime::Whole::parse(raw.clone()).ok_or_else(|| Error::Protocol(Reason::MessageBroken.into()))?;
        let headers = whole.headers();
        let date = headers.date.unwrap_or_else(crate::oauth::now);
        let arrived = Arrived { flags, headers, internal_date: date, size: raw.len() as u64, structure: Some(whole.structure.clone()), ..Arrived::default() };
        Ok(Made { read: Read::of(&whole, &raw), arrived, raw })
    }

    fn file(&self, db: &Transaction<'_>, me: &Account, folder: FolderId, not_before: i64, ask: bool) -> Result<MessageId> {
        let role: Option<String> = db.query_row("SELECT role FROM folders WHERE id = ?1", [folder], |row| row.get(0))?;
        let role = role.and_then(|role| Role::named(&role));
        let id = insert(db, me, folder, None, &self.arrived)?;
        self.read.file(db, id)?;
        db.execute("INSERT INTO uploads (message, raw, not_before, ask) VALUES (?1, ?2, ?3, ?4)", params![id, self.raw, not_before, ask])?;
        if matches!(role, Some(Role::Inbox | Role::Sent)) {
            meet(db, me, role, &self.arrived)?;
        }
        follow_thread(db, me, id, &self.arrived.headers.from.email)?;
        Ok(id)
    }
}

fn insert(db: &Transaction<'_>, me: &Account, folder: FolderId, uid: Option<u32>, arrived: &Arrived) -> Result<MessageId> {
    let headers = &arrived.headers;
    let own_id = if headers.message_id.is_empty() { made_up_id(arrived) } else { headers.message_id.clone() };
    // The nearest parent last, as References has it; In-Reply-To alone is all some clients send.
    let mut references: Vec<&str> = headers.references.iter().chain(&headers.in_reply_to).map(String::as_str).filter(|id| !id.is_empty() && *id != own_id).collect();
    let mut seen = HashSet::new();
    references.retain(|id| seen.insert(*id));
    let google = arrived.google_thread.map(|thread| format!("{thread}@thread.google"));
    let thread = thread(db, me.id, references.iter().copied().chain([own_id.as_str()]).chain(google.as_deref()).chain(headers.original_id.as_deref()))?;
    let people = People { to: headers.to.clone(), cc: headers.cc.clone(), bcc: headers.bcc.clone(), reply_to: headers.reply_to.clone() };
    let seal = arrived.structure.as_ref().map(smime::seal).unwrap_or_default();
    // What is in a closed one shows when its words have been taken out.
    let files = arrived.structure.as_ref().filter(|_| !seal.is_closed()).map(|part| mime::layout(part).attachments).unwrap_or_default();
    let chosen: Option<i64> = db.prepare_cached("SELECT category FROM senders WHERE email = ?1")?.query_row([&headers.from.email], |row| row.get(0)).optional()?.flatten();
    let category = if me.is_me(&headers.from.email) { 0 } else { chosen.unwrap_or(category::of(headers) as i64) };
    db.prepare_cached(
        "INSERT INTO messages (account, folder, flags, server_folder, uid, server_flags, thread, message_id, refs, date, subject, from_name, from_email, people, size, attachments, structure, unsubscribe,
            priority, category, list, bulk, spam, filed, seal)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25)",
    )?
    .execute(params![
        me.id,
        folder,
        arrived.flags.0,
        uid.map(|_| folder),
        uid,
        arrived.flags.0,
        thread,
        own_id,
        references.join(" "),
        date(arrived),
        headers.subject,
        headers.from.name,
        headers.from.email,
        serde_json::to_string(&people)?,
        arrived.size as i64,
        files.iter().filter(|file| !file.inline).count() as i64,
        arrived.structure.as_ref().map(serde_json::to_string).transpose()?,
        headers.unsubscribe.as_ref().map(serde_json::to_string).transpose()?,
        headers.priority as i64,
        category,
        headers.list,
        headers.bulk || headers.automatic || !headers.list.is_empty() || headers.unsubscribe.is_some(),
        headers.spam == Some(true),
        crate::oauth::now(),
        seal as i64,
    ])?;
    let id = db.last_insert_rowid();
    add_files(db, id, &files)?;
    index(db, id, "")?;
    Ok(id)
}

fn add_files(db: &Transaction<'_>, message: MessageId, files: &[Attachment]) -> Result<()> {
    let mut statement = db.prepare_cached("INSERT INTO attachments (message, section, name, mime, size, encoding, cid, inline) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)")?;
    for file in files {
        statement.execute(params![message, file.section, file.name, file.mime, file.size as i64, file.encoding, file.cid, file.inline])?;
    }
    db.execute("UPDATE messages SET attachments = ?2 WHERE id = ?1", params![message, files.iter().filter(|file| !file.inline).count() as i64])?;
    Ok(())
}

/// The thread any of `names` belongs to, or a new one. Threads that turn out to be the same become one.
fn thread<'a>(db: &Transaction<'_>, account: AccountId, names: impl Iterator<Item = &'a str>) -> Result<ThreadId> {
    // A mailing list may carry a thread of hundreds; its ends are what connects it.
    let names: BTreeSet<&str> = names.collect();
    let mut find = db.prepare_cached("SELECT thread FROM thread_ids WHERE account = ?1 AND message_id = ?2")?;
    let mut known: BTreeSet<ThreadId> = BTreeSet::new();
    for name in &names {
        known.extend(find.query_row(params![account, name], |row| row.get::<_, i64>(0)).optional()?);
    }
    let thread = match known.pop_first() {
        Some(thread) => thread,
        None => db.query_row("SELECT COALESCE(MAX(thread), 0) + 1 FROM thread_ids", [], |row| row.get(0))?,
    };
    for other in known {
        db.execute("UPDATE messages SET thread = ?1 WHERE thread = ?2", params![thread, other])?;
        db.execute("UPDATE thread_ids SET thread = ?1 WHERE thread = ?2", params![thread, other])?;
    }
    let mut add = db.prepare_cached("INSERT OR IGNORE INTO thread_ids (account, message_id, thread) VALUES (?1, ?2, ?3)")?;
    for name in &names {
        add.execute(params![account, name, thread])?;
    }
    Ok(thread)
}

/// How much of a message's text is searchable; past it are logs and quoted threads.
const INDEXED: usize = 200_000;

fn set_body(db: &Transaction<'_>, message: MessageId, body: &Body) -> Result<()> {
    db.execute("INSERT OR REPLACE INTO bodies (message, text, html) VALUES (?1, ?2, ?3)", params![message, body.text, body.html])?;
    db.execute("UPDATE messages SET body = 1, snippet = ?2 WHERE id = ?1", params![message, html::snippet(&body.text)])?;
    let mut end = body.text.len().min(INDEXED);
    while !body.text.is_char_boundary(end) {
        end -= 1;
    }
    index(db, message, &body.text[..end])
}

/// Writes the message's search entry, letters folded so that `wyslane` finds `Wysłane`.
fn index(db: &Transaction<'_>, message: MessageId, text: &str) -> Result<()> {
    let row: Option<(String, String, String, String)> = db
        .prepare_cached("SELECT subject, from_name, from_email, people FROM messages WHERE id = ?1")?
        .query_row([message], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)))
        .optional()?;
    let Some((subject, name, email, people)) = row else { return Ok(()) };
    let people: People = serde_json::from_str(&people).unwrap_or_default();
    let mut names = format!("{name} {email}");
    for address in people.to.iter().chain(&people.cc).chain(&people.bcc) {
        names += &format!(" {} {}", address.name, address.email);
    }
    db.prepare_cached("DELETE FROM search WHERE rowid = ?1")?.execute([message])?;
    db.prepare_cached("INSERT INTO search (rowid, subject, people, body) VALUES (?1, ?2, ?3, ?4)")?.execute(params![message, fold(&subject), fold(&names), fold(text)])?;
    Ok(())
}

/// The accounts by id, for the lists.
fn accounts(db: &Connection) -> Result<HashMap<AccountId, Account>> {
    let mut statement = db.prepare_cached("SELECT id, data FROM accounts")?;
    let rows = statement.query_map([], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
    rows.into_iter().map(|(id, data)| Ok((id, Account { id, ..serde_json::from_str(&data)? }))).collect()
}

#[cfg(test)]
mod tests;
