//! The diff of a thread's changes (#206, L149), as the reference's `ThreadDiff`: for each of the
//! thread's checkouts (its own and the projects attached to it), the files that differ between the
//! comparison base and the working tree, with the lines added and deleted and the line operations
//! that make the unified diff.
//!
//! The base is the default branch ("Branch": the merge base of `HEAD` and the branch, with the
//! branch the person picked instead of the default one), the last commit ("Last Commit": `HEAD`)
//! or the tree before the thread's last turn ("Last Turn", #207: the state the turn recorded at its
//! start, read from the database instead of git).
//! The working tree side holds the uncommitted changes and the new files git does not ignore. The
//! checkout's marker, `.trama/.gitignore`, is not a change. Git runs through [`crate::git`].
//!
//! Whether a thread has changes, for "Toggle Right Sidebar" (L152, L155), is whether this diff
//! against the thread's base has a file.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::Deserialize;
use sha2::{Digest as _, Sha256};
use trama_core::{CheckoutId, DiffBase, ThreadId};
use trama_db::{SeenFile, SeenMark};

use crate::git;
use crate::{Runtime, RuntimeError, Settings, SettingsScope};

pub mod checkout;
mod files;

use checkout::CheckoutGit;
pub use files::file_diff;
use files::{side, working_file_diff};

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum DefaultDiffBase {
    Branch,
    Uncommitted,
    LastTurn,
}

pub fn initial_diff_base(file: &Path) -> DiffBase {
    let base = Settings::load([(SettingsScope::Instance, file)])
        .and_then(|settings| settings.get::<DefaultDiffBase>("file_pane.default_diff_base"));
    match base {
        Ok(Some(DefaultDiffBase::Uncommitted)) => DiffBase::LastCommit,
        Ok(Some(DefaultDiffBase::LastTurn)) => DiffBase::LastTurn,
        Ok(Some(DefaultDiffBase::Branch) | None) => DiffBase::default_branch(),
        Err(error) => {
            tracing::warn!(%error, "the default diff base could not be read; using Branch");
            DiffBase::default_branch()
        }
    }
}

/// Why a checkout's diff could not be made, as the reference's `DiffBaseError`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiffError {
    /// The checkout is not a git repository, or its folder is gone.
    Unavailable,
    /// The default branch could not be found, and why.
    NoDefaultBranch(NoDefaultBranch),
    /// `HEAD` and the branch share no commit.
    NoCommonAncestor,
    /// The clone is shallow and lacks the commits the merge base needs.
    ShallowHistory,
    /// The base could not be resolved, with git's reason.
    Unresolved(String),
    /// The files could not be read, with the reason.
    Unreadable(String),
    /// There is no Last Turn base: the thread had no turn, or its last turn did not record the
    /// checkout's tree at its start.
    NoLastTurn(trama_db::LastTurnMissing),
}

/// Why the default branch could not be found, as the reference's details.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoDefaultBranch {
    /// The default remote records no `HEAD`.
    RemoteWithoutHead(String),
    /// No remote, and no `init.defaultBranch`.
    Unset,
    /// The branch `init.defaultBranch` names is not in the checkout.
    NotInCheckout(String),
}

/// What a file is on one side of the diff.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Side {
    /// The file is not there.
    Absent,
    /// Its text.
    Text(Arc<str>),
    /// Not text, or larger than [`files::MAX_TEXT_BYTES`].
    Binary,
}

impl Side {
    /// The text, when the side has one.
    pub fn text(&self) -> Option<&str> {
        match self {
            Self::Text(text) => Some(text),
            Self::Absent | Self::Binary => None,
        }
    }
}

/// How the file changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileStatus {
    Added,
    Deleted,
    Modified,
    Renamed,
}

/// The lines added and deleted, as the reference's `DiffLineCounts`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LineCounts {
    pub added: usize,
    pub deleted: usize,
}

impl std::ops::AddAssign for LineCounts {
    fn add_assign(&mut self, other: Self) {
        self.added += other.added;
        self.deleted += other.deleted;
    }
}

/// A run of lines of the diff, by index from zero on each side.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineOp {
    /// Lines both sides have.
    Equal { old: usize, new: usize, len: usize },
    /// Lines only the base has.
    Delete { old: usize, len: usize },
    /// Lines only the working tree has.
    Insert { new: usize, len: usize },
}

