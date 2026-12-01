//! The threads brought from another app (#192): each one keeps the id it had there and each
//! segment of its transcript a stable key, so importing again changes nothing and a thread that
//! grew there receives only the new segments.

use std::collections::{HashMap, HashSet};

use rusqlite::{OptionalExtension, Transaction, params};
use trama_core::{
    CheckoutId, ContentBlock, ModelRef, Role, TagColor, TagId, ThreadId, ThreadMetadata, Timestamp,
    Turn, TurnId, TurnState, tag_name_key,
};

use crate::stored::unknown;
use crate::tags::{apply, insert_tag};
use crate::threads::clean_title;
use crate::turns::{insert_messages, load_turn, local_runner_in, state_columns};
use crate::{Db, DbError};

/// A thread of another app to import, with its turns in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportedThread {
    /// The app the thread comes from, such as `delta`.
    pub source: String,
    /// The thread's id in that app.
    pub source_id: String,
    /// The checkout a new thread works in.
    pub checkout: CheckoutId,
    /// The member of a virtual workspace a new thread has as its primary (K35).
    pub primary: Option<CheckoutId>,
    pub title: Option<String>,
    pub archived: bool,
    pub created_at: Timestamp,
    /// The summary, keywords and intents the other app generated.
    pub metadata: Option<ThreadMetadata>,
    /// The tag that marks the imported threads, made the first time and applied to a new thread.
    pub tag: Option<(String, TagColor)>,
    pub turns: Vec<ImportedTurn>,
}

/// A turn that ran in the other app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportedTurn {
    /// The model the turn ran on there, kept for display (L126).
    pub model: ModelRef,
    /// A final state.
    pub state: TurnState,
    pub started_at: Timestamp,
    pub finished_at: Timestamp,
    /// The segments of the transcript, in order.
    pub segments: Vec<ImportedSegment>,
}

/// A segment of the other app's transcript: its stable key and what it becomes in the turn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportedSegment {
    pub key: String,
    pub role: Role,
    /// The blocks; a segment without blocks only keeps its key.
    pub content: Vec<ContentBlock>,
    pub created_at: Timestamp,
}

/// What importing a thread did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportOutcome {
    /// The thread is new.
    Created(Imported),
    /// The thread was imported before and received new segments.
    Updated(Imported),
    /// The thread was imported before and has nothing new.
    Unchanged(ThreadId),
}

/// The thread and what entered it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Imported {
    pub thread: ThreadId,
    /// The turns created.
    pub turns: usize,
    /// The segments that entered, in new turns or in turns imported before.
    pub segments: usize,
}

impl ImportOutcome {
    /// The thread in the Trama.
    pub const fn thread(&self) -> ThreadId {
        match self {
            Self::Created(imported) | Self::Updated(imported) => imported.thread,
            Self::Unchanged(thread) => *thread,
        }
    }
}

impl Db {
    /// Imports the thread in one write: a new one with all its turns, or, for one imported before,
    /// the segments it did not have, appended to the turn they belong to or in new turns at the
    /// end. The title, the tag and the archive only enter a new thread; the summary, keywords and
    /// intents are refreshed whenever segments enter.
    pub fn import_thread(&mut self, thread: &ImportedThread) -> Result<ImportOutcome, DbError> {
        let turns: Vec<ImportedTurn> = thread
            .turns
            .iter()
            .map(|turn| ImportedTurn {
                segments: turn
                    .segments
                    .iter()
                    .map(|segment| ImportedSegment {
                        content: self.redacted(segment.content.clone()),
                        ..segment.clone()
                    })
                    .collect(),
                ..turn.clone()
            })
            .collect();
        self.write(|tx, clock| {
            let now = clock.now();
            let existing = find(tx, &thread.source, &thread.source_id)?;
            let (id, created) = match existing {
                Some(id) => (id, false),
                None => (create(tx, thread, now)?, true),
            };
            let known = known_segments(tx, id)?;
            let mut imported = Imported {
                thread: id,
                turns: 0,
                segments: 0,
            };
            for turn in &turns {
                let added = import_turn(tx, id, turn, &known, now)?;
                imported.turns += usize::from(added.created);
                imported.segments += added.segments;
            }
            if created {
                return Ok(ImportOutcome::Created(imported));
            }
            if imported.segments == 0 {
                return Ok(ImportOutcome::Unchanged(id));
            }
            tx.execute(
                "UPDATE threads SET mutation_version = mutation_version + 1,
                 updated_at = MAX(updated_at, ?2) WHERE id = ?1",
                params![id.as_bytes(), now.as_millis()],
            )?;
            tx.execute(
                "UPDATE imported_threads SET updated_at = ?2 WHERE thread_id = ?1",
                params![id.as_bytes(), now.as_millis()],
            )?;
            if let Some(metadata) = &thread.metadata {
                store_metadata(tx, id, metadata, now)?;
            }
            Ok(ImportOutcome::Updated(imported))
        })
    }

