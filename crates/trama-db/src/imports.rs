//! The threads brought from another app (#192): each one keeps the id it had there and each
//! segment of its transcript a stable key, so importing again changes nothing and a thread that
//! grew there receives only the new segments.
//!
//! The images and the comments (#193) join the messages of the segments they belong to, each with
//! its own key, so a thread imported before them receives them in a later import.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};

use rusqlite::{OptionalExtension, Transaction, params};
use serde_json::Value;
use trama_core::external::{ExternalBlock, ExternalContent, MessageKind};
use trama_core::{
    CheckoutId, CommentGroup, Comments, ContentBlock, ImageBlock, Message, MessageId, ModelRef,
    Role, RunnerId, TagColor, TagId, ThreadId, ThreadMetadata, Timestamp, TurnId, TurnState,
    tag_name_key,
};

use crate::stored::unknown;
use crate::tags::{apply, insert_tag};
use crate::threads::clean_title;
use crate::turns::{
    MESSAGE_COLUMNS, insert_turn_messages, local_runner_in, open_turn_id, read_message,
    replace_content, state_columns,
};
use crate::{Db, DbError};

/// Stable import key of the ACP session notice.
pub const ACP_SESSION_NOTICE_KEY: &str = "trama:acp-session-notice";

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
    /// The images and the comments that join the messages of the segments, in order.
    pub additions: Vec<ImportedAddition>,
    /// Why a new thread cannot be continued in the Trama, such as the thread of an agent the Trama
    /// does not run (#194): the thread refuses every prompt with it. `None` for the others.
    pub read_only: Option<String>,
}

/// What joins the message of an imported segment, under its own stable key, which shares the
/// thread's keys with the segments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImportedAddition {
    /// An image of the person's message: the reference to it in the message's text, such as
    /// `![](delta-img://…)`, becomes the image; without the reference, the image joins the end of
    /// the message.
    Image {
        key: String,
        /// The person's segment whose message holds the image.
        segment: String,
        reference: String,
        image: ImageBlock,
    },
    /// A comment group the person's message delivered, about an excerpt of a segment's message.
    Comments {
        key: String,
        /// The person's segment whose message delivered the group.
        segment: String,
        /// The segment the excerpt is in, and its role; the group's message is set to the message
        /// of that segment that holds the excerpt.
        target: String,
        target_role: Role,
        group: CommentGroup,
        /// The comments of the other app that enter with the group for the first time.
        comments: usize,
    },
    /// A new name and output for the card of a tool call of an assistant segment, such as the
    /// call that started a subagent, whose output names the subagent's thread in the Trama once
    /// it is imported (#195).
    ToolCall {
        key: String,
        /// The assistant segment whose message holds the card.
        segment: String,
        tool_call_id: String,
        name: Option<String>,
        raw_output: serde_json::Value,
    },
}

impl ImportedAddition {
    /// The stable key.
    pub fn key(&self) -> &str {
        match self {
            Self::Image { key, .. } | Self::Comments { key, .. } | Self::ToolCall { key, .. } => {
                key
            }
        }
    }

