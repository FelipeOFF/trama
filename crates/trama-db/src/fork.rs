//! The fork of a thread (L32, #142): a new thread that starts with the transcript of another
//! through one of its messages. The thread it came from does not change. The runtime gives the
//! fork its own copy of the checkout (L43); a fork of a thread without a project works in a copy
//! of the origin's folder.

use std::collections::HashMap;
use std::path::Path;

use rusqlite::{OptionalExtension, ToSql, Transaction, params};
use trama_core::{
    CheckoutId, CompactionId, ContentBlock, MessageId, MutationVersion, Thread, ThreadId,
    Timestamp, TurnId,
};

use crate::threads::load_thread;
use crate::turns::{ensure_accepts_prompt, open_turn_id};
use crate::{Db, DbError, Isolation, batch};

/// What the person forked the thread for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ForkKind {
    /// To go on from a point of the conversation ("Fork Thread", "Send to Fork").
    Plain,
    /// To walk through the changes of the thread ("Start Review").
    Review,
    /// To land the thread's changes with its land skill (the Merge button, #153).
    Land,
    /// To propose a land skill for the project ("Create Merge Skill", L61); the sidebar lists it
    /// with the plain forks.
    MergeSkill,
}

impl ForkKind {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Plain => "plain",
            Self::Review => "review",
            Self::Land => "land",
            Self::MergeSkill => "merge_skill",
        }
    }

    pub(crate) fn parse(text: &str) -> Result<Self, DbError> {
        match text {
            "plain" => Ok(Self::Plain),
            "review" => Ok(Self::Review),
            "land" => Ok(Self::Land),
            "merge_skill" => Ok(Self::MergeSkill),
            other => Err(crate::stored::unknown("fork_kind", other)),
        }
    }
}

/// What kind of child thread a thread is (#144, L53).
///
/// These are the kinds the reference's sidebar can hide (`SubthreadVisibility`): a plain fork, a
/// review, a thread of the Merge button (#153), or the thread of a subagent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ChildKind {
    /// A fork the person started to go on from a point of the conversation.
    Plain,
    /// A fork that walks through the changes ("Start Review").
    Review,
    /// A fork that runs the land skill (the Merge button, #153).
    Land,
    /// The thread of a subagent of the external agent of its parent (H11).
    Subagent,
    /// The thread of a native subagent of the Trama agent (#184), which the person can continue.
    NativeSubagent,
}

impl ChildKind {
    pub fn parse(text: &str) -> Result<Self, DbError> {
        match text {
            "plain" | "merge_skill" => Ok(Self::Plain),
            "review" => Ok(Self::Review),
            "land" => Ok(Self::Land),
            "subagent" => Ok(Self::Subagent),
            "native_subagent" => Ok(Self::NativeSubagent),
            other => Err(crate::stored::unknown("thread_forks.kind", other)),
        }
    }

    /// Whether it is the thread of a subagent, of the external agent or a native one.
    pub const fn is_subagent(self) -> bool {
        matches!(self, Self::Subagent | Self::NativeSubagent)
    }
}

/// The kind of the thread `{thread}` as a child, or `NULL` for a top-level thread.
pub const CHILD_KIND: &str = "(CASE
    WHEN EXISTS (SELECT 1 FROM thread_children WHERE thread_children.thread_id = {thread}
                 AND thread_children.profile IS NOT NULL)
        THEN 'native_subagent'
    WHEN EXISTS (SELECT 1 FROM thread_children WHERE thread_children.thread_id = {thread})
        THEN 'subagent'
    ELSE (SELECT kind FROM thread_forks WHERE thread_forks.thread_id = {thread}) END)";

/// The columns a copied turn keeps; the lease stays with the turn of the origin.
const TURN_COPY: &str = "turn_index, runner_id, provider_id, model_id, state, stop_reason, \
                         failure_category, failure_message, resume_at, input_tokens, \
                         output_tokens, cache_read_tokens, cache_write_tokens, started_at, \
                         finished_at, model_effort, cache_write_5m_tokens, \
                         cache_write_1h_tokens";