    /// Whether the thread's last turn ran in another app, so its model is the one there (L126).
    pub fn last_turn_imported(&self, thread: ThreadId) -> Result<bool, DbError> {
        self.read(|tx| {
            Ok(tx.query_row(
                "SELECT EXISTS (SELECT 1 FROM imported_segments WHERE turn_id =
                 (SELECT id FROM turns WHERE thread_id = ?1 ORDER BY turn_index DESC LIMIT 1))",
                [thread.as_bytes()],
                |row| row.get(0),
            )?)
        })
    }

    /// The thread imported from `source` with the id `source_id` there, if there is one.
    pub fn imported_thread(
        &self,
        source: &str,
        source_id: &str,
    ) -> Result<Option<ThreadId>, DbError> {
        self.read(|tx| find(tx, source, source_id))
    }
}

/// The thread imported from `source` with the id `source_id` there.
fn find(tx: &Transaction<'_>, source: &str, source_id: &str) -> Result<Option<ThreadId>, DbError> {
    let found: Option<Vec<u8>> = tx
        .query_row(
            "SELECT thread_id FROM imported_threads WHERE source = ?1 AND source_id = ?2",
            params![source, source_id],
            |row| row.get(0),
        )
        .optional()?;
    Ok(found
        .map(|bytes| ThreadId::from_bytes(&bytes))
        .transpose()?)
}

/// Creates the thread with its title, archive, metadata and tag, and keeps where it came from.
fn create(
    tx: &Transaction<'_>,
    thread: &ImportedThread,
    now: Timestamp,
) -> Result<ThreadId, DbError> {
    let id = ThreadId::new();
    let created_at = thread.created_at.as_millis();
    let changed = tx.execute(
        "INSERT INTO threads (id, workspace_id, checkout_id, title, archived, mutation_version,
         created_at, updated_at, primary_checkout_id)
         SELECT ?1, workspace_id, id, ?3, ?4, 0, ?5, ?5, ?6 FROM checkouts WHERE id = ?2",
        params![
            id.as_bytes(),
            thread.checkout.as_bytes(),
            clean_title(thread.title.as_deref()),
            thread.archived,
            created_at,
            thread.primary.as_ref().map(CheckoutId::as_bytes),
        ],
    )?;
    if changed == 0 {
        return Err(DbError::NotFound {
            entity: "checkout",
            id: thread.checkout.to_string(),
        });
    }
    crate::compaction_modes::store_automatic_default(tx, id, None)?;
    tx.execute(
        "INSERT INTO imported_threads (thread_id, source, source_id, imported_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?4)",
        params![
            id.as_bytes(),
            thread.source,
            thread.source_id,
            now.as_millis()
        ],
    )?;
    if let Some(metadata) = &thread.metadata {
        store_metadata(tx, id, metadata, now)?;
    }
    if let Some((name, color)) = &thread.tag {
        let tag = tag_named(tx, name, *color, now.as_millis())?;
        apply(tx, id, tag, now.as_millis())?;
    }
    Ok(id)
}

/// The tag with the name in any case, made with the color when no tag has it.
fn tag_named(tx: &Transaction<'_>, name: &str, color: TagColor, at: i64) -> Result<TagId, DbError> {
    let key = tag_name_key(name);
    let mut statement = tx.prepare("SELECT id, name FROM tags ORDER BY created_at, rowid")?;
    let rows = statement.query_map([], |row| {
        Ok((row.get::<_, Vec<u8>>(0)?, row.get::<_, String>(1)?))
    })?;
    for row in rows {
        let (id, other) = row?;
        if tag_name_key(&other) == key {
            return Ok(TagId::from_bytes(&id)?);
        }
    }
    Ok(insert_tag(tx, name, color, at)?.id)
}

/// Writes the summary, keywords and intents as the newest generation of the thread's metadata.
fn store_metadata(
    tx: &Transaction<'_>,
    thread: ThreadId,
    metadata: &ThreadMetadata,
    now: Timestamp,
) -> Result<(), DbError> {
    let keywords = serde_json::json!(metadata.keywords).to_string();
    let intents = serde_json::json!(metadata.intents).to_string();
    tx.execute(
        "INSERT INTO thread_metadata (thread_id, requested, generated, summary, keywords_json,
         intents_json, updated_at) VALUES (?1, 1, 1, ?2, ?3, ?4, ?5)
         ON CONFLICT (thread_id) DO UPDATE SET requested = requested + 1,
         generated = requested + 1, summary = excluded.summary,
         keywords_json = excluded.keywords_json, intents_json = excluded.intents_json,
         updated_at = excluded.updated_at",
        params![
            thread.as_bytes(),
            metadata.summary,
            keywords,
            intents,
            now.as_millis()
        ],
    )?;
    Ok(())
}