    /// The segment whose message receives it.
    fn segment(&self) -> &str {
        match self {
            Self::Image { segment, .. }
            | Self::Comments { segment, .. }
            | Self::ToolCall { segment, .. } => segment,
        }
    }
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
    /// The images that entered.
    pub images: usize,
    /// The comments that entered.
    pub comments: usize,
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
        self.import_thread_with_images(thread, |_, _| true)
    }

    /// Imports a thread and calls `keep_image` before storing each image and its import key.
    /// A failed image can be tried again on the next import.
    pub fn import_thread_with_images(
        &mut self,
        thread: &ImportedThread,
        keep_image: impl FnMut(ThreadId, &ImageBlock) -> bool,
    ) -> Result<ImportOutcome, DbError> {
        self.import_thread_with_refusal(thread, keep_image)
            .map(|(outcome, _)| outcome)
    }

    /// Imports a thread and returns its effective read-only reason from the same transaction.
    pub fn import_thread_with_refusal(
        &mut self,
        thread: &ImportedThread,
        mut keep_image: impl FnMut(ThreadId, &ImageBlock) -> bool,
    ) -> Result<(ImportOutcome, Option<String>), DbError> {
        let mut seen = HashSet::new();
        let turns: Vec<ImportedTurn> = thread
            .turns
            .iter()
            .map(|turn| ImportedTurn {
                segments: turn
                    .segments
                    .iter()
                    .filter(|segment| seen.insert(segment.key.as_str()))
                    .map(|segment| ImportedSegment {
                        content: self.redacted(segment.content.clone()),
                        ..segment.clone()
                    })
                    .collect(),
                ..turn.clone()
            })
            .collect();
        let additions: Vec<ImportedAddition> = thread
            .additions
            .iter()
            .filter(|addition| seen.insert(addition.key()))
            .map(|addition| self.redacted_addition(addition.clone()))
            .collect();
        self.write_new_thread(|tx, clock| {
            let now = clock.now();
            let existing = find(tx, &thread.source, &thread.source_id)?;
            let (id, read_only, created) = match existing {
                Some((id, reason)) => (id, reason, false),
                None => (
                    create(tx, thread, now)?,
                    read_only_reason(thread).map(str::to_owned),
                    true,
                ),
            };
            let known = known_segments(tx, id)?;
            let mut imported = Imported {
                thread: id,
                turns: 0,
                segments: 0,
                images: 0,
                comments: 0,
            };
            let mut changed = false;
            let mut next_turn = reserve_before_notice(tx, id, &turns, &known, now)?;
            for turn in &turns {
                let added = import_turn(tx, id, turn, &known, now, &mut next_turn)?;
                imported.turns += usize::from(added.created);
                imported.segments += added.segments;
                changed |= added.changed;
            }
            changed |= import_additions(tx, &additions, &known, &mut imported, &mut keep_image)?;
            if created {
                return Ok(((ImportOutcome::Created(imported), read_only), Some(id)));
            }
            if !changed {
                return Ok(((ImportOutcome::Unchanged(id), read_only), None));
            }
            mark_updated(tx, id, thread.metadata.as_ref(), now)?;
            Ok(((ImportOutcome::Updated(imported), read_only), None))
        })
    }

    /// Additions can replace content that was already redacted when it was imported.
    fn redacted_addition(&self, mut addition: ImportedAddition) -> ImportedAddition {
        if let ImportedAddition::ToolCall { raw_output, .. } = &mut addition {
            let output = raw_output.take();
            *raw_output = match output
                .as_str()
                .and_then(|text| serde_json::from_str(text).ok())
            {
                Some(json) => Value::String(self.redacted_value(json).to_string()),
                None => self.redacted_value(output),
            };
            return addition;
        }
        let ImportedAddition::Comments {
            key,
            segment,
            target,
            target_role,
            group,
            comments,
        } = addition
        else {
            return addition;
        };
        let group = match self
            .redacted(vec![ContentBlock::Comments(Comments {
                groups: vec![group.clone()],
            })])
            .pop()
        {
            Some(ContentBlock::Comments(mut redacted)) if redacted.groups.len() == 1 => {
                redacted.groups.remove(0)
            }
            _ => group,
        };
        ImportedAddition::Comments {
            key,
            segment,
            target,
            target_role,
            group,
            comments,
        }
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

    /// Whether this thread came from an import, even if it has since run in Trama.
    pub fn is_imported_thread(&self, thread: ThreadId) -> Result<bool, DbError> {
        self.read(|tx| {
            Ok(tx.query_row(
                "SELECT EXISTS (SELECT 1 FROM imported_threads WHERE thread_id = ?1)",
                [thread.as_bytes()],
                |row| row.get(0),
            )?)
        })
    }

    /// Why the imported thread cannot be continued, if it is read-only (#194).
    pub fn imported_read_only(&self, thread: ThreadId) -> Result<Option<String>, DbError> {
        self.read(|tx| {
            Ok(tx
                .query_row(
                    "SELECT read_only FROM imported_threads WHERE thread_id = ?1",
                    [thread.as_bytes()],
                    |row| row.get::<_, Option<String>>(0),
                )
                .optional()?
                .flatten())
        })
    }

    /// The thread imported from `source` with the id `source_id` there, if there is one.
    pub fn imported_thread(
        &self,
        source: &str,
        source_id: &str,
    ) -> Result<Option<ThreadId>, DbError> {
        self.read(|tx| Ok(find(tx, source, source_id)?.map(|(id, _)| id)))
    }

    /// The local ids of all threads already imported from this source, in one snapshot.
    pub fn imported_threads(&self, source: &str) -> Result<BTreeMap<String, ThreadId>, DbError> {
        self.read(|tx| {
            let mut statement =
                tx.prepare("SELECT source_id, thread_id FROM imported_threads WHERE source = ?1")?;
            let rows = statement.query_map([source], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, Vec<u8>>(1)?))
            })?;
            rows.map(|row| {
                let (source_id, thread) = row?;
                Ok((source_id, ThreadId::from_bytes(&thread)?))
            })
            .collect()
        })
    }
}

