//! Drafts and the outbox. A draft being written is a row of its own with everything the composer holds; the Drafts
//! folder shows it as a message like any other.

use std::path::PathBuf;

use rusqlite::{OptionalExtension as _, Row, params};

use super::{Made, Store, drop_unfiled};
use crate::error::{Error, Result};
use crate::ics::Answer;
use crate::model::{AccountId, Draft, DraftId, DraftState, Flags, FolderId, MessageId, Outgoing, ThreadId};

/// A row of `DRAFT`.
type Line = (i64, String, String, Option<i64>, Option<String>);

fn outgoing(row: &Row<'_>) -> rusqlite::Result<Line> {
    Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?))
}

fn read((id, data, state, send_at, error): Line) -> Result<Outgoing> {
    let state = match state.as_str() {
        "queued" => DraftState::Queued(send_at.unwrap_or(0)),
        "sending" => DraftState::Sending,
        "failed" => DraftState::Failed,
        _ => DraftState::Editing,
    };
    Ok(Outgoing { draft: Draft { id, ..serde_json::from_str(&data)? }, state, error: error.and_then(|error| serde_json::from_str(&error).ok()) })
}

const DRAFT: &str = "SELECT id, data, state, send_at, error FROM drafts";

impl Store {
    /// Saves what the composer holds; a new draft gets its id.
    pub fn save_draft(&self, draft: &mut Draft) -> Result<()> {
        let data = serde_json::to_string(draft)?;
        let now = crate::oauth::now();
        draft.id = self.write(|db| {
            let known = draft.id > 0 && db.execute("UPDATE drafts SET account = ?2, data = ?3, updated = ?4 WHERE id = ?1", params![draft.id, draft.account, data, now])? > 0;
            if known {
                return Ok(draft.id);
            }
            db.execute("INSERT INTO drafts (account, data, updated) VALUES (?1, ?2, ?3)", params![draft.account, data, now])?;
            Ok(db.last_insert_rowid())
        })?;
        Ok(())
    }

    pub fn draft(&self, id: DraftId) -> Result<Option<Outgoing>> {
        let row = self.read(|db| Ok(db.query_row(&format!("{DRAFT} WHERE id = ?1"), [id], outgoing).optional()?))?;
        row.map(read).transpose()
    }

    /// The draft behind a message of the Drafts folder, when it was written here.
    pub fn draft_of(&self, message: MessageId) -> Result<Option<Outgoing>> {
        let row = self.read(|db| Ok(db.query_row(&format!("{DRAFT} WHERE message = ?1"), [message], outgoing).optional()?))?;
        row.map(read).transpose()
    }

    /// What waits to go out, is going, or failed to, the next first.
    pub fn outbox(&self) -> Result<Vec<Outgoing>> {
        let rows = self.read(|db| {
            let mut statement = db.prepare_cached(&format!("{DRAFT} WHERE state != 'editing' ORDER BY state = 'failed', send_at, id"))?;
            Ok(statement.query_map([], outgoing)?.collect::<rusqlite::Result<Vec<_>>>()?)
        })?;
        rows.into_iter().map(read).collect()
    }

    pub fn set_draft_state(&self, id: DraftId, state: DraftState, error: Option<&Error>) -> Result<()> {
        let (name, send_at) = match state {
            DraftState::Editing => ("editing", None),
            DraftState::Queued(at) => ("queued", Some(at)),
            DraftState::Sending => ("sending", None),
            DraftState::Failed => ("failed", None),
        };
        let error = error.map(serde_json::to_string).transpose()?;
        self.write(|db| {
            db.execute("UPDATE drafts SET state = ?2, send_at = COALESCE(?3, send_at), error = ?4 WHERE id = ?1", params![id, name, send_at, error])?;
            Ok(())
        })
    }

    /// Takes the draft that is due for sending, so that no one else sends it too.
    pub fn take_due(&self, now: i64) -> Result<Option<Draft>> {
        let row = self.write(|db| {
            let row = db.query_row(&format!("{DRAFT} WHERE state = 'queued' AND send_at <= ?1 ORDER BY send_at, id LIMIT 1"), [now], outgoing).optional()?;
            if let Some((id, ..)) = &row {
                db.execute("UPDATE drafts SET state = 'sending' WHERE id = ?1", [id])?;
            }
            Ok(row)
        })?;
        Ok(row.map(read).transpose()?.map(|outgoing| outgoing.draft))
    }

    /// When the next queued draft goes out.
    pub fn next_due(&self) -> Result<Option<i64>> {
        self.read(|db| Ok(db.query_row("SELECT MIN(send_at) FROM drafts WHERE state = 'queued'", [], |row| row.get(0))?))
    }

    /// Takes a queued draft back; false when it is already on its way. Until it has a line among the drafts again it
    /// counts as one that never had any, which is what brings it back after a crash.
    pub fn cancel_send(&self, id: DraftId) -> Result<bool> {
        self.write(|db| Ok(db.execute("UPDATE drafts SET state = 'editing', send_at = NULL, shown = 0 WHERE id = ?1 AND state IN ('queued', 'failed')", [id])? > 0))
    }

