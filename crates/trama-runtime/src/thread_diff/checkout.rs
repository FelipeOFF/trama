use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};

use trama_core::{CheckoutId, DiffBase};

use super::files::{BinaryHash, MAX_TEXT_BYTES, count_lines, read_disk, side, working_file_diff};
use super::{DiffError, FileDiff, LineCounts, NoDefaultBranch, Side};
use crate::git::{self, DIFF_GIT_TIMEOUT, Ran};

const MARKER_IGNORE: &str = ":(exclude).trama/.gitignore";
const EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

pub struct CheckoutGit<'a> {
    env: &'a [(OsString, OsString)],
    root: &'a Path,
}

impl<'a> CheckoutGit<'a> {
    pub const fn new(env: &'a [(OsString, OsString)], root: &'a Path) -> Self {
        Self { env, root }
    }

    pub fn diff(
        &self,
        base: &DiffBase,
        checkout: CheckoutId,
    ) -> (Option<String>, Result<Vec<FileDiff>, DiffError>) {
        let head = match self.worktree().and_then(|()| self.head()) {
            Ok(head) => head,
            Err(error) => return (None, Err(error)),
        };
        let (branch, commit) = match self.resolve_base(base, checkout, head) {
            Ok(resolved) => resolved,
            Err((branch, error)) => return (branch, Err(error)),
        };
        let mut files = Vec::new();
        let read = self.visit_changes(&commit, |change, old| {
            let file = working_file_diff(self.root, change.path, change.old_path, old)?;
            if file.old != Side::Absent || file.new != Side::Absent {
                files.push(file);
            }
            Ok(())
        });
        (branch, read.map(|()| files))
    }

    pub fn count(&self, checkout: CheckoutId) -> Result<LineCounts, DiffError> {
        self.worktree()?;
        let Some(head) = self.head()? else {
            return Ok(LineCounts::default());
        };
        let (_, commit) = self
            .resolve_base(&DiffBase::default_branch(), checkout, Some(head))
            .map_err(|(_, error)| error)?;
        let mut total = LineCounts::default();
        self.visit_changes(&commit, |change, old| {
            let (new, _) = read_disk(self.root, &change.path, BinaryHash::Skip)?;
            total += count_lines(&old, &new);
            Ok(())
        })?;
        Ok(total)
    }

    fn worktree(&self) -> Result<(), DiffError> {
        let root = match fs::canonicalize(self.root) {
            Ok(root) => root,
            Err(error) if missing_path(&error) => return Err(DiffError::Unavailable),
            Err(error) => return Err(unreadable(error)),
        };
        let probe = self.text(&["rev-parse", "--is-inside-work-tree"])?;
        if probe.success {
            return match probe.stdout.trim() {
                "true" => Ok(()),
                "false" => Err(unreadable("Git repository has no working tree")),
                _ => Err(git_failure(&probe, "rev-parse --is-inside-work-tree")),
            };
        }
        // Git uses 128 for both discovery failures and failures opening a repository.
        if probe.code == Some(128) && !has_repository_marker(&root)? {
            return Err(DiffError::Unavailable);
        }
        Err(git_failure(&probe, "rev-parse --is-inside-work-tree"))
    }

    fn head(&self) -> Result<Option<String>, DiffError> {
        let head = self.text(&["rev-parse", "--verify", "--quiet", "HEAD^{commit}"])?;
        match (head.code, head.reason().is_empty()) {
            (Some(0), _) => Ok(head.text()),
            (Some(1), true) if self.unborn()? => Ok(None),
            _ => Err(git_failure(&head, "resolve HEAD to a commit")),
        }
    }

    fn unborn(&self) -> Result<bool, DiffError> {
        let symbolic = self.text(&["symbolic-ref", "--quiet", "HEAD"])?;
        let reference = match symbolic.code {
            Some(0) => symbolic.stdout.trim(),
            Some(1) => return Ok(false),
            _ => return Err(git_failure(&symbolic, "read the symbolic HEAD")),
        };
        let refs = self.text(&["for-each-ref", "--format=%(refname)", reference])?;
        if !refs.success || !refs.stderr.trim().is_empty() {
            return Err(git_failure(&refs, "check the HEAD reference"));
        }
        Ok(!refs.stdout.lines().any(|name| name == reference))
    }

