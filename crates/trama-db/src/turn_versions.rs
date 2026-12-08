//! The tree's state at the end of each turn (#205, L147): the end of a turn, of a provider or of an
//! ACP agent, syncs the thread's checkout and records the heads of the timeline mounted in it, tied
//! to the turn. The file pane reads a file as the thread's last turn left it.
//!
//! A state is kept once per timeline: a turn that left the tree as it was points to the state an
//! earlier turn recorded.

use std::fmt;
use std::path::{Path, PathBuf};

use rusqlite::{OptionalExtension, Transaction, params};
use trama_core::{CheckoutId, ThreadId, TimelineId, Timestamp, TreeId, TurnId};

use crate::trees::{self, FileContent};
use crate::turns::load_turn;
use crate::{Db, DbError, Heads, Synced};

/// The state of a checkout's tree that a turn left.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnVersion {
    pub turn: TurnId,
    pub checkout: CheckoutId,
    pub timeline: TimelineId,
    /// The recorded state: the turns that left the timeline in the same state share it.
    pub state: i64,
    pub heads: Heads,
    /// When the turn's end recorded it.
    pub recorded_at: Timestamp,
}

/// A file as a turn left it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnFile {
    pub turn: TurnId,
    /// The recorded state of the tree, as [`TurnVersion::state`]: the turns that left the tree as
    /// it was share it.
    pub state: i64,
    /// When the turn's end recorded the tree.
    pub recorded_at: Timestamp,
    /// The file's contents; none when the file did not exist at the end of the turn.
    pub content: Option<FileContent>,
}

/// The last tree state read on this connection. Its heads identify immutable contents.
pub struct VersionFiles {
    tree: TreeId,
    heads: Heads,
    files: Vec<trama_sync::File>,
}

impl fmt::Debug for VersionFiles {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VersionFiles")
            .field("tree", &self.tree)
            .field("files", &self.files.len())
            .finish_non_exhaustive()
    }
}

impl Db {
    /// Syncs the checkout, as [`Db::sync_checkout`], and records for the turn the state of the
    /// timeline mounted in it and in each repository inside it that synced.
    pub fn sync_turn(&mut self, turn: TurnId, checkout: CheckoutId) -> Result<Synced, DbError> {
        self.sync_inner(checkout, Some(turn))
    }

    /// Records only the checkout named by the caller, without syncing neighboring checkouts.
    pub fn sync_turn_only(
        &mut self,
        turn: TurnId,
        checkout: CheckoutId,
    ) -> Result<Synced, DbError> {
        Ok(self.sync_alone(checkout, Some(turn))?.0)
    }

    /// The states the turn recorded, one for each checkout, in the order they were recorded.
    pub fn turn_versions(&self, turn: TurnId) -> Result<Vec<TurnVersion>, DbError> {
        self.read(|tx| {
            load_turn(tx, turn)?;
            let mut statement = tx.prepare(
                "SELECT turn_versions.checkout_id, tree_versions.timeline_id, tree_versions.id,
                        tree_versions.heads, turn_versions.recorded_at
                 FROM turn_versions JOIN tree_versions ON tree_versions.id = turn_versions.version_id
                 WHERE turn_versions.turn_id = ?1
                 ORDER BY turn_versions.rowid",
            )?;
            let rows = statement.query_map([turn.as_bytes()], |row| {
                Ok((
                    row.get::<_, Vec<u8>>(0)?,
                    row.get::<_, Vec<u8>>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, Vec<u8>>(3)?,
                    row.get::<_, i64>(4)?,
                ))
            })?;
            rows.map(|row| {
                let (checkout, timeline, state, heads, recorded_at) = row?;
                Ok(TurnVersion {
                    turn,
                    checkout: CheckoutId::from_bytes(&checkout)?,
                    timeline: TimelineId::from_bytes(&timeline)?,
                    state,
                    heads: Heads::from_bytes(&heads)?,
                    recorded_at: Timestamp::from_millis(recorded_at),
                })
            })
            .collect()
        })
    }

    /// The file at the absolute `path` as the thread's last turn that recorded its checkout left
    /// it. The checkout is the one, among those the thread's turns recorded, whose folder holds
    /// the path most closely, as a repository inside the thread's checkout. None when no turn of
    /// the thread recorded a checkout that holds the path.
    pub fn turn_file(&self, thread: ThreadId, path: &Path) -> Result<Option<TurnFile>, DbError> {
        self.read(|tx| {
            let Some((checkout, relative)) = recorded_checkout(tx, thread, path)? else {
                return Ok(None);
            };
            let Some(last) = last_version(tx, thread, checkout)? else {
                return Ok(None);
            };
            let content = self.version_file(tx, &last, &relative)?;
            Ok(Some(TurnFile {
                turn: last.turn,
                state: last.state,
                recorded_at: last.recorded_at,
                content,
            }))
        })
    }