    /// Forgets the draft and takes its line out of the Drafts folder.
    pub fn remove_draft(&self, id: DraftId) -> Result<()> {
        self.show_draft(id, None)?;
        self.write(|db| {
            db.execute("DELETE FROM drafts WHERE id = ?1", [id])?;
            Ok(())
        })
    }

    /// Puts a new version of the draft in `folder`, or none; the version before it goes, on the server too. It is the
    /// same draft to the user: the new version stays in the conversation and keeps its flag and its reminder.
    pub fn show_draft(&self, id: DraftId, version: Option<(FolderId, Vec<u8>)>) -> Result<Option<MessageId>> {
        let account: Option<AccountId> = self.read(|db| Ok(db.query_row("SELECT account FROM drafts WHERE id = ?1", [id], |row| row.get(0)).optional()?))?;
        let Some(account) = account else { return Ok(None) };
        let me = self.account(account)?.unwrap_or_default();
        let version = version.map(|(folder, raw)| Ok::<_, Error>((folder, Made::of(raw, Flags::DRAFT.with(Flags::SEEN))?))).transpose()?;
        self.write(|db| {
            let old: Option<(MessageId, AccountId, ThreadId)> = db
                .query_row("SELECT m.id, m.account, m.thread FROM drafts d JOIN messages m ON m.id = d.message WHERE d.id = ?1", [id], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
                .optional()?;
            let mut new = None;
            if let Some((folder, made)) = version {
                if let Some((_, _, thread)) = old.filter(|(_, from, _)| *from == account) {
                    db.execute("INSERT OR IGNORE INTO thread_ids (account, message_id, thread) VALUES (?1, ?2, ?3)", params![account, made.arrived.headers.message_id, thread])?;
                }
                let message = made.file(db, &me, folder, 0, false)?;
                if let Some((old, ..)) = old {
                    db.execute(
                        "UPDATE messages SET (flags, remind, raised, why) = (SELECT flags | ?3, remind, raised, why FROM messages WHERE id = ?2) WHERE id = ?1",
                        params![message, old, Flags::DRAFT.with(Flags::SEEN).0],
                    )?;
                }
                new = Some(message);
            }
            if let Some((old, ..)) = old {
                db.execute("UPDATE messages SET deleted = 1 WHERE id = ?1", [old])?;
                drop_unfiled(db, &old.to_string())?;
            }
            db.execute("UPDATE drafts SET message = ?2, shown = (shown OR ?2 IS NOT NULL) WHERE id = ?1", params![id, new])?;
            Ok(new)
        })
    }

    /// Makes a draft from another client's version in the Drafts folder the source of `message`'s next version.
    pub fn adopt_draft(&self, id: DraftId, message: MessageId) -> Result<()> {
        self.write(|db| {
            db.execute("UPDATE drafts SET message = ?2, shown = 1 WHERE id = ?1", params![id, message])?;
            Ok(())
        })
    }

    /// What the user said to an invitation, by the key of its event.
    pub fn said(&self, event: &str) -> Result<Option<Answer>> {
        let name: Option<String> = self.read(|db| Ok(db.query_row("SELECT answer FROM answers WHERE event = ?1", [event], |row| row.get(0)).optional()?))?;
        Ok(name.as_deref().and_then(Answer::named))
    }

    pub fn say(&self, event: &str, answer: Option<Answer>) -> Result<()> {
        self.write(|db| {
            match answer {
                Some(answer) => db.execute("INSERT OR REPLACE INTO answers (event, answer) VALUES (?1, ?2)", params![event, answer.name()])?,
                None => db.execute("DELETE FROM answers WHERE event = ?1", [event])?,
            };
            Ok(())
        })
    }

    /// The files the drafts still need.
    pub fn outgoing_files(&self) -> Result<Vec<PathBuf>> {
        let rows = self.read(|db| {
            let mut statement = db.prepare(DRAFT)?;
            Ok(statement.query_map([], outgoing)?.collect::<rusqlite::Result<Vec<_>>>()?)
        })?;
        let mut files = Vec::new();
        for row in rows {
            let draft = read(row)?.draft;
            files.extend(draft.files.into_iter().map(|file| file.path).chain(draft.original));
        }
        Ok(files)
    }

    /// The drafts a crash kept from the Drafts folder. One whose line another client deleted is gone for good.
    pub fn recover_drafts(&self) -> Result<Vec<Draft>> {
        let rows = self.write(|db| {
            db.execute("DELETE FROM drafts WHERE state = 'editing' AND message IS NULL AND shown = 1", [])?;
            let mut statement = db.prepare(&format!("{DRAFT} WHERE state = 'editing' AND message IS NULL"))?;
            Ok(statement.query_map([], outgoing)?.collect::<rusqlite::Result<Vec<_>>>()?)
        })?;
        rows.into_iter().map(|row| read(row).map(|outgoing| outgoing.draft)).collect()
    }
}