/// The thread imported from `source` with the id `source_id` there.
fn find(
    tx: &Transaction<'_>,
    source: &str,
    source_id: &str,
) -> Result<Option<(ThreadId, Option<String>)>, DbError> {
    let found: Option<(Vec<u8>, Option<String>)> = tx
        .query_row(
            "SELECT thread_id, read_only FROM imported_threads WHERE source = ?1 AND source_id = ?2",
            params![source, source_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    Ok(found
        .map(|(bytes, reason)| ThreadId::from_bytes(&bytes).map(|id| (id, reason)))
        .transpose()?)
}

fn read_only_reason(thread: &ImportedThread) -> Option<&str> {
    thread
        .read_only
        .as_deref()
        .filter(|reason| !reason.is_empty())
}

/// Creates the thread with its title, archive, metadata and tag, and keeps where it came from and
/// why it is read-only, when it is.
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
        "INSERT INTO imported_threads (thread_id, source, source_id, imported_at, updated_at,
         read_only) VALUES (?1, ?2, ?3, ?4, ?4, ?5)",
        params![
            id.as_bytes(),
            thread.source,
            thread.source_id,
            now.as_millis(),
            read_only_reason(thread),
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
/// Grava as imagens e os comentários que a thread ainda não tem; diz se gravou algum.
fn import_additions(
    tx: &Transaction<'_>,
    additions: &[ImportedAddition],
    known: &HashMap<String, KnownSegment>,
    imported: &mut Imported,
    keep_image: &mut impl FnMut(ThreadId, &ImageBlock) -> bool,
) -> Result<bool, DbError> {
    if additions.is_empty() {
        return Ok(false);
    }
    let segments = known_segments(tx, imported.thread)?;
    let mut writer = AdditionWriter {
        tx,
        thread: imported.thread,
        segments: &segments,
        messages: HashMap::new(),
    };
    let mut changed = false;
    for addition in additions {
        if let ImportedAddition::Image { image, .. } = addition
            && !keep_image(imported.thread, image)
        {
            continue;
        }
        let already_added = known.contains_key(addition.key());
        if already_added
            && matches!(
                addition,
                ImportedAddition::Image { .. } | ImportedAddition::ToolCall { .. }
            )
        {
            continue;
        }
        match writer.add(addition, already_added)? {
            Some(Added::Image) => imported.images += 1,
            Some(Added::Comments(count)) => imported.comments += count,
            Some(Added::ToolCall) => {}
            None => continue,
        }
        changed = true;
    }
    Ok(changed)
}

/// Marca como atualizada uma thread importada antes que recebeu algo novo.
fn mark_updated(
    tx: &Transaction<'_>,
    id: ThreadId,
    metadata: Option<&ThreadMetadata>,
    now: Timestamp,
) -> Result<(), DbError> {
    tx.execute(
        "UPDATE threads SET mutation_version = mutation_version + 1,
         updated_at = MAX(updated_at, ?2) WHERE id = ?1",
        params![id.as_bytes(), now.as_millis()],
    )?;
    tx.execute(
        "UPDATE imported_threads SET updated_at = ?2 WHERE thread_id = ?1",
        params![id.as_bytes(), now.as_millis()],
    )?;
    if let Some(metadata) = metadata {
        store_metadata(tx, id, metadata, now)?;
    }
    Ok(())
}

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
struct KnownSegment {
    turn: TurnId,
    completed: bool,
    prose: Option<String>,
}

fn known_segments(
    tx: &Transaction<'_>,
    thread: ThreadId,
) -> Result<HashMap<String, KnownSegment>, DbError> {
    let mut statement = tx.prepare(
        "SELECT source_key, turn_id, turns.state = 'completed', prose FROM imported_segments
         JOIN turns ON turns.id = imported_segments.turn_id
         WHERE imported_segments.thread_id = ?1",
    )?;
    let rows = statement.query_map([thread.as_bytes()], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, Vec<u8>>(1)?,
            row.get(2)?,
            row.get(3)?,
        ))
    })?;
    let mut known = HashMap::new();
    for row in rows {
        let (key, turn, completed, prose) = row?;
        known.insert(
            key,
            KnownSegment {
                turn: TurnId::from_bytes(&turn)?,
                completed,
                prose,
            },
        );
    }
    Ok(known)
}

