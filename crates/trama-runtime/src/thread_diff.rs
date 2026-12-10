//! The diff of a thread's changes (#206, L149), as the reference's `ThreadDiff`: for each of the
//! thread's checkouts (its own and the projects attached to it), the files that differ between the
//! comparison base and the working tree, with the lines added and deleted and the line operations
//! that make the unified diff.
//!
//! The base is the default branch ("Branch": the merge base of `HEAD` and the branch, with the
//! branch the person picked instead of the default one) or the last commit ("Last Commit": `HEAD`).
//! The working tree side holds the uncommitted changes and the new files git does not ignore. The
//! checkout's marker, `.trama/.gitignore`, is not a change. Git runs through [`crate::git`].
//!
//! Whether a thread has changes, for "Toggle Right Sidebar" (L152, L155), is whether this diff
//! against the thread's base has a file.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use similar::{DiffOp, TextDiff};
use trama_core::{CheckoutId, ThreadId};

use crate::git;
use crate::{Runtime, RuntimeError};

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

/// The comparison base of the diff.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum DiffBase {
    /// The merge base of `HEAD` and a branch: the one picked, or the default one.
    Branch { branch: Option<String> },
    /// `HEAD`: every change not yet committed.
    LastCommit,
}

impl DiffBase {
    /// The default branch.
    pub const fn default_branch() -> Self {
        Self::Branch { branch: None }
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
    pub status: FileStatus,
    pub old: Side,
    pub new: Side,
    pub counts: LineCounts,
    /// The line operations from the base to the working tree; empty when a side is binary.
    pub ops: Vec<LineOp>,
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
        let projects = tokio::task::spawn_blocking(move || {
            projects
                .into_iter()
                .map(|(checkout, name, root)| {
                    let (branch, changes) = checkout_diff(&env, &root, &base);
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
                &["for-each-ref", "--format=%(refname:short)", "refs/heads"],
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
    async fn diff_projects(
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
fn checkout_diff(
    env: &Env,
    root: &Path,
    base: &DiffBase,
) -> (Option<String>, Result<Vec<FileDiff>, DiffError>) {
    if !root.is_dir() {
        return (None, Err(DiffError::Unavailable));
    }
    let Some(prefix) = git::run(env, root, &["rev-parse", "--show-prefix"]).text() else {
        return (None, Err(DiffError::Unavailable));
    };
    let (branch, commit) = match resolve_base(env, root, base) {
        Ok(resolved) => resolved,
        Err((branch, error)) => return (branch, Err(error)),
    };
    (branch, changed_files(env, root, &commit, &prefix))
}

fn changed_files(
    env: &Env,
    root: &Path,
    commit: &str,
    prefix: &str,
) -> Result<Vec<FileDiff>, DiffError> {
    let mut changed = changed_paths(env, root, commit)?;
    changed.sort_by(|a, b| a.0.cmp(&b.0));
    changed.dedup_by(|a, b| a.0 == b.0);
    let olds = read_base(env, root, commit, prefix, &changed)?;
    changed
        .into_iter()
        .zip(olds)
        .map(|((path, in_base), old)| {
            let new = read_disk(&root.join(&path))?;
            let old = if in_base { old } else { Side::Absent };
            Ok(file_diff(path, old, new))
        })
        .filter(|file| {
            !matches!(file, Ok(file) if file.old == Side::Absent && file.new == Side::Absent)
        })
        .collect()
}

type Resolved = (Option<String>, String);

/// The commit (or tree) the working tree is compared with, with the branch for Branch.
fn resolve_base(
    env: &Env,
    root: &Path,
    base: &DiffBase,
) -> Result<Resolved, (Option<String>, DiffError)> {
    let head = git::run(
        env,
        root,
        &["rev-parse", "--verify", "--quiet", "HEAD^{commit}"],
    )
    .text();
    let DiffBase::Branch { branch } = base else {
        return Ok((None, head.unwrap_or_else(|| EMPTY_TREE.to_owned())));
    };
    let target = match branch {
        Some(branch) => branch.clone(),
        None => default_branch(env, root).map_err(|why| (None, DiffError::NoDefaultBranch(why)))?,
    };
    let label = Some(target.clone());
    let Some(head) = head else {
        return Err((label, DiffError::NoCommonAncestor));
    };
    let found = git::run(env, root, &["merge-base", &head, &target]);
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
fn default_branch(env: &Env, root: &Path) -> Result<String, NoDefaultBranch> {
    let remotes = git::run(env, root, &["remote"]).text().unwrap_or_default();
    let remotes: Vec<&str> = remotes.lines().filter(|name| !name.is_empty()).collect();
    let remote = remotes
        .iter()
        .find(|name| **name == "origin")
        .or_else(|| remotes.first().filter(|_| remotes.len() == 1));
    if let Some(remote) = remote {
        let reference = format!("refs/remotes/{remote}/HEAD");
        return git::run(
            env,
            root,
            &["symbolic-ref", "--quiet", "--short", &reference],
        )
        .text()
        .ok_or_else(|| NoDefaultBranch::RemoteWithoutHead((*remote).to_owned()));
    }
    let name = git::run(env, root, &["config", "--get", "init.defaultBranch"])
        .text()
        .filter(|name| !name.is_empty())
        .ok_or(NoDefaultBranch::Unset)?;
    let reference = format!("refs/heads/{name}");
    if git::run(env, root, &["rev-parse", "--verify", "--quiet", &reference]).success {
        Ok(name)
    } else {
        Err(NoDefaultBranch::NotInCheckout(name))
    }
}

/// The paths that differ from the base, relative to the root, each with whether the base has it:
/// the tracked ones git compares and the new ones it does not ignore.
fn changed_paths(env: &Env, root: &Path, commit: &str) -> Result<Vec<(PathBuf, bool)>, DiffError> {
    let tracked = git::run_raw(
        env,
        root,
        &[
            "diff",
            "--no-renames",
            "--no-ext-diff",
            "--relative",
            "--name-status",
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
    let mut paths = Vec::new();
    let mut fields = tracked.stdout.split(|byte| *byte == 0);
    while let (Some(status), Some(path)) = (fields.next(), fields.next()) {
        if status.is_empty() {
            break;
        }
        paths.push((bytes_path(path), status != b"A"));
    }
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
            .map(|path| (bytes_path(path), false)),
    );
    Ok(paths)
}

fn bytes_path(bytes: &[u8]) -> PathBuf {
    use std::os::unix::ffi::OsStrExt as _;
    PathBuf::from(std::ffi::OsStr::from_bytes(bytes))
}

/// The base's side of each path, in one `git cat-file --batch`.
fn read_base(
    env: &Env,
    root: &Path,
    commit: &str,
    prefix: &str,
    paths: &[(PathBuf, bool)],
) -> Result<Vec<Side>, DiffError> {
    use std::os::unix::ffi::OsStrExt as _;
    if paths.is_empty() {
        return Ok(Vec::new());
    }
    let mut input = Vec::new();
    for (path, _) in paths {
        input.extend_from_slice(commit.as_bytes());
        input.push(b':');
        input.extend_from_slice(prefix.as_bytes());
        input.extend_from_slice(path.as_os_str().as_bytes());
        input.push(b'\n');
    }
    let read = git::run_raw(env, root, &["cat-file", "--batch"], Some(&input));
    if !read.success {
        return Err(DiffError::Unreadable(read.stderr.trim().to_owned()));
    }
    let mut sides = Vec::with_capacity(paths.len());
    let mut rest = read.stdout.as_slice();
    for _ in paths {
        let Some(end) = rest.iter().position(|byte| *byte == b'\n') else {
            return Err(DiffError::Unreadable("git cat-file ended early".to_owned()));
        };
        let header = String::from_utf8_lossy(&rest[..end]).into_owned();
        rest = &rest[end + 1..];
        let mut words = header.split(' ');
        let (_, kind, size) = (words.next(), words.next(), words.next());
        match (kind, size.and_then(|size| size.parse::<usize>().ok())) {
            (Some(kind), Some(size)) if rest.len() > size => {
                sides.push(if kind == "blob" {
                    side(&rest[..size])
                } else {
                    Side::Binary
                });
                rest = &rest[size + 1..];
            }
            // "<object> missing": the base does not have the path.
            _ => sides.push(Side::Absent),
        }
    }
    Ok(sides)
}

/// The working tree's side of the file.
fn read_disk(path: &Path) -> Result<Side, DiffError> {
    match std::fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Side::Absent),
        Err(error) => Err(DiffError::Unreadable(error.to_string())),
        Ok(metadata) if metadata.is_symlink() => std::fs::read_link(path)
            .map(|target| Side::Text(target.to_string_lossy().into()))
            .map_err(|error| DiffError::Unreadable(error.to_string())),
        Ok(metadata) if metadata.is_dir() => Ok(Side::Binary),
        Ok(metadata) if usize::try_from(metadata.len()).unwrap_or(usize::MAX) > MAX_TEXT_BYTES => {
            Ok(Side::Binary)
        }
        Ok(_) => std::fs::read(path)
            .map(|bytes| side(&bytes))
            .map_err(|error| DiffError::Unreadable(error.to_string())),
    }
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
        status,
        old,
        new,
        counts,
        ops,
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
