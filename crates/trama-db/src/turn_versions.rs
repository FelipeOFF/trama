//! The tree's state at the start and at the end of each turn (#205, L147, L172): a turn, of a
//! provider or of an ACP agent, syncs the thread's checkout before its tools and at its end, and
//! records the heads of the timeline mounted in it, tied to the turn. The file pane reads a file as
//! it was before the thread's last turn, as the reference's "Recorded version", and the diff of
//! the last turn (#206) starts from the same state.
//!
//! A state is kept once per timeline: a turn that found or left the tree as an earlier record did
//! points to the state that record kept.

use std::fmt;
use std::path::{Path, PathBuf};

use rusqlite::{OptionalExtension, Transaction, params};
use trama_core::{CheckoutId, ThreadId, TimelineId, Timestamp, TreeId, TurnId};

use crate::trees::{self, FileContent};
use crate::turns::load_turn;
use crate::{Db, DbError, Heads, Synced};

/// When in a turn its state of the tree was recorded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TurnMoment {
    /// Before the turn's tools, with the person's edits since the turn before.
    Start,
    /// When the turn ends.
    End,
}

impl TurnMoment {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::End => "end",
        }
    }

    fn parse(text: &str) -> Result<Self, DbError> {
        match text {
            "start" => Ok(Self::Start),
            "end" => Ok(Self::End),
            other => Err(crate::stored::unknown("turn_versions.moment", other)),
        }
    }
}

/// The state of a checkout's tree that a turn found at its start or left at its end.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnVersion {
    pub turn: TurnId,
    pub checkout: CheckoutId,
    pub moment: TurnMoment,
    pub timeline: TimelineId,
    /// The recorded state: the turns that left the timeline in the same state share it.
    pub state: i64,
    pub heads: Heads,
    /// When the turn recorded it.
    pub recorded_at: Timestamp,
}

/// A file as it was before a turn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnFile {
    pub turn: TurnId,
    /// The recorded state of the tree, as [`TurnVersion::state`]: the turns that left the tree as
    /// it was share it.
    pub state: i64,
    /// When the turn's start recorded the tree.
    pub recorded_at: Timestamp,
    /// The file's contents; none when the file did not exist before the turn.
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
    /// Syncs the checkout, as [`Db::sync_checkout`], and records for the turn, at the moment, the
    /// state of the timeline mounted in it and in each repository inside it that synced. A second
    /// start of the same turn, as when it resumes, keeps the first; a second end replaces the
    /// first.
    pub fn sync_turn(
        &mut self,
        turn: TurnId,
        moment: TurnMoment,
        checkout: CheckoutId,
    ) -> Result<Synced, DbError> {
        self.sync_inner(checkout, Some((turn, moment)))
    }

    /// As [`Db::sync_turn`], for the checkout only, without the checkouts inside it.
    pub fn sync_turn_only(
        &mut self,
        turn: TurnId,
        moment: TurnMoment,
        checkout: CheckoutId,
    ) -> Result<Synced, DbError> {
        Ok(self.sync_alone(checkout, Some((turn, moment)))?.0)
    }

    /// The states the turn recorded, for each checkout and moment, in the order they were
    /// recorded.
    pub fn turn_versions(&self, turn: TurnId) -> Result<Vec<TurnVersion>, DbError> {
        self.read(|tx| {
            load_turn(tx, turn)?;
            let mut statement = tx.prepare(&format!(
                "SELECT {VERSION_COLUMNS} FROM turn_versions {VERSION_JOINS}
                 WHERE turn_versions.turn_id = ?1
                 ORDER BY turn_versions.rowid"
            ))?;
            let rows = statement.query_map([turn.as_bytes()], read_version)?;
            rows.map(|row| Ok(row?.into_version()?.0)).collect()
        })
    }

    /// The state of the checkout before the thread's last turn: what the start of the last turn
    /// that recorded the checkout found, the base of the diff of the last turn (#206). None when
    /// no turn of the thread recorded the checkout, or its last one did not record its start.
    pub fn before_last_turn(
        &self,
        thread: ThreadId,
        checkout: CheckoutId,
    ) -> Result<Option<TurnVersion>, DbError> {
        self.read(|tx| Ok(before_last_turn(tx, thread, checkout)?.map(|(version, _)| version)))
    }

    /// The file at the absolute `path` as it was before the thread's last turn, as
    /// [`Db::before_last_turn`] has it. The checkout is the one, among those the thread's turns
    /// recorded, whose folder holds the path most closely, as a repository inside the thread's
    /// checkout. None when there is no such state.
    pub fn file_before_last_turn(
        &self,
        thread: ThreadId,
        path: &Path,
    ) -> Result<Option<TurnFile>, DbError> {
        self.read(|tx| {
            let Some((checkout, relative)) = recorded_checkout(tx, thread, path)? else {
                return Ok(None);
            };
            let Some((version, tree)) = before_last_turn(tx, thread, checkout)? else {
                return Ok(None);
            };
            let content = self.version_file(tx, tree, &version.heads, &relative)?;
            Ok(Some(TurnFile {
                turn: version.turn,
                state: version.state,
                recorded_at: version.recorded_at,
                content,
            }))
        })
    }

    fn version_file(
        &self,
        tx: &Transaction<'_>,
        tree: TreeId,
        heads: &Heads,
        path: &Path,
    ) -> Result<Option<FileContent>, DbError> {
        let mut cache = self.turn_version_files.borrow_mut();
        if !cache
            .as_ref()
            .is_some_and(|version| version.tree == tree && version.heads == *heads)
        {
            let document = trees::load(tx, tree, trees::actor(tx)?)?;
            *cache = Some(VersionFiles {
                tree,
                heads: heads.clone(),
                files: document.files(heads)?,
            });
        }
        let file = cache
            .iter()
            .flat_map(|version| &version.files)
            .find(|file| Path::new(&file.path) == path)
            .cloned();
        Ok(trees::timeline_files(tx, tree, file.into_iter().collect())?
            .pop()
            .map(|file| file.content))
    }
}