/// What entered from one turn.
struct TurnAdded {
    created: bool,
    changed: bool,
    segments: usize,
}

struct SegmentWrite<'a> {
    source: &'a ImportedSegment,
    content: Cow<'a, [ContentBlock]>,
}

/// The prose saved for a stable span lets a later export append its new suffix.
fn prose(segment: &ImportedSegment) -> Option<&str> {
    match segment.content.as_slice() {
        [ContentBlock::External(ExternalBlock::Message(message))]
            if message.kind == MessageKind::Agent =>
        {
            match message.content.as_slice() {
                [ExternalContent::Text { text }] => Some(text),
                _ => None,
            }
        }
        _ => None,
    }
}

fn suffix(segment: &ImportedSegment, previous: &KnownSegment) -> Option<Vec<ContentBlock>> {
    let text = prose(segment)?.strip_prefix(previous.prose.as_deref()?)?;
    if text.is_empty() {
        return None;
    }
    let mut content = segment.content.clone();
    if let [ContentBlock::External(ExternalBlock::Message(message))] = content.as_mut_slice() {
        message.content = vec![ExternalContent::Text {
            text: text.to_owned(),
        }];
    }
    Some(content)
}

/// Imports the turn's new segments: in the turn that has some of its segments already, or in a
/// new turn at the end of the thread.
fn import_turn(
    tx: &Transaction<'_>,
    thread: ThreadId,
    turn: &ImportedTurn,
    known: &HashMap<String, KnownSegment>,
    now: Timestamp,
    next_turn: &mut Option<NextTurn>,
) -> Result<TurnAdded, DbError> {
    let fresh: Vec<_> = turn
        .segments
        .iter()
        .filter_map(|segment| {
            let content = match known.get(&segment.key) {
                Some(previous) => Cow::Owned(suffix(segment, previous)?),
                None => Cow::Borrowed(segment.content.as_slice()),
            };
            Some(SegmentWrite {
                source: segment,
                content,
            })
        })
        .collect();
    let existing = turn
        .segments
        .iter()
        .find_map(|segment| known.get(&segment.key));
    if fresh.is_empty() {
        return Ok(TurnAdded {
            created: false,
            changed: match existing {
                Some(previous)
                    if !previous.completed && matches!(turn.state, TurnState::Completed { .. }) =>
                {
                    refresh_turn(tx, previous.turn, turn, false)?
                }
                _ => false,
            },
            segments: 0,
        });
    }
    let (target, created) = match existing {
        Some(previous) => {
            refresh_turn(tx, previous.turn, turn, true)?;
            (previous.turn, false)
        }
        None => (insert_turn(tx, thread, turn, now, next_turn)?, true),
    };
    // The new segments before the first known one, such as a subagent's report that opened a
    // turn imported before it (#195), go before the turn's messages.
    let leading = if created {
        0
    } else {
        turn.segments
            .iter()
            .position(|segment| known.contains_key(&segment.key))
            .unwrap_or(0)
    };
    let (before, after) = fresh.split_at(leading);
    store_segments(tx, thread, target, before, true)?;
    store_segments(tx, thread, target, after, false)?;
    Ok(TurnAdded {
        created,
        changed: true,
        segments: fresh.len(),
    })
}