/// A changed file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileDiff {
    /// The path relative to the checkout's root.
    pub path: PathBuf,
    /// The path in the base when Git detected a rename.
    pub old_path: Option<PathBuf>,
    pub status: FileStatus,
    pub old: Side,
    pub new: Side,
    pub counts: LineCounts,
    /// The line operations from the base to the working tree; empty when a side is binary.
    pub ops: Vec<LineOp>,
    binary_hash: Option<[u8; 32]>,
}

impl FileDiff {
    /// The revision of the file a "seen" mark holds for (#207), as the reference's
    /// `seen_revisions`: the file as the working tree has it, so the mark lapses once it changes.
    pub fn revision(&self) -> String {
        use std::fmt::Write as _;
        let mut digest = Sha256::new();
        match &self.new {
            Side::Absent => digest.update(b"absent"),
            Side::Binary => {
                digest.update(b"binary");
                if let Some(hash) = self.binary_hash {
                    digest.update(hash);
                }
            }
            Side::Text(text) => {
                digest.update(b"text:");
                digest.update(text.as_bytes());
            }
        }
        digest
            .finalize()
            .iter()
            .fold(String::new(), |mut hex, byte| {
                let _ = write!(hex, "{byte:02x}");
                hex
            })
    }
}

/// The diff of one of the thread's checkouts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectDiff {
    pub checkout: CheckoutId,
    /// The project's name: the alias of an attachment, or the folder's name.
    pub name: String,
    pub root: PathBuf,
    /// The branch the diff compares with, for the label "Since <branch>"; none with Last Commit
    /// or when it could not be found.
    pub branch: Option<String>,
    /// The changed files, sorted by path, or why they could not be listed.
    pub changes: Result<Vec<FileDiff>, DiffError>,
}

/// The diff of the thread: its own checkout first, then the attached projects.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ThreadDiff {
    pub projects: Vec<ProjectDiff>,
}

impl ThreadDiff {
    /// The lines added and deleted in every project.
    pub fn counts(&self) -> LineCounts {
        let mut total = LineCounts::default();
        for file in self.files() {
            total += file.counts;
        }
        total
    }

    /// Whether some project has a changed file.
    pub fn has_changes(&self) -> bool {
        self.files().next().is_some()
    }

    fn files(&self) -> impl Iterator<Item = &FileDiff> {
        self.projects
            .iter()
            .filter_map(|project| project.changes.as_ref().ok())
            .flatten()
    }
}

impl Runtime {
    /// The diff of the thread's checkouts against the base.
    pub async fn thread_diff(
        &self,
        thread: ThreadId,
        base: &DiffBase,
    ) -> Result<ThreadDiff, RuntimeError> {
        let projects = self.diff_projects(thread).await?;
        let env = git::environment(self.inner.home.as_deref());
        let base = base.clone();
        let mut turn_bases = HashMap::new();
        if base == DiffBase::LastTurn {
            for (checkout, ..) in &projects {
                let checkout = *checkout;
                let found = self
                    .inner
                    .db
                    .run(move |db| db.last_turn_base(thread, checkout))
                    .await?;
                turn_bases.insert(checkout, found);
            }
        }
        let guard = Arc::clone(&self.inner.diff_reads).lock_owned().await;
        let projects = tokio::task::spawn_blocking(move || {
            let _guard = guard;
            projects
                .into_iter()
                .map(|(checkout, name, root)| {
                    let (branch, changes) = match turn_bases.remove(&checkout) {
                        Some(turn) => (None, last_turn_diff(&root, turn)),
                        None => CheckoutGit::new(&env, &root).diff(&base, checkout),
                    };
                    ProjectDiff {
                        checkout,
                        name,
                        root,
                        branch,
                        changes,
                    }
                })
                .collect()
        })
        .await
        .map_err(|error| RuntimeError::Changes(error.to_string()))?;
        Ok(ThreadDiff { projects })
    }

    /// Whether the thread's diff against the base has a file, which chooses the drawer's panel
    /// (L152, L155).
    pub async fn thread_has_changes(
        &self,
        thread: ThreadId,
        base: &DiffBase,
    ) -> Result<bool, RuntimeError> {
        Ok(self.thread_diff(thread, base).await?.has_changes())
    }

    /// The thread's base (L199). Older threads without a recorded base start on Branch.
    pub async fn thread_diff_base(
        &self,
        thread: ThreadId,
    ) -> Result<Option<DiffBase>, RuntimeError> {
        self.inner
            .db
            .run(move |db| db.thread_diff_base(thread))
            .await
    }