impl Db {
    /// Forks the thread: a new thread in its workspace and checkout, with its title, that starts
    /// with its finished turns through the message `through`, inclusive, or with all of them.
    ///
    /// The fork shows below the thread, as its child, and the person counts as having seen it.
    /// The compactions of the copied messages go with them, so the fork's requests read the
    /// conversation as the origin's did. Nothing of the origin changes. A message of the open
    /// turn refuses with [`DbError::MessageNotForkable`], a message of another thread with
    /// [`DbError::NotFound`], and an archived thread or one with its checkout unavailable refuses
    /// as a prompt does.
    pub fn fork_thread(
        &mut self,
        origin: ThreadId,
        through: Option<MessageId>,
        kind: ForkKind,
    ) -> Result<Thread, DbError> {
        self.insert_fork(origin, through, kind, false, None)
            .map(|(fork, _)| fork)
    }

    /// Creates a fork hidden until its isolation is recorded and reads the parent's isolation
    /// in the same snapshot as the transcript.
    pub fn stage_fork(
        &mut self,
        origin: ThreadId,
        through: Option<MessageId>,
        kind: ForkKind,
    ) -> Result<(Thread, Option<Isolation>), DbError> {
        self.stage_fork_with_default(origin, through, kind, None)
    }

    /// Stages the fork and copies its automatic compaction setting in the same transaction.
    pub fn stage_fork_with_default(
        &mut self,
        origin: ThreadId,
        through: Option<MessageId>,
        kind: ForkKind,
        automatic: Option<bool>,
    ) -> Result<(Thread, Option<Isolation>), DbError> {
        self.insert_fork(origin, through, kind, true, automatic)
    }

    fn insert_fork(
        &mut self,
        origin: ThreadId,
        through: Option<MessageId>,
        kind: ForkKind,
        pending: bool,
        automatic: Option<bool>,
    ) -> Result<(Thread, Option<Isolation>), DbError> {
        self.write_new_thread(|tx, clock| {
            let now = clock.now();
            let source = load_thread(tx, origin)?;
            check_origin(tx, &source, kind)?;
            let (turn_limit, seq_limit) = boundary(tx, origin, through)?;
            let fork = ThreadId::new();
            tx.execute(
                "INSERT INTO threads (id, workspace_id, checkout_id, primary_checkout_id, title,
                 archived, mutation_version, created_at, updated_at, last_prompted_at)
                 SELECT ?1, workspace_id, checkout_id, primary_checkout_id, title,
                        ?4, 0, ?2, ?2, last_prompted_at
                 FROM threads WHERE id = ?3",
                params![fork.as_bytes(), now.as_millis(), origin.as_bytes(), pending],
            )?;
            crate::compaction_modes::store_automatic_default(tx, fork, automatic)?;
            let fork = finish_fork(
                tx,
                (origin, fork),
                (turn_limit, seq_limit),
                (kind, pending),
                now,
            )?;
            if pending && kind == ForkKind::Land {
                tx.execute(
                    "UPDATE thread_forks SET land_origin_version = ?2 WHERE thread_id = ?1",
                    params![fork.id.as_bytes(), source.mutation_version.get()],
                )?;
            }
            let isolation = if pending {
                crate::isolation::isolation_of(tx, origin)?.filter(Isolation::is_live)
            } else {
                None
            };
            let id = fork.id;
            Ok(((fork, isolation), Some(id)))
        })
    }

    /// Forks a thread without a project as [`Db::fork_thread`] does, into the folder `root`, a
    /// copy of the origin's that the caller made: the fork `fork` is a thread without a project of
    /// its own, working in `root` (L43, #155).
    pub fn fork_thread_without_project(
        &mut self,
        fork: ThreadId,
        origin: ThreadId,
        through: Option<MessageId>,
        kind: ForkKind,
        (root, origin_version): (&Path, MutationVersion),
        automatic: Option<bool>,
    ) -> Result<Thread, DbError> {
        let seen = crate::no_project::seen(root)?;
        self.write_new_thread(|tx, clock| {
            let now = clock.now();
            let source = load_thread(tx, origin)?;
            check_origin(tx, &source, kind)?;
            if kind == ForkKind::Land && source.mutation_version != origin_version {
                return Err(DbError::LandSourceChanged);
            }
            let (turn_limit, seq_limit) = boundary(tx, origin, through)?;
            let checkout: CheckoutId = crate::no_project::insert_place(tx, &seen, now)?;
            tx.execute(
                "INSERT INTO threads (id, workspace_id, checkout_id, primary_checkout_id, title,
                 archived, mutation_version, created_at, updated_at, last_prompted_at)
                 SELECT ?1, checkouts.workspace_id, checkouts.id, NULL, threads.title,
                        0, 0, ?2, ?2, threads.last_prompted_at
                 FROM threads, checkouts WHERE threads.id = ?3 AND checkouts.id = ?4",
                params![
                    fork.as_bytes(),
                    now.as_millis(),
                    origin.as_bytes(),
                    checkout.as_bytes()
                ],
            )?;
            crate::compaction_modes::store_automatic_default(tx, fork, automatic)?;
            let created = finish_fork(
                tx,
                (origin, fork),
                (turn_limit, seq_limit),
                (kind, false),
                now,
            )?;
            Ok((created, Some(fork)))
        })
    }

    /// The threads that are forks of another (L47), in one read.
    pub fn fork_threads(&self) -> Result<std::collections::HashSet<ThreadId>, DbError> {
        self.read(|tx| {
            let mut statement = tx.prepare("SELECT thread_id FROM thread_forks")?;
            let ids = statement.query_map([], |row| row.get::<_, Vec<u8>>(0))?;
            ids.map(|id| Ok(ThreadId::from_bytes(&id?)?)).collect()
        })
    }

    /// The thread the fork came from and what for, if the thread is a fork.
    pub fn fork_origin(&self, thread: ThreadId) -> Result<Option<(ThreadId, ForkKind)>, DbError> {
        self.read(|tx| {
            let found: Option<(Vec<u8>, String)> = tx
                .query_row(
                    "SELECT parent_thread_id, kind FROM thread_forks WHERE thread_id = ?1",
                    [thread.as_bytes()],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            found
                .map(|(parent, kind)| Ok((ThreadId::from_bytes(&parent)?, ForkKind::parse(&kind)?)))
                .transpose()
        })
    }

    pub fn fork_parent(&self, thread: ThreadId) -> Result<Option<ThreadId>, DbError> {
        self.read(|tx| {
            tx.query_row(
                "SELECT parent_thread_id FROM thread_forks WHERE thread_id = ?1",
                [thread.as_bytes()],
                |row| row.get::<_, Vec<u8>>(0),
            )
            .optional()?
            .map(|parent| ThreadId::from_bytes(&parent))
            .transpose()
            .map_err(DbError::from)
        })
    }

    /// The copied IDs of the messages a new prompt quotes in a fork.
    pub fn fork_comment_targets(
        &self,
        origin: ThreadId,
        fork: ThreadId,
        targets: &[MessageId],
    ) -> Result<HashMap<MessageId, MessageId>, DbError> {
        let ids: Vec<&dyn ToSql> = targets
            .iter()
            .map(|id| id.as_bytes() as &dyn ToSql)
            .collect();
        self.read(|tx| {
            let pairs = batch::select(
                tx,
                "SELECT source.id, copied.id FROM messages AS source
                 JOIN turns AS source_turn ON source_turn.id = source.turn_id
                 JOIN turns AS copied_turn ON copied_turn.thread_id = ?1
                      AND copied_turn.turn_index = source_turn.turn_index
                 JOIN messages AS copied ON copied.turn_id = copied_turn.id
                      AND copied.seq = source.seq
                 WHERE source.thread_id = ?2 AND source.id IN ({list})",
                &[fork.as_bytes(), origin.as_bytes()],
                &ids,
                read_target_pair,
            )?;
            target_map(pairs)
        })
    }
}