    fn resolve_base(
        &self,
        base: &DiffBase,
        checkout: CheckoutId,
        head: Option<String>,
    ) -> Result<(Option<String>, String), (Option<String>, DiffError)> {
        if *base == DiffBase::LastCommit {
            return Ok((None, head.unwrap_or_else(|| EMPTY_TREE.to_owned())));
        }
        let (label, reference) = match base.branch_for(checkout) {
            Some(branch) => (branch.to_owned(), format!("refs/heads/{branch}")),
            None => self.default_branch().map_err(|error| (None, error))?,
        };
        let Some(head) = head else {
            return Err((Some(label), DiffError::NoCommonAncestor));
        };
        let result = self.merge_base(&head, &reference);
        match result {
            Ok(commit) => Ok((Some(label), commit)),
            Err(error) => Err((Some(label), error)),
        }
    }

    fn merge_base(&self, head: &str, reference: &str) -> Result<String, DiffError> {
        let found = self.text(&["merge-base", head, reference])?;
        match found.code {
            Some(0) => Ok(found.stdout.trim().to_owned()),
            Some(1) => {
                let shallow = self.text(&["rev-parse", "--is-shallow-repository"])?;
                match shallow.text().as_deref() {
                    Some("true") => Err(DiffError::ShallowHistory),
                    Some("false") => Err(DiffError::NoCommonAncestor),
                    _ => Err(git_failure(&shallow, "check shallow history")),
                }
            }
            _ => Err(DiffError::Unresolved(found.reason())),
        }
    }

    fn default_branch(&self) -> Result<(String, String), DiffError> {
        let remotes = self.text(&["remote"])?;
        if !remotes.success {
            return Err(git_failure(&remotes, "list remotes"));
        }
        let mut names = remotes.stdout.lines().filter(|name| !name.is_empty());
        let first = names.next();
        let second = names.next();
        let remote = if second.is_some() {
            first
                .into_iter()
                .chain(second)
                .chain(names)
                .find(|name| *name == "origin")
        } else {
            first
        };
        if let Some(remote) = remote {
            return self.remote_branch(remote);
        }
        let config = self.text(&["config", "--get", "init.defaultBranch"])?;
        let name = match (config.code, config.stdout.trim()) {
            (Some(0), name) if !name.is_empty() => name.to_owned(),
            (Some(0 | 1), _) => return Err(DiffError::NoDefaultBranch(NoDefaultBranch::Unset)),
            _ => return Err(git_failure(&config, "read init.defaultBranch")),
        };
        let reference = format!("refs/heads/{name}");
        let branch = self.text(&["rev-parse", "--verify", "--quiet", &reference])?;
        match branch.code {
            Some(0) => Ok((name, reference)),
            Some(1) => Err(DiffError::NoDefaultBranch(NoDefaultBranch::NotInCheckout(
                name,
            ))),
            _ => Err(git_failure(&branch, "resolve the default branch")),
        }
    }

    fn remote_branch(&self, remote: &str) -> Result<(String, String), DiffError> {
        let reference = format!("refs/remotes/{remote}/HEAD");
        let head = self.text(&["symbolic-ref", "--quiet", &reference])?;
        if let Some(reference) = head.text() {
            let label = reference
                .strip_prefix("refs/remotes/")
                .unwrap_or(&reference);
            return Ok((label.to_owned(), reference));
        }
        // Missing symbolic refs return 128, as do other failures. Check for the ref
        // separately before classifying it as an unconfigured remote.
        let exists = self.text(&["show-ref", "--verify", "--quiet", &reference])?;
        if exists.code == Some(1) || head.code == Some(1) {
            return Err(DiffError::NoDefaultBranch(
                NoDefaultBranch::RemoteWithoutHead(remote.to_owned()),
            ));
        }
        Err(git_failure(&head, "resolve the remote HEAD"))
    }

    fn text(&self, args: &[&str]) -> Result<Ran, DiffError> {
        git::run_with_timeout(self.env, self.root, args, DIFF_GIT_TIMEOUT).map_err(unreadable)
    }

    fn raw(&self, args: &[&str], input: Option<&[u8]>) -> Result<Vec<u8>, DiffError> {
        let output = git::run_raw_with_timeout(self.env, self.root, args, input, DIFF_GIT_TIMEOUT)
            .map_err(unreadable)?;
        if output.status.success() {
            return Ok(output.stdout);
        }
        let reason = String::from_utf8_lossy(&output.stderr);
        if reason.trim().is_empty() {
            return Err(unreadable(format!(
                "git {} returned {}",
                args[0], output.status
            )));
        }
        Err(unreadable(reason.trim()))
    }