    fn version_file(
        &self,
        tx: &Transaction<'_>,
        last: &LastVersion,
        path: &Path,
    ) -> Result<Option<FileContent>, DbError> {
        let mut cache = self.turn_version_files.borrow_mut();
        if !cache
            .as_ref()
            .is_some_and(|version| version.tree == last.tree && version.heads == last.heads)
        {
            let tree = trees::load(tx, last.tree, trees::actor(tx)?)?;
            *cache = Some(VersionFiles {
                tree: last.tree,
                heads: last.heads.clone(),
                files: tree.files(&last.heads)?,
            });
        }
        let file = cache
            .iter()
            .flat_map(|version| &version.files)
            .find(|file| Path::new(&file.path) == path)
            .cloned();
        Ok(
            trees::timeline_files(tx, last.tree, file.into_iter().collect())?
                .pop()
                .map(|file| file.content),
        )
    }
}

pub fn record(
    tx: &Transaction<'_>,
    turn: TurnId,
    checkout: CheckoutId,
    timeline: TimelineId,
    heads: &Heads,
    now: Timestamp,
) -> Result<(), DbError> {
    load_turn(tx, turn)?;
    let state = state_of(tx, timeline, heads, now)?;
    tx.execute(
        "INSERT INTO turn_versions (turn_id, checkout_id, version_id, recorded_at)
         VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT (turn_id, checkout_id) DO UPDATE SET
             version_id = excluded.version_id,
             recorded_at = excluded.recorded_at",
        params![turn.as_bytes(), checkout.as_bytes(), state, now.as_millis()],
    )?;
    Ok(())
}

/// The id of the timeline's state with the heads, kept on first use.
fn state_of(
    tx: &Transaction<'_>,
    timeline: TimelineId,
    heads: &Heads,
    now: Timestamp,
) -> Result<i64, DbError> {
    let bytes = heads.to_bytes();
    tx.execute(
        "INSERT INTO tree_versions (timeline_id, heads, created_at) VALUES (?1, ?2, ?3)
         ON CONFLICT (timeline_id, heads) DO NOTHING",
        params![timeline.as_bytes(), bytes, now.as_millis()],
    )?;
    Ok(tx.query_row(
        "SELECT id FROM tree_versions WHERE timeline_id = ?1 AND heads = ?2",
        params![timeline.as_bytes(), bytes],
        |row| row.get(0),
    )?)
}

/// The checkout the thread's turns recorded whose folder holds the path most closely, and the
/// path relative to it.
fn recorded_checkout(
    tx: &Transaction<'_>,
    thread: ThreadId,
    path: &Path,
) -> Result<Option<(CheckoutId, PathBuf)>, DbError> {
    let mut statement = tx.prepare(
        "SELECT DISTINCT checkouts.id, checkouts.root_path
         FROM turn_versions
         JOIN turns ON turns.id = turn_versions.turn_id
         JOIN checkouts ON checkouts.id = turn_versions.checkout_id
         WHERE turns.thread_id = ?1",
    )?;
    let rows = statement.query_map([thread.as_bytes()], |row| {
        Ok((row.get::<_, Vec<u8>>(0)?, row.get::<_, String>(1)?))
    })?;
    let mut found: Option<(CheckoutId, PathBuf)> = None;
    let mut depth = 0;
    for row in rows {
        let (id, root) = row?;
        let root = PathBuf::from(root);
        let Ok(relative) = path.strip_prefix(&root) else {
            continue;
        };
        let components = root.components().count();
        if found.is_none() || components > depth {
            depth = components;
            found = Some((CheckoutId::from_bytes(&id)?, relative.to_path_buf()));
        }
    }
    Ok(found)
}

struct LastVersion {
    turn: TurnId,
    state: i64,
    tree: TreeId,
    heads: Heads,
    recorded_at: Timestamp,
}

/// The state of the checkout that the thread's last turn recording it left.
fn last_version(
    tx: &Transaction<'_>,
    thread: ThreadId,
    checkout: CheckoutId,
) -> Result<Option<LastVersion>, DbError> {
    let row = tx
        .query_row(
            "SELECT turns.id, timelines.tree_id, tree_versions.heads, turn_versions.recorded_at,
                    tree_versions.id
             FROM turn_versions
             JOIN turns ON turns.id = turn_versions.turn_id
             JOIN tree_versions ON tree_versions.id = turn_versions.version_id
             JOIN timelines ON timelines.id = tree_versions.timeline_id
             WHERE turns.thread_id = ?1 AND turn_versions.checkout_id = ?2
             ORDER BY turns.turn_index DESC
             LIMIT 1",
            params![thread.as_bytes(), checkout.as_bytes()],
            |row| {
                Ok((
                    row.get::<_, Vec<u8>>(0)?,
                    row.get::<_, Vec<u8>>(1)?,
                    row.get::<_, Vec<u8>>(2)?,
                    row.get::<_, i64>(3)?,
                    row.get::<_, i64>(4)?,
                ))
            },
        )
        .optional()?;
    row.map(|(turn, tree, heads, recorded_at, state)| {
        Ok(LastVersion {
            turn: TurnId::from_bytes(&turn)?,
            state,
            tree: TreeId::from_bytes(&tree)?,
            heads: Heads::from_bytes(&heads)?,
            recorded_at: Timestamp::from_millis(recorded_at),
        })
    })
    .transpose()
}