fn check_origin(tx: &Transaction<'_>, origin: &Thread, kind: ForkKind) -> Result<(), DbError> {
    ensure_accepts_prompt(tx, origin)?;
    if kind == ForkKind::Land && open_turn_id(tx, origin.id)?.is_some() {
        return Err(DbError::LandWhileRunning);
    }
    Ok(())
}

pub fn check_published(conn: &rusqlite::Connection, id: ThreadId) -> Result<(), DbError> {
    let pending: bool = conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM thread_forks WHERE thread_id = ?1 AND pending)",
        [id.as_bytes()],
        |row| row.get(0),
    )?;
    if pending {
        return Err(DbError::NotFound {
            entity: "thread",
            id: id.to_string(),
        });
    }
    Ok(())
}

pub fn publish(tx: &Transaction<'_>, id: ThreadId) -> Result<(), DbError> {
    let changed_origin: bool = tx.query_row(
        "SELECT EXISTS (
            SELECT 1 FROM thread_forks AS fork JOIN threads AS parent ON parent.id = fork.parent_thread_id
            WHERE fork.thread_id = ?1 AND fork.pending
              AND fork.land_origin_version <> parent.mutation_version
        )",
        [id.as_bytes()],
        |row| row.get(0),
    )?;
    if changed_origin {
        return Err(DbError::LandSourceChanged);
    }
    let changed = tx.execute(
        "UPDATE thread_forks SET pending = 0, land_origin_version = NULL
         WHERE thread_id = ?1 AND pending",
        [id.as_bytes()],
    )?;
    if changed != 0 {
        tx.execute(
            "UPDATE threads SET archived = 0 WHERE id = ?1",
            [id.as_bytes()],
        )?;
    }
    Ok(())
}