fn store_segments(
    tx: &Transaction<'_>,
    thread: ThreadId,
    turn: TurnId,
    fresh: &[SegmentWrite<'_>],
    at_start: bool,
) -> Result<(), DbError> {
    let mut statement = tx.prepare(
        "INSERT INTO imported_segments (thread_id, source_key, turn_id, prose) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT (thread_id, source_key) DO UPDATE SET prose = excluded.prose",
    )?;
    for segment in fresh {
        statement.execute(params![
            thread.as_bytes(),
            segment.source.key,
            turn.as_bytes(),
            prose(segment.source)
        ])?;
    }
    let messages = messages(fresh);
    if !messages.is_empty() {
        let inserted = insert_turn_messages(
            tx,
            thread,
            turn,
            messages
                .iter()
                .map(|(role, at, blocks)| (*role, blocks.as_slice(), *at)),
        )?;
        if at_start && let Some(first) = inserted.first() {
            move_to_start(tx, turn, first.seq, inserted.len())?;
        }
    }
    if let Some(last_prompt) = messages
        .iter()
        .filter(|(role, _, _)| *role == Role::User)
        .map(|(_, at, _)| *at)
        .max()
    {
        tx.execute(
            "UPDATE threads SET last_prompted_at = MAX(COALESCE(last_prompted_at, ?2), ?2)
             WHERE id = ?1",
            params![thread.as_bytes(), last_prompt.as_millis()],
        )?;
    }
    Ok(())
}

/// Moves the `count` messages appended to the turn from `from` on before its other messages:
/// first every message above the turn's last `seq`, so no two ever share one.
fn move_to_start(
    tx: &Transaction<'_>,
    turn: TurnId,
    from: u32,
    count: usize,
) -> Result<(), DbError> {
    let count = u32::try_from(count).unwrap_or(u32::MAX);
    let end = from.saturating_add(count);
    tx.execute(
        "UPDATE messages SET seq = seq + ?2 WHERE turn_id = ?1",
        params![turn.as_bytes(), end],
    )?;
    tx.execute(
        "UPDATE messages SET seq = seq - ?2 - ?3 WHERE turn_id = ?1 AND seq >= ?2 + ?3",
        params![turn.as_bytes(), end, from],
    )?;
    tx.execute(
        "UPDATE messages SET seq = seq - ?2 + ?3 WHERE turn_id = ?1 AND seq >= ?2",
        params![turn.as_bytes(), end, count],
    )?;
    Ok(())
}

/// A newer export can finish a turn first observed without its response.
fn refresh_turn(
    tx: &Transaction<'_>,
    id: TurnId,
    turn: &ImportedTurn,
    has_new_segments: bool,
) -> Result<bool, DbError> {
    if turn.state.is_open() {
        return Err(unknown("turns.state", turn.state.as_str()));
    }
    let completed = if let TurnState::Completed { stop } = turn.state {
        tx.execute(
            "UPDATE turns SET state = 'completed', stop_reason = ?2
             WHERE id = ?1 AND state = 'cancelled'",
            params![id.as_bytes(), stop.as_str()],
        )? != 0
    } else {
        false
    };
    let changed = tx.execute(
        "UPDATE turns SET provider_id = ?2, model_id = ?3, model_effort = ?4,
         finished_at = MAX(finished_at, ?5)
         WHERE id = ?1 AND (state != 'completed' OR ?6) AND ?7",
        params![
            id.as_bytes(),
            turn.model.provider_id,
            turn.model.model_id,
            turn.model.effort.map(trama_core::Effort::as_str),
            turn.finished_at.as_millis(),
            matches!(turn.state, TurnState::Completed { .. }),
            has_new_segments || completed,
        ],
    )? != 0;
    Ok(changed)
}

struct NextTurn {
    runner: RunnerId,
    index: u32,
}

/// Makes room before the trailing notice while a thread still awaits its first local prompt.
fn reserve_before_notice(
    tx: &Transaction<'_>,
    thread: ThreadId,
    turns: &[ImportedTurn],
    known: &HashMap<String, KnownSegment>,
    now: Timestamp,
) -> Result<Option<NextTurn>, DbError> {
    let Some(notice) = known.get(ACP_SESSION_NOTICE_KEY) else {
        return Ok(None);
    };
    let added = turns
        .iter()
        .filter(|turn| {
            !turn.segments.is_empty()
                && turn
                    .segments
                    .iter()
                    .all(|segment| !known.contains_key(&segment.key))
        })
        .count();
    if added == 0 {
        return Ok(None);
    }
    let mut next = NextTurn::load(tx, thread, now)?;
    let moved = tx.execute(
        "UPDATE turns SET turn_index = turn_index + ?3
         WHERE id = ?1 AND turn_index + 1 = ?2",
        params![notice.turn.as_bytes(), next.index, added],
    )? != 0;
    if moved {
        next.index -= 1;
    }
    Ok(Some(next))
}

impl NextTurn {
    fn load(tx: &Transaction<'_>, thread: ThreadId, now: Timestamp) -> Result<Self, DbError> {
        if open_turn_id(tx, thread)?.is_some() {
            return Err(DbError::ImportWhileRunning {
                thread: thread.to_string(),
            });
        }
        let runner = local_runner_in(tx, now)?.id;
        let index = tx.query_row(
            "SELECT COALESCE(MAX(turn_index) + 1, 0) FROM turns WHERE thread_id = ?1",
            [thread.as_bytes()],
            |row| row.get(0),
        )?;
        Ok(Self { runner, index })
    }
}

/// Inserts the turn, already final, at the end of the thread.
fn insert_turn(
    tx: &Transaction<'_>,
    thread: ThreadId,
    turn: &ImportedTurn,
    now: Timestamp,
    next_turn: &mut Option<NextTurn>,
) -> Result<TurnId, DbError> {
    if turn.state.is_open() {
        return Err(unknown("turns.state", turn.state.as_str()));
    }
    let next = match next_turn {
        Some(next) => next,
        None => next_turn.insert(NextTurn::load(tx, thread, now)?),
    };
    let id = TurnId::new();
    let columns = state_columns(&turn.state);
    tx.execute(
        "INSERT INTO turns (id, thread_id, turn_index, runner_id, provider_id, model_id, state,
         stop_reason, failure_category, failure_message, resume_at, started_at, finished_at,
         model_effort) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
        params![
            id.as_bytes(),
            thread.as_bytes(),
            next.index,
            next.runner.as_bytes(),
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
    next.index += 1;
    Ok(id)
}

/// The segments as messages: the blocks of the consecutive segments of the same role in one
/// message, created when the first of them was.
fn messages(segments: &[SegmentWrite<'_>]) -> Vec<(Role, Timestamp, Vec<ContentBlock>)> {
    let mut messages: Vec<(Role, Timestamp, Vec<ContentBlock>)> = Vec::new();
    for SegmentWrite {
        source: segment,
        content: blocks,
    } in segments
        .iter()
        .filter(|segment| !segment.content.is_empty())
    {
        match messages.last_mut() {
            Some((role, at, content)) if *role == segment.role && *at == segment.created_at => {
                content.extend(blocks.iter().cloned());
            }
            _ => messages.push((segment.role, segment.created_at, blocks.to_vec())),
        }
    }
    messages
}

/// What an addition brought.
enum Added {
    Image,
    /// The comments of the other app that entered.
    Comments(usize),
    ToolCall,
}

struct AdditionWriter<'a, 'conn> {
    tx: &'a Transaction<'conn>,
    thread: ThreadId,
    segments: &'a HashMap<String, KnownSegment>,
    messages: HashMap<(TurnId, Role), Vec<Message>>,
}

impl AdditionWriter<'_, '_> {
    fn messages(&mut self, turn: TurnId, role: Role) -> Result<&mut Vec<Message>, DbError> {
        match self.messages.entry((turn, role)) {
            std::collections::hash_map::Entry::Occupied(entry) => Ok(entry.into_mut()),
            std::collections::hash_map::Entry::Vacant(entry) => {
                Ok(entry.insert(turn_messages(self.tx, turn, role)?))
            }
        }
    }

    /// Joins the addition to its segment's message and keeps its key.
    fn add(
        &mut self,
        addition: &ImportedAddition,
        already_added: bool,
    ) -> Result<Option<Added>, DbError> {
        let Some(turn) = self
            .segments
            .get(addition.segment())
            .map(|segment| segment.turn)
        else {
            return Ok(None);
        };
        if let ImportedAddition::ToolCall {
            tool_call_id,
            name,
            raw_output,
            ..
        } = addition
        {
            let card = (tool_call_id.as_str(), name.as_deref(), raw_output);
            return self.rewrite_tool_call(turn, addition.key(), card);
        }
        let group = self.comment_group(addition)?;
        let tx = self.tx;
        let Some(message) = self.messages(turn, Role::User)?.first_mut() else {
            return Ok(None);
        };
        let (content, added) = match (addition, group) {
            (
                ImportedAddition::Image {
                    reference, image, ..
                },
                _,
            ) => (with_image(&message.content, reference, image), Added::Image),
            (_, Some((group, _))) if already_added => {
                let Some((content, extra)) = extend_comments(&message.content, &group) else {
                    return Ok(None);
                };
                (content, Added::Comments(extra))
            }
            (_, Some((group, count))) => (
                with_comments(&message.content, group),
                Added::Comments(count),
            ),
            _ => return Ok(None),
        };
        *message = replace_content(tx, message.clone(), content)?;
        if !already_added {
            tx.execute(
                "INSERT INTO imported_segments (thread_id, source_key, turn_id, prose)
                 VALUES (?1, ?2, ?3, NULL)",
                params![self.thread.as_bytes(), addition.key(), turn.as_bytes()],
            )?;
        }
        Ok(Some(added))
    }

    /// Gives the card of the tool call its new name and output, and keeps the addition's key; `None`
    /// while the turn has no such card.
    fn rewrite_tool_call(
        &mut self,
        turn: TurnId,
        key: &str,
        (id, name, output): (&str, Option<&str>, &serde_json::Value),
    ) -> Result<Option<Added>, DbError> {
        let tx = self.tx;
        let thread = self.thread;
        for message in self.messages(turn, Role::Assistant)?.iter_mut() {
            let mut content = message.content.clone();
            let Some(card) = content.iter_mut().find_map(|block| match block {
                ContentBlock::External(ExternalBlock::ToolCall(card))
                    if card.tool_call_id.as_str() == id =>
                {
                    Some(card)
                }
                _ => None,
            }) else {
                continue;
            };
            if let Some(name) = name {
                card.name = Some(name.to_owned());
            }
            card.raw_output = Some(output.clone());
            *message = replace_content(tx, message.clone(), content)?;
            tx.execute(
                "INSERT INTO imported_segments (thread_id, source_key, turn_id, prose)
                 VALUES (?1, ?2, ?3, NULL)",
                params![thread.as_bytes(), key, turn.as_bytes()],
            )?;
            return Ok(Some(Added::ToolCall));
        }
        Ok(None)
    }

    fn comment_group(
        &mut self,
        addition: &ImportedAddition,
    ) -> Result<Option<(CommentGroup, usize)>, DbError> {
        let ImportedAddition::Comments {
            target,
            target_role,
            group,
            comments,
            ..
        } = addition
        else {
            return Ok(None);
        };
        let Some(turn) = self.segments.get(target).map(|segment| segment.turn) else {
            return Ok(None);
        };
        let messages = self.messages(turn, *target_role)?;
        Ok(
            target_message(messages, target, *target_role, group).map(|(message, offset)| {
                let group = CommentGroup {
                    message,
                    offset,
                    ..group.clone()
                };
                (group, *comments)
            }),
        )
    }
}

/// The turn's messages of the role, in order.
fn turn_messages(tx: &Transaction<'_>, turn: TurnId, role: Role) -> Result<Vec<Message>, DbError> {
    let mut statement = tx.prepare(&format!(
        "SELECT {MESSAGE_COLUMNS} FROM messages WHERE turn_id = ?1 AND role = ?2 ORDER BY seq"
    ))?;
    let rows = statement.query_map(params![turn.as_bytes(), role.as_str()], read_message)?;
    let mut messages = Vec::new();
    for row in rows {
        messages.push(row?.into_message()?.value);
    }
    Ok(messages)
}

/// The message of the segment that holds the excerpt: the first of its turn and role whose text
/// has it, or the first of them.
fn target_message(
    messages: &[Message],
    segment: &str,
    role: Role,
    group: &CommentGroup,
) -> Option<(MessageId, usize)> {
    if role == Role::Assistant
        && let Some(target) = external_target(messages, segment, group.offset, &group.quote)
    {
        return Some(target);
    }
    messages
        .iter()
        .find(|message| message_text(&message.content).contains(&group.quote))
        .or_else(|| messages.first())
        .map(|message| (message.id, group.offset))
}

/// An incremental import can split one external segment over several Trama messages.
fn external_target(
    messages: &[Message],
    segment: &str,
    mut offset: usize,
    quote: &str,
) -> Option<(MessageId, usize)> {
    for message in messages {
        for block in &message.content {
            let ContentBlock::External(ExternalBlock::Message(block)) = block else {
                continue;
            };
            if block.message_id != segment {
                continue;
            }
            for part in &block.content {
                let ExternalContent::Text { text } = part else {
                    continue;
                };
                if let Some(rest) = offset.checked_sub(text.len()) {
                    offset = rest;
                } else if text
                    .get(offset..)
                    .is_some_and(|tail| tail.starts_with(quote))
                {
                    return Some((message.id, offset));
                } else {
                    return None;
                }
            }
        }
    }
    None
}

fn extend_comments(
    content: &[ContentBlock],
    incoming: &CommentGroup,
) -> Option<(Vec<ContentBlock>, usize)> {
    let mut content = content.to_vec();
    let group = content
        .iter_mut()
        .filter_map(|block| match block {
            ContentBlock::Comments(comments) => Some(&mut comments.groups),
            _ => None,
        })
        .flatten()
        .find(|group| {
            group.same_chain(incoming) && incoming.comments.starts_with(&group.comments)
        })?;
    let extra = &incoming.comments[group.comments.len()..];
    if extra.is_empty() {
        return None;
    }
    group.comments.extend_from_slice(extra);
    Some((content, extra.len()))
}

/// The text of the blocks a person reads in the message.
fn message_text(content: &[ContentBlock]) -> String {
    let mut text = String::new();
    for block in content {
        match block {
            ContentBlock::Text { text: part } => text.push_str(part),
            ContentBlock::External(ExternalBlock::Message(message)) => {
                for part in &message.content {
                    if let ExternalContent::Text { text: part } = part {
                        text.push_str(part);
                    }
                }
            }
            _ => {}
        }
    }
    text
}

/// The content with the reference in a text block turned into the image, or with the image at
/// the end when no text block has the reference.
fn with_image(content: &[ContentBlock], reference: &str, image: &ImageBlock) -> Vec<ContentBlock> {
    let mut out = Vec::with_capacity(content.len() + 2);
    let mut placed = false;
    for block in content {
        match block {
            ContentBlock::Text { text } if !placed && !reference.is_empty() => {
                let Some(at) = text.find(reference) else {
                    out.push(block.clone());
                    continue;
                };
                let before = &text[..at];
                let after = &text[at + reference.len()..];
                if !before.trim().is_empty() {
                    out.push(ContentBlock::Text {
                        text: before.to_owned(),
                    });
                }
                out.push(ContentBlock::Image(image.clone()));
                if !after.trim().is_empty() {
                    out.push(ContentBlock::Text {
                        text: after.to_owned(),
                    });
                }
                placed = true;
            }
            _ => out.push(block.clone()),
        }
    }
    if !placed {
        out.push(ContentBlock::Image(image.clone()));
    }
    out
}

/// The content with the group in its comments block, made at the end when it has none.
fn with_comments(content: &[ContentBlock], group: CommentGroup) -> Vec<ContentBlock> {
    let mut out = content.to_vec();
    if let Some(ContentBlock::Comments(comments)) = out
        .iter_mut()
        .find(|block| matches!(block, ContentBlock::Comments(_)))
    {
        comments.groups.push(group);
    } else {
        out.push(ContentBlock::Comments(Comments {
            groups: vec![group],
        }));
    }
    out
}