    /// Queues the base of the thread's diff in the order the person chose it (L199).
    pub fn set_thread_diff_base(
        &self,
        thread: ThreadId,
        base: DiffBase,
    ) -> impl Future<Output = Result<(), RuntimeError>> + use<> {
        let answer = self
            .inner
            .db
            .enqueue(move |db| db.set_thread_diff_base(thread, &base));
        async move { Ok(answer?.await.map_err(|_| RuntimeError::Stopped)??) }
    }

    /// The files the person marked as seen in the thread's diff (#207), in every base (L200),
    /// with the revision each mark holds for.
    pub async fn seen_files(&self, thread: ThreadId) -> Result<Vec<SeenFile>, RuntimeError> {
        self.inner.db.run(move |db| db.seen_files(thread)).await
    }

    /// Queues the mark changes in call order and persists each batch in one transaction.
    pub fn set_seen_files(
        &self,
        thread: ThreadId,
        marks: Vec<SeenMark>,
    ) -> impl Future<Output = Result<(), RuntimeError>> + use<> {
        let answer = self
            .inner
            .db
            .enqueue(move |db| db.set_seen_files(thread, &marks));
        async move { Ok(answer?.await.map_err(|_| RuntimeError::Stopped)??) }
    }

    /// The local branches of the thread's checkout, for the branch picker, sorted by name.
    pub async fn local_branches(
        &self,
        thread: ThreadId,
        checkout: CheckoutId,
    ) -> Result<Vec<String>, RuntimeError> {
        let root = self
            .diff_projects(thread)
            .await?
            .into_iter()
            .find(|(id, ..)| *id == checkout)
            .map(|(_, _, root)| root)
            .ok_or_else(|| {
                RuntimeError::Changes(format!("{checkout} is not one of the thread's projects"))
            })?;
        let env = git::environment(self.inner.home.as_deref());
        let listed = tokio::task::spawn_blocking(move || {
            git::run(
                &env,
                &root,
                &["for-each-ref", "--format=%(refname:lstrip=2)", "refs/heads"],
            )
        })
        .await
        .map_err(|error| RuntimeError::Changes(error.to_string()))?;
        if !listed.success {
            return Err(RuntimeError::Changes(listed.reason()));
        }
        let mut branches: Vec<String> = listed.stdout.lines().map(str::to_owned).collect();
        branches.sort();
        Ok(branches)
    }

    /// The thread's checkouts the diff covers: its own, then the attached projects and the members
    /// of virtual workspaces. A virtual workspace's own folder stays out: its members stand for it.
    pub(crate) async fn diff_projects(
        &self,
        thread: ThreadId,
    ) -> Result<Vec<(CheckoutId, String, PathBuf)>, RuntimeError> {
        let own = self.thread_checkout(thread).await?;
        let projects = self.terminal_projects(thread).await?;
        let members: Vec<_> = projects
            .attached
            .into_iter()
            .chain(projects.virtual_members)
            .collect();
        let has_members = |root: &Path| {
            members
                .iter()
                .any(|member| member.root != root && member.root.starts_with(root))
        };
        let mut found = Vec::new();
        if !has_members(&own.root) {
            found.push((own.id, folder_name(&own.root), own.root.clone()));
        }
        for member in &members {
            if has_members(&member.root) || found.iter().any(|(id, ..)| *id == member.checkout) {
                continue;
            }
            found.push((member.checkout, member.alias.clone(), member.root.clone()));
        }
        Ok(found)
    }
}

fn folder_name(root: &Path) -> String {
    root.file_name()
        .unwrap_or(root.as_os_str())
        .to_string_lossy()
        .into_owned()
}

/// The diff of the checkout against its tree before the thread's last turn. It needs no git: the
/// tree the turn recorded is the base.
fn last_turn_diff(
    root: &Path,
    base: Result<trama_db::LastTurnBase, trama_db::LastTurnMissing>,
) -> Result<Vec<FileDiff>, DiffError> {
    let base = base.map_err(DiffError::NoLastTurn)?;
    if !root.is_dir() {
        return Err(DiffError::Unavailable);
    }
    let changes = base
        .changes()
        .map_err(|error| DiffError::Unreadable(error.to_string()))?;
    changes
        .into_iter()
        .map(|change| {
            let old = match change.before {
                None => Side::Absent,
                Some(trama_db::BeforeTurn::Text(text)) => side(text.as_bytes()),
                Some(trama_db::BeforeTurn::Link(target)) => side(target.as_bytes()),
                Some(trama_db::BeforeTurn::Binary) => Side::Binary,
            };
            working_file_diff(root, change.path, change.old_path, old)
        })
        .collect()
}