/// Links the new fork to its origin, copies the transcript through the boundary and counts the
/// fork as seen.
fn finish_fork(
    tx: &Transaction<'_>,
    (origin, fork): (ThreadId, ThreadId),
    (turn_limit, seq_limit): (i64, i64),
    (kind, pending): (ForkKind, bool),
    now: Timestamp,
) -> Result<Thread, DbError> {
    tx.execute(
        "INSERT INTO thread_forks (thread_id, parent_thread_id, kind, created_at, pending)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            fork.as_bytes(),
            origin.as_bytes(),
            kind.as_str(),
            now.as_millis(),
            pending
        ],
    )?;
    copy_transcript(tx, origin, fork, turn_limit, seq_limit)?;
    crate::attachments::copy(tx, origin, fork)?;
    tx.execute(
        "INSERT INTO thread_reads (thread_id, opened_at, seen_turn)
                 VALUES (?1, ?2, (SELECT max(turn_index) FROM turns WHERE thread_id = ?1))",
        params![fork.as_bytes(), now.as_millis()],
    )?;
    load_thread(tx, fork)
}

/// Locates the chosen message inside the write transaction, before any data is copied.
fn boundary(
    tx: &Transaction<'_>,
    origin: ThreadId,
    through: Option<MessageId>,
) -> Result<(i64, i64), DbError> {
    let Some(id) = through else {
        return Ok((i64::MAX, i64::MAX));
    };
    let (index, seq, finished): (i64, i64, bool) = tx
        .query_row(
            "SELECT turns.turn_index, messages.seq, turns.finished_at IS NOT NULL
             FROM messages JOIN turns ON turns.id = messages.turn_id
             WHERE messages.id = ?1 AND messages.thread_id = ?2",
            params![id.as_bytes(), origin.as_bytes()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?
        .ok_or_else(|| DbError::NotFound {
            entity: "mensagem",
            id: id.to_string(),
        })?;
    if !finished {
        return Err(DbError::MessageNotForkable {
            message: id.to_string(),
        });
    }
    Ok((index, seq))
}

fn copy_transcript(
    tx: &Transaction<'_>,
    origin: ThreadId,
    fork: ThreadId,
    turn_limit: i64,
    seq_limit: i64,
) -> Result<(), DbError> {
    tx.execute_batch(
        "CREATE TEMP TABLE fork_ids (
            kind TEXT NOT NULL, original BLOB NOT NULL, copy BLOB NOT NULL,
            PRIMARY KEY (kind, original)
        ) WITHOUT ROWID, STRICT;",
    )?;
    map_ids(
        tx,
        "turn",
        "SELECT id FROM turns
         WHERE thread_id = ?1 AND finished_at IS NOT NULL AND turn_index <= ?2",
        params![origin.as_bytes(), turn_limit],
        || *TurnId::new().as_bytes(),
    )?;
    tx.execute(
        &format!(
            "INSERT INTO turns (id, thread_id, {TURN_COPY})
             SELECT mapping.copy, ?1, {TURN_COPY}
             FROM turns JOIN fork_ids AS mapping ON mapping.original = turns.id
             WHERE mapping.kind = 'turn'"
        ),
        [fork.as_bytes()],
    )?;
    tx.execute(
        "INSERT INTO turn_image_warnings (turn_id, image_count)
         SELECT mapping.copy, image_count FROM turn_image_warnings
         JOIN fork_ids AS mapping ON mapping.original = turn_id AND mapping.kind = 'turn'",
        [],
    )?;
    // A copied turn that ran in another app keeps its model there for display (L126).
    tx.execute(
        "INSERT INTO imported_segments (thread_id, source_key, turn_id)
         SELECT ?1, source_key, mapping.copy FROM imported_segments
         JOIN fork_ids AS mapping ON mapping.original = turn_id AND mapping.kind = 'turn'",
        [fork.as_bytes()],
    )?;
    tx.execute(
        "INSERT INTO tool_durations (turn_id, tool_use_id, duration_ms)
         SELECT mapping.copy, tool_use_id, duration_ms FROM tool_durations
         JOIN fork_ids AS mapping ON mapping.original = turn_id AND mapping.kind = 'turn'",
        [],
    )?;
    map_ids(
        tx,
        "message",
        "SELECT messages.id FROM messages
         JOIN turns ON turns.id = messages.turn_id
         JOIN fork_ids AS mapping ON mapping.original = turns.id AND mapping.kind = 'turn'
         WHERE turns.turn_index < ?1 OR messages.seq <= ?2",
        params![turn_limit, seq_limit],
        || *MessageId::new().as_bytes(),
    )?;
    tx.execute(
        "INSERT INTO messages (id, thread_id, turn_id, seq, role, content_json,
                               content_version, created_at)
         SELECT message.copy, ?1, turn.copy, seq, role, content_json, content_version, created_at
         FROM messages
         JOIN fork_ids AS message ON message.original = messages.id AND message.kind = 'message'
         JOIN fork_ids AS turn ON turn.original = messages.turn_id AND turn.kind = 'turn'",
        [fork.as_bytes()],
    )?;
    remap_copied_comments(tx, fork)?;
    copy_compactions(tx, origin, fork)?;
    copy_tool_outputs(tx, origin, fork, turn_limit)?;
    copy_rail_marks(tx, turn_limit, seq_limit)?;
    tx.execute_batch("DROP TABLE temp.fork_ids")?;
    Ok(())
}

