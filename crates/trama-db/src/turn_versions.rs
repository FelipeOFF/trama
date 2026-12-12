//! The tree's state at the start and at the end of each turn (#205, L147, L172): a turn, of a
//! provider or of an ACP agent, syncs the thread's checkout before its tools and at its end, and
//! records the heads of the timeline mounted in it, tied to the turn. The file pane reads a file as
//! it was before the thread's last turn, as the reference's "Recorded version", and the diff of
//! the last turn (#206) starts from the same state.
//!
//! A state is kept once per timeline: a turn that found or left the tree as an earlier record did
//! points to the state that record kept.

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rusqlite::{OptionalExtension, Transaction, params};
use trama_core::{CheckoutId, FileId, FileKind, ThreadId, TimelineId, Timestamp, TreeId, TurnId};
use trama_sync::{Content, ContentHash, IndexEntry, SyncError};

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
    files: Arc<[VersionFile]>,
}

/// A file of a recorded state, with the hash the mount's index keeps of its contents.
#[derive(Debug, Clone)]
pub struct VersionFile {
    pub file: trama_sync::File,
    pub(crate) hash: ContentHash,
}

/// What a file was before the thread's last turn, as the diff of the last turn shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BeforeTurn {
    Text(String),
    /// A link, by its target.
    Link(String),
    /// Any other contents, or a text larger than the tree keeps as text.
    Binary,
}

/// Why a checkout has no Last Turn base, as the reference's errors of `last_turn_base_version`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LastTurnMissing {
    /// The thread has had no turn.
    NoTurn,
    /// The thread's last turn did not record the checkout at its start.
    NotRecorded,
}

/// A file the checkout's disk holds differently than before the thread's last turn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnChange {
    /// The path relative to the checkout's root, now; the path before the turn when the file is
    /// gone.
    pub path: PathBuf,
    /// The path before the turn, when the file moved since.
    pub old_path: Option<PathBuf>,
    /// The file before the turn; none when it did not exist.
    pub before: Option<BeforeTurn>,
}

/// What the diff of the last turn starts from (#207, L149).
///
/// It holds the checkout's files before the thread's last turn, and what its disk held at its
/// last sync, which [`LastTurnBase::changes`] brings up to date reading only the files that
/// changed since.
pub struct LastTurnBase {
    root: PathBuf,
    before: Arc<[VersionFile]>,
    index: Vec<IndexEntry>,
    excluded: Vec<PathBuf>,
}

impl fmt::Debug for LastTurnBase {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LastTurnBase")
            .field("root", &self.root)
            .field("before", &self.before.len())
            .finish_non_exhaustive()
    }
}

impl LastTurnBase {
    /// The files whose contents differ between the state before the turn and the disk now,
    /// sorted by path. A file the person or the turn moved keeps its path before the turn. A mode
    /// change alone is not a change.
    pub fn changes(&self) -> Result<Vec<TurnChange>, SyncError> {
        let import = trama_sync::import(&self.root, &self.excluded, &self.index)?;
        let mut now: BTreeMap<&str, (FileId, FileKind, ContentHash)> = self
            .index
            .iter()
            .map(|entry| (entry.path.as_str(), (entry.file, entry.kind, entry.hash)))
            .collect();
        for path in &import.removed {
            now.remove(path.as_str());
        }
        for entry in &import.upserted {
            now.insert(entry.path.as_str(), (entry.file, entry.kind, entry.hash));
        }
        let before: BTreeMap<&str, &VersionFile> = self
            .before
            .iter()
            .map(|file| (file.file.path.as_str(), file))
            .collect();
        let gone: HashMap<FileId, &VersionFile> = before
            .iter()
            .filter(|(path, _)| !now.contains_key(*path))
            .map(|(_, file)| (file.file.id, *file))
            .collect();
        let mut moved = Vec::new();
        let mut changes = Vec::new();
        for (path, (id, kind, hash)) in &now {
            let (old, old_path) = match before.get(path) {
                Some(old) => (Some(*old), None),
                None => match gone.get(id) {
                    Some(old) => {
                        moved.push(*id);
                        (Some(*old), Some(PathBuf::from(&old.file.path)))
                    }
                    None => (None, None),
                },
            };
            let same = old.is_some_and(|old| (old.file.content.kind(), old.hash) == (*kind, *hash));
            if !same || old_path.is_some() {
                changes.push(TurnChange {
                    path: PathBuf::from(path),
                    old_path,
                    before: old.map(|old| before_turn(&old.file.content)),
                });
            }
        }
        for (id, old) in gone {
            if !moved.contains(&id) {
                changes.push(TurnChange {
                    path: PathBuf::from(&old.file.path),
                    old_path: None,
                    before: Some(before_turn(&old.file.content)),
                });
            }
        }
        changes.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(changes)
    }
}

