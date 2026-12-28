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
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde::Deserialize;
use sha2::{Digest as _, Sha256};
use similar::{DiffOp, TextDiff};
use trama_core::{CheckoutId, DiffBase, ThreadId};
use trama_db::{SeenFile, SeenMark};

use crate::git;
use crate::{Runtime, RuntimeError, Settings, SettingsScope};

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

/// The marker's `.gitignore`, which is not the thread's change.
const MARKER_IGNORE: &str = ":(exclude).trama/.gitignore";
/// The empty tree, the base of a repository without a commit.
const EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";
/// How long the line diff of a file can take before it settles for a coarser one.
const DIFF_TIMEOUT: Duration = Duration::from_secs(1);
/// The largest side of a file, in bytes, the diff reads as text; a larger one shows as binary.
pub const MAX_TEXT_BYTES: usize = 4 * 1024 * 1024;
/// How many bytes are looked at for a NUL, as git does.
const BINARY_PROBE: usize = 8000;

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
    /// Not text, or larger than [`MAX_TEXT_BYTES`].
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
        let guard = Arc::clone(&self.inner.diff_reads).lock_owned().await;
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
        let projects = tokio::task::spawn_blocking(move || {
            let _guard = guard;
            projects
                .into_iter()
                .map(|(checkout, name, root)| {
                    let (branch, changes) = match turn_bases.remove(&checkout) {
                        Some(turn) => (None, last_turn_diff(&root, turn)),
                        None => checkout_diff(&env, &root, &base, checkout),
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

type Env = [(std::ffi::OsString, std::ffi::OsString)];

/// The diff of the checkout at `root` against the base, with the branch it compares with.
pub fn checkout_diff(
    env: &Env,
    root: &Path,
    base: &DiffBase,
    checkout: CheckoutId,
) -> (Option<String>, Result<Vec<FileDiff>, DiffError>) {
    if !root.is_dir() {
        return (None, Err(DiffError::Unavailable));
    }
    if git::run(env, root, &["rev-parse", "--is-inside-work-tree"])
        .text()
        .as_deref()
        != Some("true")
    {
        return (None, Err(DiffError::Unavailable));
    }
    let (branch, commit) = match resolve_base(env, root, base, checkout) {
        Ok(resolved) => resolved,
        Err((branch, error)) => return (branch, Err(error)),
    };
    (branch, changed_files(env, root, &commit))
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

fn changed_files(env: &Env, root: &Path, commit: &str) -> Result<Vec<FileDiff>, DiffError> {
    let mut changed = changed_paths(env, root, commit)?;
    changed.sort_by(|a, b| a.path.cmp(&b.path));
    changed.dedup_by(|a, b| a.path == b.path);
    let olds = read_base(env, root, &changed)?;
    changed
        .into_iter()
        .map(|change| {
            let old = change.old_id.as_ref().map_or(Side::Absent, |id| olds[id].clone());
            working_file_diff(root, change.path, change.old_path, old)
        })
        .filter(|file| {
            !matches!(file, Ok(file) if file.old == Side::Absent && file.new == Side::Absent)
        })
        .collect()
}

fn working_file_diff(
    root: &Path,
    path: PathBuf,
    old_path: Option<PathBuf>,
    old: Side,
) -> Result<FileDiff, DiffError> {
    let (new, binary_hash) = read_disk(root, &path)?;
    let mut diff = file_diff(path, old, new);
    diff.binary_hash = binary_hash;
    if old_path.is_some() && diff.new != Side::Absent {
        diff.status = FileStatus::Renamed;
        diff.old_path = old_path;
    }
    Ok(diff)
}

type Resolved = (Option<String>, String);

/// The commit (or tree) the working tree is compared with, with the branch for Branch.
fn resolve_base(
    env: &Env,
    root: &Path,
    base: &DiffBase,
    checkout: CheckoutId,
) -> Result<Resolved, (Option<String>, DiffError)> {
    let head = git::run(
        env,
        root,
        &["rev-parse", "--verify", "--quiet", "HEAD^{commit}"],
    )
    .text();
    if *base == DiffBase::LastCommit {
        return Ok((None, head.unwrap_or_else(|| EMPTY_TREE.to_owned())));
    }
    let (label, reference) = match base.branch_for(checkout) {
        Some(branch) => (branch.to_owned(), format!("refs/heads/{branch}")),
        None => default_branch(env, root).map_err(|why| (None, DiffError::NoDefaultBranch(why)))?,
    };
    let label = Some(label);
    let Some(head) = head else {
        return Err((label, DiffError::NoCommonAncestor));
    };
    let found = git::run(env, root, &["merge-base", &head, &reference]);
    match found.text() {
        Some(commit) if !commit.is_empty() => Ok((label, commit)),
        _ if is_shallow(env, root) => Err((label, DiffError::ShallowHistory)),
        _ if found.stderr.trim().is_empty() => Err((label, DiffError::NoCommonAncestor)),
        _ => Err((label, DiffError::Unresolved(found.reason()))),
    }
}

fn is_shallow(env: &Env, root: &Path) -> bool {
    git::run(env, root, &["rev-parse", "--is-shallow-repository"])
        .text()
        .is_some_and(|shallow| shallow == "true")
}

/// The default branch, as the reference's: the `HEAD` the default remote records (`origin`, or
/// the only remote), or, without a remote, the local branch `init.defaultBranch` names. The
/// reference also asks the remote with `ls-remote`; the Trama does not go to the network here.
fn default_branch(env: &Env, root: &Path) -> Result<(String, String), NoDefaultBranch> {
    let remotes = git::run(env, root, &["remote"]).text().unwrap_or_default();
    let remotes: Vec<&str> = remotes.lines().filter(|name| !name.is_empty()).collect();
    let remote = remotes
        .iter()
        .find(|name| **name == "origin")
        .or_else(|| remotes.first().filter(|_| remotes.len() == 1));
    if let Some(remote) = remote {
        let reference = format!("refs/remotes/{remote}/HEAD");
        return git::run(env, root, &["symbolic-ref", "--quiet", &reference])
            .text()
            .map(|reference| {
                let label = reference
                    .strip_prefix("refs/remotes/")
                    .unwrap_or(&reference);
                (label.to_owned(), reference)
            })
            .ok_or_else(|| NoDefaultBranch::RemoteWithoutHead((*remote).to_owned()));
    }
    let name = git::run(env, root, &["config", "--get", "init.defaultBranch"])
        .text()
        .filter(|name| !name.is_empty())
        .ok_or(NoDefaultBranch::Unset)?;
    let reference = format!("refs/heads/{name}");
    if git::run(env, root, &["rev-parse", "--verify", "--quiet", &reference]).success {
        Ok((name, reference))
    } else {
        Err(NoDefaultBranch::NotInCheckout(name))
    }
}

struct ChangedPath {
    path: PathBuf,
    old_path: Option<PathBuf>,
    old_id: Option<String>,
}

/// The tracked paths Git compares and the untracked paths it doesn't ignore.
fn changed_paths(env: &Env, root: &Path, commit: &str) -> Result<Vec<ChangedPath>, DiffError> {
    let tracked = git::run_raw(
        env,
        root,
        &[
            "diff",
            "--find-renames",
            "--no-ext-diff",
            "--relative",
            "--raw",
            "--no-abbrev",
            "-z",
            commit,
            "--",
            ".",
            MARKER_IGNORE,
        ],
        None,
    );
    if !tracked.success {
        return Err(DiffError::Unreadable(tracked.stderr.trim().to_owned()));
    }
    let mut paths = tracked_paths(&tracked.stdout)?;
    let untracked = git::run_raw(
        env,
        root,
        &[
            "ls-files",
            "--others",
            "--exclude-standard",
            "-z",
            "--",
            ".",
            MARKER_IGNORE,
        ],
        None,
    );
    if !untracked.success {
        return Err(DiffError::Unreadable(untracked.stderr.trim().to_owned()));
    }
    paths.extend(
        untracked
            .stdout
            .split(|byte| *byte == 0)
            .filter(|path| !path.is_empty())
            .map(|path| ChangedPath {
                path: bytes_path(path),
                old_path: None,
                old_id: None,
            }),
    );
    Ok(paths)
}

fn tracked_paths(raw: &[u8]) -> Result<Vec<ChangedPath>, DiffError> {
    let mut fields = raw.split(|byte| *byte == 0);
    let mut paths = Vec::new();
    while let Some(header) = fields.next().filter(|header| !header.is_empty()) {
        let invalid = || DiffError::Unreadable("Invalid git diff record".to_owned());
        let header = std::str::from_utf8(header).map_err(|_| invalid())?;
        let mut metadata = header.split_ascii_whitespace();
        let mode = metadata.next().ok_or_else(invalid)?;
        let old_id = metadata.nth(1).ok_or_else(invalid)?;
        let status = metadata.nth(1).ok_or_else(invalid)?;
        let first = bytes_path(fields.next().ok_or_else(invalid)?);
        let (path, old_path) = if status.starts_with('R') {
            (bytes_path(fields.next().ok_or_else(invalid)?), Some(first))
        } else {
            (first, None)
        };
        paths.push(ChangedPath {
            path,
            old_path,
            old_id: (mode != ":000000").then(|| old_id.to_owned()),
        });
    }
    Ok(paths)
}

fn bytes_path(bytes: &[u8]) -> PathBuf {
    use std::os::unix::ffi::OsStrExt as _;
    PathBuf::from(std::ffi::OsStr::from_bytes(bytes))
}

/// Query object sizes before asking for content. Object IDs keep filenames out of the
/// line-oriented cat-file protocol.
fn read_base(
    env: &Env,
    root: &Path,
    paths: &[ChangedPath],
) -> Result<HashMap<String, Side>, DiffError> {
    let mut blobs: HashMap<String, Side> = paths
        .iter()
        .filter_map(|path| path.old_id.clone())
        .map(|id| (id, Side::Binary))
        .collect();
    if blobs.is_empty() {
        return Ok(blobs);
    }
    let input = blob_queries(blobs.keys().map(String::as_str));
    let sizes = git::run_raw(env, root, &["cat-file", "--batch-check"], Some(&input));
    if !sizes.success {
        return Err(DiffError::Unreadable(sizes.stderr.trim().to_owned()));
    }
    let sizes = String::from_utf8_lossy(&sizes.stdout);
    let small: Vec<_> = sizes
        .lines()
        .filter_map(blob_size)
        .filter(|(_, size)| *size <= MAX_TEXT_BYTES)
        .collect();
    if small.is_empty() {
        return Ok(blobs);
    }
    let input = blob_queries(small.iter().map(|(id, _)| *id));
    let read = git::run_raw(env, root, &["cat-file", "--batch"], Some(&input));
    if !read.success {
        return Err(DiffError::Unreadable(read.stderr.trim().to_owned()));
    }
    let mut rest = read.stdout.as_slice();
    for (id, size) in small {
        let contents = read_blob(&mut rest, id, size)
            .ok_or_else(|| DiffError::Unreadable("Invalid git cat-file output".to_owned()))?;
        blobs.insert(id.to_owned(), side(contents));
    }
    Ok(blobs)
}

fn blob_queries<'a>(ids: impl Iterator<Item = &'a str>) -> Vec<u8> {
    ids.flat_map(|id| id.bytes().chain(*b"\n")).collect()
}

fn blob_size(line: &str) -> Option<(&str, usize)> {
    let mut fields = line.split_ascii_whitespace();
    let id = fields.next()?;
    if fields.next()? != "blob" {
        return None;
    }
    Some((id, fields.next()?.parse().ok()?))
}

fn read_blob<'a>(rest: &mut &'a [u8], id: &str, size: usize) -> Option<&'a [u8]> {
    let end = rest.iter().position(|byte| *byte == b'\n')?;
    let header = std::str::from_utf8(&rest[..end]).ok()?;
    if blob_size(header) != Some((id, size)) {
        return None;
    }
    let (contents, tail) = rest.get(end + 1..)?.split_at_checked(size)?;
    *rest = tail.strip_prefix(b"\n")?;
    Some(contents)
}

/// The working tree's side. Links are shown as links, and a replaced parent looks deleted.
type WorkingSide = (Side, Option<[u8; 32]>);

fn read_disk(root: &Path, path: &Path) -> Result<WorkingSide, DiffError> {
    use rustix::fs::{Mode, OFlags, openat, readlinkat};
    use rustix::io::Errno;

    let Some((parent, name)) = path.parent().zip(path.file_name()) else {
        return Ok((Side::Absent, None));
    };
    let Ok(parent_path) = trama_tools::path::resolve_path(root, parent) else {
        return Ok((Side::Absent, None));
    };
    if parent_path.real != parent_path.root.join(parent) {
        return Ok((Side::Absent, None));
    }
    let unreadable = |error: std::io::Error| DiffError::Unreadable(error.to_string());
    let directory = parent_path.open_file().map_err(unreadable)?;
    let file = match openat(
        &directory,
        name,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    ) {
        Ok(file) => std::fs::File::from(file),
        Err(Errno::NOENT | Errno::NOTDIR) => return Ok((Side::Absent, None)),
        Err(Errno::LOOP) => {
            return readlinkat(&directory, name, Vec::new())
                .map(|target| disk_side(target.to_bytes()))
                .map_err(|error| unreadable(error.into()));
        }
        Err(error) => return Err(unreadable(error.into())),
    };
    let metadata = file.metadata().map_err(unreadable)?;
    if !metadata.is_file() {
        return Ok((Side::Binary, None));
    }
    read_regular_file(file, metadata.len()).map_err(unreadable)
}

fn read_regular_file(mut file: std::fs::File, size: u64) -> std::io::Result<WorkingSide> {
    let mut bytes = Vec::new();
    if size <= MAX_TEXT_BYTES as u64 {
        file.by_ref()
            .take(MAX_TEXT_BYTES as u64 + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() <= MAX_TEXT_BYTES {
            return Ok(disk_side(&bytes));
        }
    }
    let mut digest = Sha256::new();
    digest.update(&bytes);
    let mut buffer = [0; 8192];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            return Ok((Side::Binary, Some(digest.finalize().into())));
        }
        digest.update(&buffer[..read]);
    }
}

fn disk_side(bytes: &[u8]) -> WorkingSide {
    let side = side(bytes);
    let hash = (side == Side::Binary).then(|| Sha256::digest(bytes).into());
    (side, hash)
}

/// The side of the bytes: text when they are UTF-8 without a NUL near the start.
fn side(bytes: &[u8]) -> Side {
    if bytes.len() > MAX_TEXT_BYTES || bytes[..bytes.len().min(BINARY_PROBE)].contains(&0) {
        return Side::Binary;
    }
    std::str::from_utf8(bytes).map_or(Side::Binary, |text| Side::Text(text.into()))
}

/// The file's diff, with its line operations and counts.
pub fn file_diff(path: PathBuf, old: Side, new: Side) -> FileDiff {
    let status = match (&old, &new) {
        (Side::Absent, _) => FileStatus::Added,
        (_, Side::Absent) => FileStatus::Deleted,
        _ => FileStatus::Modified,
    };
    let texts = match (&old, &new) {
        (Side::Binary, _) | (_, Side::Binary) => None,
        _ => Some((old.text().unwrap_or(""), new.text().unwrap_or(""))),
    };
    let ops = texts.map_or_else(Vec::new, |(old, new)| line_ops(old, new));
    let mut counts = LineCounts::default();
    for op in &ops {
        match op {
            LineOp::Insert { len, .. } => counts.added += len,
            LineOp::Delete { len, .. } => counts.deleted += len,
            LineOp::Equal { .. } => {}
        }
    }
    FileDiff {
        path,
        old_path: None,
        status,
        old,
        new,
        counts,
        ops,
        binary_hash: None,
    }
}

/// The line operations from `old` to `new`, a replacement as a deletion and an insertion.
pub fn line_ops(old: &str, new: &str) -> Vec<LineOp> {
    let diff = TextDiff::configure()
        .timeout(DIFF_TIMEOUT)
        .diff_lines(old, new);
    let mut ops = Vec::new();
    for op in diff.ops() {
        match *op {
            DiffOp::Equal {
                old_index,
                new_index,
                len,
            } => ops.push(LineOp::Equal {
                old: old_index,
                new: new_index,
                len,
            }),
            DiffOp::Delete {
                old_index, old_len, ..
            } => ops.push(LineOp::Delete {
                old: old_index,
                len: old_len,
            }),
            DiffOp::Insert {
                new_index, new_len, ..
            } => ops.push(LineOp::Insert {
                new: new_index,
                len: new_len,
            }),
            DiffOp::Replace {
                old_index,
                old_len,
                new_index,
                new_len,
            } => {
                ops.push(LineOp::Delete {
                    old: old_index,
                    len: old_len,
                });
                ops.push(LineOp::Insert {
                    new: new_index,
                    len: new_len,
                });
            }
        }
    }
    ops
}