fn read_target_pair(row: &rusqlite::Row<'_>) -> rusqlite::Result<(Vec<u8>, Vec<u8>)> {
    Ok((row.get(0)?, row.get(1)?))
}

fn target_map(pairs: Vec<(Vec<u8>, Vec<u8>)>) -> Result<HashMap<MessageId, MessageId>, DbError> {
    pairs
        .into_iter()
        .map(|(old, new)| Ok((MessageId::from_bytes(&old)?, MessageId::from_bytes(&new)?)))
        .collect()
}

fn remap_copied_comments(tx: &Transaction<'_>, fork: ThreadId) -> Result<(), DbError> {
    let mut statement = tx.prepare(
        "SELECT id, content_version, content_json FROM messages
         WHERE thread_id = ?1 AND role = 'user' AND EXISTS (
             SELECT 1 FROM json_each(content_json, '$.blocks') AS block
             WHERE block.value ->> '$.type' = 'comments'
         )",
    )?;
    let messages = statement
        .query_map([fork.as_bytes()], |row| {
            Ok((
                row.get::<_, Vec<u8>>(0)?,
                row.get(1)?,
                row.get::<_, String>(2)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    if messages.is_empty() {
        return Ok(());
    }
    let mut statement = tx.prepare("SELECT original, copy FROM fork_ids WHERE kind = 'message'")?;
    let targets = target_map(
        statement
            .query_map([], read_target_pair)?
            .collect::<Result<_, _>>()?,
    )?;
    let mut changed = Vec::new();
    for (id, version, json) in messages {
        let mut content = crate::content::decode(version, &json)?.value;
        remap_comment_targets(&mut content, &targets);
        let (version, json) = crate::content::encode(&content)?;
        changed.push((id, version, json));
    }
    let rows: Vec<[&dyn ToSql; 3]> = changed
        .iter()
        .map(|(id, version, json)| [id as &dyn ToSql, version, json])
        .collect();
    batch::rows(
        tx,
        "UPDATE messages SET content_version = mapped.column2, content_json = mapped.column3
         FROM (VALUES {rows}) AS mapped WHERE messages.id = mapped.column1",
        &rows,
    )
}

/// Moves comment anchors to the messages copied into a fork.
pub fn remap_comment_targets(
    content: &mut [ContentBlock],
    targets: &HashMap<MessageId, MessageId>,
) {
    for block in content {
        if let ContentBlock::Comments(comments) = block {
            for group in &mut comments.groups {
                if let Some(&copied) = targets.get(&group.message) {
                    group.message = copied;
                }
            }
        }
    }
}

/// The summaries of the turns the fork copies whole and the bookmarks of the messages it copies
/// (#171). The turn the fork cuts keeps no summary: it summed up messages the fork leaves out.
fn copy_rail_marks(tx: &Transaction<'_>, turn_limit: i64, seq_limit: i64) -> Result<(), DbError> {
    tx.execute(
        "INSERT INTO turn_summaries (turn_id, summary, created_at)
         SELECT turn.copy, summary, turn_summaries.created_at FROM turn_summaries
         JOIN turns ON turns.id = turn_summaries.turn_id
         JOIN fork_ids AS turn ON turn.original = turn_summaries.turn_id AND turn.kind = 'turn'
         WHERE turns.turn_index < ?1 OR NOT EXISTS (
             SELECT 1 FROM messages WHERE messages.turn_id = turns.id AND messages.seq > ?2
         )",
        params![turn_limit, seq_limit],
    )?;
    tx.execute(
        "INSERT INTO message_bookmarks (message_id, created_at)
         SELECT message.copy, created_at FROM message_bookmarks
         JOIN fork_ids AS message ON message.original = message_bookmarks.message_id
                                 AND message.kind = 'message'",
        [],
    )?;
    Ok(())
}

fn map_ids(
    tx: &Transaction<'_>,
    kind: &str,
    query: &str,
    args: impl rusqlite::Params,
    mut new_id: impl FnMut() -> [u8; 16],
) -> Result<(), DbError> {
    let mut statement = tx.prepare(query)?;
    let ids = statement
        .query_map(args, |row| Ok((row.get::<_, Vec<u8>>(0)?, new_id())))?
        .collect::<Result<Vec<_>, _>>()?;
    let rows: Vec<[&dyn ToSql; 3]> = ids
        .iter()
        .map(|(original, copy)| [&kind as &dyn ToSql, original, copy])
        .collect();
    batch::insert(tx, "temp.fork_ids", ["kind", "original", "copy"], "", &rows)
}

/// The retained outputs of the copied turns and the copied results in the boundary turn.
fn copy_tool_outputs(
    tx: &Transaction<'_>,
    origin: ThreadId,
    fork: ThreadId,
    turn_limit: i64,
) -> Result<(), DbError> {
    tx.execute(
        "INSERT INTO tool_outputs (thread_id, handle, turn_id, tool_use_id, pages, created_at)
         SELECT ?1, handle, turn.copy, tool_use_id, pages, created_at
         FROM tool_outputs
         JOIN turns ON turns.id = tool_outputs.turn_id
         JOIN fork_ids AS turn ON turn.original = tool_outputs.turn_id AND turn.kind = 'turn'
         WHERE tool_outputs.thread_id = ?2 AND (
             turns.turn_index < ?3 OR EXISTS (
                 SELECT 1 FROM messages
                 JOIN json_each(CASE WHEN content_version = 1 THEN content_json
                                     ELSE json_extract(content_json, '$.blocks') END) AS block
                 WHERE messages.thread_id = ?1 AND messages.turn_id = turn.copy
                   AND block.value ->> '$.type' = 'tool_result'
                   AND block.value ->> '$.tool_use_id' = tool_outputs.tool_use_id
             )
         )",
        params![fork.as_bytes(), origin.as_bytes(), turn_limit],
    )?;
    tx.execute(
        "INSERT INTO tool_output_pages (thread_id, handle, page, content)
         SELECT ?1, handle, page, content FROM tool_output_pages
         WHERE thread_id = ?2
           AND handle IN (SELECT handle FROM tool_outputs WHERE thread_id = ?1)",
        params![fork.as_bytes(), origin.as_bytes()],
    )?;
    Ok(())
}

fn copy_compactions(tx: &Transaction<'_>, origin: ThreadId, fork: ThreadId) -> Result<(), DbError> {
    const COPIED: &str = "FROM thread_compactions AS compaction
         JOIN fork_ids AS turn ON turn.original = compaction.turn_id AND turn.kind = 'turn'
         JOIN fork_ids AS message ON message.original = compaction.through AND message.kind = 'message'";
    map_ids(
        tx,
        "compaction",
        &format!("SELECT compaction.id {COPIED} WHERE compaction.thread_id = ?1"),
        [origin.as_bytes()],
        || *CompactionId::new().as_bytes(),
    )?;
    tx.execute(
        &format!(
            "INSERT INTO thread_compactions (id, thread_id, turn_id, through, content_json,
                                             content_version, created_at)
             SELECT mapping.copy, ?1, turn.copy, message.copy, content_json,
                    content_version, created_at
             {COPIED}
             JOIN fork_ids AS mapping ON mapping.original = compaction.id
             WHERE mapping.kind = 'compaction'
             ORDER BY compaction.created_at, compaction.rowid"
        ),
        [fork.as_bytes()],
    )?;
    tx.execute(
        "INSERT INTO manual_compactions (id)
         SELECT mapping.copy FROM manual_compactions manual
         JOIN fork_ids mapping ON mapping.original = manual.id AND mapping.kind = 'compaction'",
        [],
    )?;
    Ok(())
}