fn before_turn(content: &Content) -> BeforeTurn {
    match content {
        Content::Text(text) => BeforeTurn::Text(text.clone()),
        Content::Link(target) => BeforeTurn::Link(target.clone()),
        Content::Binary(_) => BeforeTurn::Binary,
    }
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

    /// The state of the checkout before the thread's last turn, the base of the diff of the
    /// last turn (#206). None when that turn did not record the checkout at its start.
    pub fn before_last_turn(
        &self,
        thread: ThreadId,
        checkout: CheckoutId,
    ) -> Result<Option<TurnVersion>, DbError> {
        self.read(|tx| Ok(before_last_turn(tx, thread, checkout)?.map(|(version, _)| version)))
    }

    /// What the diff of the last turn compares with in the checkout (#207), or why there is no
    /// such base.
    pub fn last_turn_base(
        &self,
        thread: ThreadId,
        checkout: CheckoutId,
    ) -> Result<Result<LastTurnBase, LastTurnMissing>, DbError> {
        self.read(|tx| {
            let Some((version, tree)) = before_last_turn(tx, thread, checkout)? else {
                let has_turn: bool = tx.query_row(
                    "SELECT EXISTS (SELECT 1 FROM turns WHERE thread_id = ?1)",
                    [thread.as_bytes()],
                    |row| row.get(0),
                )?;
                return Ok(Err(if has_turn {
                    LastTurnMissing::NotRecorded
                } else {
                    LastTurnMissing::NoTurn
                }));
            };
            let root = crate::sync::checkout_root(tx, checkout)?;
            Ok(Ok(LastTurnBase {
                before: self.version_files(tx, tree, &version.heads)?,
                index: crate::sync::read_index(tx, checkout)?,
                excluded: crate::sync::excluded_paths(tx, checkout, &root)?,
                root,
            }))
        })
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
        let file = self
            .version_files(tx, tree, heads)?
            .iter()
            .find(|version| Path::new(&version.file.path) == path)
            .map(|version| version.file.clone());
        Ok(trees::timeline_files(tx, tree, file.into_iter().collect())?
            .pop()
            .map(|file| file.content))
    }

    /// The files of the tree's state, read once while the connection keeps reading the same one.
    pub(crate) fn version_files(
        &self,
        tx: &Transaction<'_>,
        tree: TreeId,
        heads: &Heads,
    ) -> Result<Arc<[VersionFile]>, DbError> {
        let mut cache = self.turn_version_files.borrow_mut();
        if let Some(version) = cache
            .as_ref()
            .filter(|version| version.tree == tree && version.heads == *heads)
        {
            return Ok(Arc::clone(&version.files));
        }
        let document = trees::load(tx, tree, trees::actor(tx)?)?;
        let files: Arc<[VersionFile]> = document
            .files(heads)?
            .into_iter()
            .map(|file| VersionFile {
                hash: file.content.hash(),
                file,
            })
            .collect();
        *cache = Some(VersionFiles {
            tree,
            heads: heads.clone(),
            files: Arc::clone(&files),
        });
        Ok(files)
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
    if at.moment == TurnMoment::Start
        && tx.query_row(
            "SELECT EXISTS (
                 SELECT 1 FROM turn_versions WHERE turn_id = ?1 AND checkout_id = ?2 AND moment = 'start'
             )",
            params![at.turn.as_bytes(), checkout.as_bytes()],
            |row| row.get(0),
        )?
    {
        return Ok(());
    }
    let state = state_of(tx, timeline, heads, at.now)?;
    tx.execute(
        "INSERT INTO turn_versions (turn_id, checkout_id, moment, version_id, recorded_at)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT (turn_id, checkout_id, moment) DO UPDATE SET
             version_id = excluded.version_id, recorded_at = excluded.recorded_at",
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

/// The states the turn recorded: the checkout, the moment, and the tree and heads of the state.
pub fn states(
    tx: &Transaction<'_>,
    turn: TurnId,
) -> Result<Vec<(CheckoutId, TurnMoment, TreeId, Heads)>, DbError> {
    let mut statement = tx.prepare(&format!(
        "SELECT {VERSION_COLUMNS} FROM turn_versions {VERSION_JOINS}
         WHERE turn_versions.turn_id = ?1
         ORDER BY turn_versions.rowid"
    ))?;
    let rows = statement.query_map([turn.as_bytes()], read_version)?;
    rows.map(|row| {
        let (version, tree) = row?.into_version()?;
        Ok((version.checkout, version.moment, tree, version.heads))
    })
    .collect()
}

/// The checkout at the start of the thread's last turn, with the tree of its timeline.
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
                       SELECT id FROM turns
                       WHERE thread_id = ?1
                       ORDER BY turn_index DESC
                       LIMIT 1)"
            ),
            params![thread.as_bytes(), checkout.as_bytes()],
            read_version,
        )
        .optional()?;
    row.map(RawVersion::into_version).transpose()
}