/// The turn and the moment a sync records, at the time of the sync.
#[derive(Debug, Clone, Copy)]
pub struct At {
    pub turn: TurnId,
    pub moment: TurnMoment,
    pub now: Timestamp,
}

/// Records the state of the checkout's timeline for the turn at the moment, in the sync's
/// transaction. A second start keeps the first; a second end replaces the first.
pub fn record(
    tx: &Transaction<'_>,
    at: At,
    checkout: CheckoutId,
    timeline: TimelineId,
    heads: &Heads,
) -> Result<(), DbError> {
    load_turn(tx, at.turn)?;
    let state = state_of(tx, timeline, heads, at.now)?;
    let conflict = match at.moment {
        TurnMoment::Start => "DO NOTHING",
        TurnMoment::End => {
            "DO UPDATE SET version_id = excluded.version_id, recorded_at = excluded.recorded_at"
        }
    };
    tx.execute(
        &format!(
            "INSERT INTO turn_versions (turn_id, checkout_id, moment, version_id, recorded_at)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT (turn_id, checkout_id, moment) {conflict}"
        ),
        params![
            at.turn.as_bytes(),
            checkout.as_bytes(),
            at.moment.as_str(),
            state,
            at.now.as_millis()
        ],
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

const VERSION_COLUMNS: &str = "turn_versions.turn_id, turn_versions.checkout_id, \
     turn_versions.moment, tree_versions.timeline_id, tree_versions.id, tree_versions.heads, \
     turn_versions.recorded_at, timelines.tree_id";

const VERSION_JOINS: &str = "JOIN tree_versions ON tree_versions.id = turn_versions.version_id
     JOIN timelines ON timelines.id = tree_versions.timeline_id";

struct RawVersion {
    turn: Vec<u8>,
    checkout: Vec<u8>,
    moment: String,
    timeline: Vec<u8>,
    state: i64,
    heads: Vec<u8>,
    recorded_at: i64,
    tree: Vec<u8>,
}

fn read_version(row: &rusqlite::Row<'_>) -> rusqlite::Result<RawVersion> {
    Ok(RawVersion {
        turn: row.get(0)?,
        checkout: row.get(1)?,
        moment: row.get(2)?,
        timeline: row.get(3)?,
        state: row.get(4)?,
        heads: row.get(5)?,
        recorded_at: row.get(6)?,
        tree: row.get(7)?,
    })
}

impl RawVersion {
    /// The version, with the tree of its timeline.
    fn into_version(self) -> Result<(TurnVersion, TreeId), DbError> {
        Ok((
            TurnVersion {
                turn: TurnId::from_bytes(&self.turn)?,
                checkout: CheckoutId::from_bytes(&self.checkout)?,
                moment: TurnMoment::parse(&self.moment)?,
                timeline: TimelineId::from_bytes(&self.timeline)?,
                state: self.state,
                heads: Heads::from_bytes(&self.heads)?,
                recorded_at: Timestamp::from_millis(self.recorded_at),
            },
            TreeId::from_bytes(&self.tree)?,
        ))
    }
}

/// The start of the thread's last turn that recorded the checkout, with the tree of its timeline.
fn before_last_turn(
    tx: &Transaction<'_>,
    thread: ThreadId,
    checkout: CheckoutId,
) -> Result<Option<(TurnVersion, TreeId)>, DbError> {
    let row = tx
        .query_row(
            &format!(
                "SELECT {VERSION_COLUMNS} FROM turn_versions {VERSION_JOINS}
                 WHERE turn_versions.checkout_id = ?2 AND turn_versions.moment = 'start'
                   AND turn_versions.turn_id = (
                       SELECT turns.id FROM turn_versions
                       JOIN turns ON turns.id = turn_versions.turn_id
                       WHERE turns.thread_id = ?1 AND turn_versions.checkout_id = ?2
                       ORDER BY turns.turn_index DESC
                       LIMIT 1)"
            ),
            params![thread.as_bytes(), checkout.as_bytes()],
            read_version,
        )
        .optional()?;
    row.map(RawVersion::into_version).transpose()
}