/// The keys of the thread's imported segments and the turn each one went into.
fn known_segments(
    tx: &Transaction<'_>,
    thread: ThreadId,
) -> Result<HashMap<String, TurnId>, DbError> {
    let mut statement =
        tx.prepare("SELECT source_key, turn_id FROM imported_segments WHERE thread_id = ?1")?;
    let rows = statement.query_map([thread.as_bytes()], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, Vec<u8>>(1)?))
    })?;
    let mut known = HashMap::new();
    for row in rows {
        let (key, turn) = row?;
        known.insert(key, TurnId::from_bytes(&turn)?);
    }
    Ok(known)
}

/// What entered from one turn.
struct Added {
    created: bool,
    segments: usize,
}

/// Imports the turn's new segments: in the turn that has some of its segments already, or in a
/// new turn at the end of the thread.
fn import_turn(
    tx: &Transaction<'_>,
    thread: ThreadId,
    turn: &ImportedTurn,
    known: &HashMap<String, TurnId>,
    now: Timestamp,
) -> Result<Added, DbError> {
    let fresh: Vec<&ImportedSegment> = turn
        .segments
        .iter()
        .filter(|segment| !known.contains_key(&segment.key))
        .collect();
    if fresh.is_empty() {
        return Ok(Added {
            created: false,
            segments: 0,
        });
    }
    let existing = turn
        .segments
        .iter()
        .find_map(|segment| known.get(&segment.key).copied());
    let (target, created) = match existing {
        Some(id) => (load_turn(tx, id)?, false),
        None => (insert_turn(tx, thread, turn, now)?, true),
    };
    let mut seen = HashSet::new();
    let mut statement = tx.prepare(
        "INSERT INTO imported_segments (thread_id, source_key, turn_id) VALUES (?1, ?2, ?3)
         ON CONFLICT (thread_id, source_key) DO NOTHING",
    )?;
    for segment in &fresh {
        if seen.insert(segment.key.as_str()) {
            statement.execute(params![
                thread.as_bytes(),
                segment.key,
                target.id.as_bytes()
            ])?;
        }
    }
    for (role, created_at, content) in messages(&fresh) {
        let mut inserted = insert_messages(tx, &target, role, &[content], created_at)?;
        let message = inserted
            .pop()
            .ok_or_else(|| unknown("messages", "nenhuma mensagem gravada"))?;
        if role == Role::User {
            tx.execute(
                "UPDATE threads SET last_prompted_at = MAX(COALESCE(last_prompted_at, ?2), ?2)
                 WHERE id = ?1",
                params![thread.as_bytes(), message.created_at.as_millis()],
            )?;
        }
    }
    Ok(Added {
        created,
        segments: seen.len(),
    })
}

/// Inserts the turn, already final, at the end of the thread.
fn insert_turn(
    tx: &Transaction<'_>,
    thread: ThreadId,
    turn: &ImportedTurn,
    now: Timestamp,
) -> Result<Turn, DbError> {
    if turn.state.is_open() {
        return Err(unknown("turns.state", turn.state.as_str()));
    }
    let runner = local_runner_in(tx, now)?;
    let index: u32 = tx.query_row(
        "SELECT COALESCE(MAX(turn_index) + 1, 0) FROM turns WHERE thread_id = ?1",
        [thread.as_bytes()],
        |row| row.get(0),
    )?;
    let id = TurnId::new();
    let columns = state_columns(&turn.state);
    tx.execute(
        "INSERT INTO turns (id, thread_id, turn_index, runner_id, provider_id, model_id, state,
         stop_reason, failure_category, failure_message, resume_at, started_at, finished_at,
         model_effort) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
        params![
            id.as_bytes(),
            thread.as_bytes(),
            index,
            runner.id.as_bytes(),
            turn.model.provider_id,
            turn.model.model_id,
            columns.state,
            columns.stop,
            columns.category,
            columns.message,
            columns.resume_at,
            turn.started_at.as_millis(),
            turn.finished_at.as_millis(),
            turn.model.effort.map(trama_core::Effort::as_str),
        ],
    )?;
    tx.execute(
        "UPDATE threads SET updated_at = MAX(updated_at, ?2) WHERE id = ?1",
        params![thread.as_bytes(), turn.finished_at.as_millis()],
    )?;
    load_turn(tx, id)
}

/// The segments as messages: the blocks of the consecutive segments of the same role in one
/// message, created when the first of them was.
fn messages(segments: &[&ImportedSegment]) -> Vec<(Role, Timestamp, Vec<ContentBlock>)> {
    let mut messages: Vec<(Role, Timestamp, Vec<ContentBlock>)> = Vec::new();
    for segment in segments
        .iter()
        .filter(|segment| !segment.content.is_empty())
    {
        match messages.last_mut() {
            Some((role, _, content)) if *role == segment.role => {
                content.extend(segment.content.iter().cloned());
            }
            _ => messages.push((segment.role, segment.created_at, segment.content.clone())),
        }
    }
    messages
}