    fn visit_changes(
        &self,
        commit: &str,
        mut visit: impl FnMut(ChangedPath, Side) -> Result<(), DiffError>,
    ) -> Result<(), DiffError> {
        let changes = self.changed_paths(commit)?;
        let sizes = self.small_blobs(&changes)?;
        let mut changes = changes.into_iter().peekable();
        while changes.peek().is_some() {
            let mut batch = Vec::new();
            let mut bytes = 0;
            while let Some(change) =
                changes.next_if(|change| bytes + change.blob_size(&sizes) <= MAX_TEXT_BYTES)
            {
                bytes += change.blob_size(&sizes);
                batch.push(change);
            }
            self.visit_batch(batch, &sizes, &mut visit)?;
        }
        Ok(())
    }

    fn visit_batch(
        &self,
        batch: Vec<ChangedPath>,
        sizes: &HashMap<String, usize>,
        visit: &mut impl FnMut(ChangedPath, Side) -> Result<(), DiffError>,
    ) -> Result<(), DiffError> {
        let input = blob_queries(
            batch
                .iter()
                .filter_map(|change| change.small_blob(sizes).map(|(id, _)| id)),
        );
        let read = if input.is_empty() {
            Vec::new()
        } else {
            self.raw(&["cat-file", "--batch"], Some(&input))?
        };
        let mut rest = read.as_slice();
        for change in batch {
            let old = match change.small_blob(sizes) {
                Some((id, size)) => side(
                    read_blob(&mut rest, id, size)
                        .ok_or_else(|| unreadable("Invalid git cat-file output"))?,
                ),
                None if change.old_id.is_some() => Side::Binary,
                None => Side::Absent,
            };
            visit(change, old)?;
        }
        Ok(())
    }

    fn small_blobs(&self, paths: &[ChangedPath]) -> Result<HashMap<String, usize>, DiffError> {
        let ids: HashSet<_> = paths
            .iter()
            .filter_map(|path| path.old_id.as_deref())
            .collect();
        if ids.is_empty() {
            return Ok(HashMap::new());
        }
        let input = blob_queries(ids.into_iter());
        let sizes = self.raw(&["cat-file", "--batch-check"], Some(&input))?;
        Ok(String::from_utf8_lossy(&sizes)
            .lines()
            .filter_map(blob_size)
            .filter(|(_, size)| *size <= MAX_TEXT_BYTES)
            .map(|(id, size)| (id.to_owned(), size))
            .collect())
    }

    fn changed_paths(&self, commit: &str) -> Result<Vec<ChangedPath>, DiffError> {
        let tracked = self.raw(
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
        )?;
        let mut paths = tracked_paths(&tracked)?;
        let untracked = self.raw(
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
        )?;
        paths.extend(
            untracked
                .split(|byte| *byte == 0)
                .filter(|path| !path.is_empty())
                .map(|path| ChangedPath {
                    path: bytes_path(path),
                    old_path: None,
                    old_id: None,
                }),
        );
        paths.sort_by(|a, b| a.path.cmp(&b.path));
        paths.dedup_by(|a, b| a.path == b.path);
        Ok(paths)
    }
}

fn missing_path(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
    )
}

fn has_repository_marker(root: &Path) -> Result<bool, DiffError> {
    let device = root.metadata().map_err(unreadable)?.dev();
    for dir in root.ancestors() {
        if dir.metadata().map_err(unreadable)?.dev() != device {
            break;
        }
        match dir.join(".git").symlink_metadata() {
            Ok(_) => return Ok(true),
            Err(error) if missing_path(&error) => {}
            Err(error) => return Err(unreadable(error)),
        }
        if dir.join("HEAD").try_exists().map_err(unreadable)?
            && dir.join("objects").try_exists().map_err(unreadable)?
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn unreadable(reason: impl ToString) -> DiffError {
    DiffError::Unreadable(reason.to_string())
}

fn git_failure(output: &Ran, action: &str) -> DiffError {
    let reason = output.reason();
    if reason.is_empty() {
        return unreadable(format!("Git could not {action}"));
    }
    unreadable(reason)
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

struct ChangedPath {
    path: PathBuf,
    old_path: Option<PathBuf>,
    old_id: Option<String>,
}

impl ChangedPath {
    fn small_blob(&self, sizes: &HashMap<String, usize>) -> Option<(&str, usize)> {
        let id = self.old_id.as_deref()?;
        Some((id, *sizes.get(id)?))
    }

    fn blob_size(&self, sizes: &HashMap<String, usize>) -> usize {
        self.small_blob(sizes).map_or(0, |(_, size)| size)
    }
}
