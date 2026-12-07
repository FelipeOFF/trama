//! The changes the Project panel makes to the checkout (#203), apart from GPUI.
//!
//! Creating a file or a folder, renaming and deleting an entry, as the reference's project panel,
//! with its name errors (`NewEntryError`).
//!
//! Each change goes through the checks of the edit tools (`trama_tools::path::writable_path`):
//! nothing outside the checkout, through a link that leaves it, or inside `.git` or `.jj`. It runs
//! under the workspace's edit reservation, as the file editor's saves, so it never interleaves
//! with an edit of the agent. It goes to the disk, where the next turn finds it as an external
//! edit of the person (L139).

use std::fmt;
use std::fs::{self, OpenOptions};
use std::io;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Component, Path, PathBuf};

/// What the person names: a file or a folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    File,
    Folder,
}

/// Why a name or a change was refused, as the reference's `NewEntryError`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EntryError {
    /// The name has a backslash.
    Backslash,
    /// The name starts with `/`.
    AbsolutePath,
    /// A segment of the name is empty, `.` or `..`.
    InvalidSegment,
    /// An entry with the name is already there.
    AlreadyExists(String),
    /// A segment of the name is a file, not a folder.
    ParentIsNotDirectory(String),
    /// An entry differs from the name only in letter case.
    CaseConflict { name: String, existing: String },
    /// The name is inside `.git` or `.jj`.
    VcsMetadata(String),
    /// A rename was given a path, not a name.
    InvalidFilename,
    /// The entry being renamed is no longer there.
    RenameSourceChanged(String),
    /// The checkout is gone.
    WorktreeUnavailable,
    /// The disk refused the change to the path.
    WriteFailed { operation: Operation, path: String },
}

/// The change that failed, as the reference names it in "Couldn't …".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operation {
    CreateFile,
    CreateFolder,
    Rename,
    Delete,
}

impl Operation {
    const fn text(self) -> &'static str {
        match self {
            Self::CreateFile => "create the file",
            Self::CreateFolder => "create the folder",
            Self::Rename => "rename the file",
            Self::Delete => "delete",
        }
    }
}

impl fmt::Display for EntryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Backslash => write!(f, "Names can't contain \u{201c}\\\u{201d}."),
            Self::AbsolutePath => write!(f, "Names can't start with \u{201c}/\u{201d}."),
            Self::InvalidSegment => write!(
                f,
                "Path segments can't be empty, \u{201c}.\u{201d}, or \u{201c}..\u{201d}."
            ),
            Self::AlreadyExists(path) => write!(f, "\u{201c}{path}\u{201d} already exists."),
            Self::ParentIsNotDirectory(path) => write!(
                f,
                "\u{201c}{path}\u{201d} is a file, so it can't contain other entries."
            ),
            Self::CaseConflict { name, existing } => write!(
                f,
                "\u{201c}{name}\u{201d} differs only in letter case from the existing \u{201c}{existing}\u{201d}."
            ),
            Self::VcsMetadata(path) => {
                write!(
                    f,
                    "\u{201c}{path}\u{201d} is inside version-control metadata."
                )
            }
            Self::InvalidFilename => write!(f, "Enter a filename, not a path."),
            Self::RenameSourceChanged(path) => {
                write!(
                    f,
                    "The original file is no longer at \u{201c}{path}\u{201d}."
                )
            }
            Self::WorktreeUnavailable => write!(f, "This project is no longer loaded."),
            Self::WriteFailed { operation, path } => {
                write!(f, "Couldn't {} \u{201c}{path}\u{201d}.", operation.text())
            }
        }
    }
}

impl std::error::Error for EntryError {}

/// The version-control folders the edit tools never write.
const VCS_DIRS: [&str; 2] = [".git", ".jj"];

/// What the person typed for a new entry, read as the reference reads it: the spaces around go,
/// and a `/` at the end makes it a folder. `None` for nothing typed, which cancels.
pub fn typed_entry(text: &str, kind: EntryKind) -> Option<(String, EntryKind)> {
    let name = text.trim();
    match name.strip_suffix('/') {
        _ if name.is_empty() => None,
        Some(folder) => Some((folder.to_owned(), EntryKind::Folder)),
        None => Some((name.to_owned(), kind)),
    }
}

/// The path, relative to the root, of the entry named `name` in the folder `parent`.
///
/// The name may hold `/` to make the folders between, as the reference's. A name the reference
/// refuses is refused, in the reference's order.
pub fn new_entry_path(root: &Path, parent: &Path, name: &str) -> Result<PathBuf, EntryError> {
    if name.contains('\\') {
        return Err(EntryError::Backslash);
    }
    if name.starts_with('/') {
        return Err(EntryError::AbsolutePath);
    }
    let segments: Vec<&str> = name.split('/').collect();
    if segments
        .iter()
        .any(|segment| segment.is_empty() || matches!(*segment, "." | ".."))
    {
        return Err(EntryError::InvalidSegment);
    }
    if !root.is_dir() {
        return Err(EntryError::WorktreeUnavailable);
    }
    let path = segments
        .iter()
        .fold(parent.to_path_buf(), |path, segment| path.join(segment));
    check_free(root, &path)?;
    check_case(root, &path)?;
    if path.components().any(
        |part| matches!(part, Component::Normal(name) if VCS_DIRS.iter().any(|vcs| name == *vcs)),
    ) {
        return Err(EntryError::VcsMetadata(shown(&path)));
    }
    Ok(path)
}

/// The path, relative to the root, that renaming `from` to `name` gives: `name` is a name, not a
/// path.
pub fn renamed_path(root: &Path, from: &Path, name: &str) -> Result<PathBuf, EntryError> {
    let name = name.trim();
    if name.contains('/') || name.contains('\\') || matches!(name, "" | "." | "..") {
        return Err(EntryError::InvalidFilename);
    }
    if !root.is_dir() {
        return Err(EntryError::WorktreeUnavailable);
    }
    if std::fs::symlink_metadata(root.join(from)).is_err() {
        return Err(EntryError::RenameSourceChanged(shown(from)));
    }
    let to = from.with_file_name(name);
    if to == from {
        return Ok(to);
    }
    let case_only = from
        .file_name()
        .is_some_and(|old| old.to_string_lossy().to_lowercase() == name.to_lowercase());
    if !case_only {
        check_free(root, &to)?;
        check_case(root, &to)?;
    }
    if VCS_DIRS.contains(&name) {
        return Err(EntryError::VcsMetadata(shown(&to)));
    }
    Ok(to)
}

/// Refuses a path that an entry has already, or whose folders are files.
fn check_free(root: &Path, path: &Path) -> Result<(), EntryError> {
    if fs::symlink_metadata(root.join(path)).is_ok() && exact(root, path) {
        return Err(EntryError::AlreadyExists(shown(path)));
    }
    let mut at = PathBuf::new();
    for part in path.parent().into_iter().flat_map(Path::components) {
        at.push(part);
        if let Ok(metadata) = fs::metadata(root.join(&at))
            && exact(root, &at)
            && !metadata.is_dir()
        {
            return Err(EntryError::ParentIsNotDirectory(shown(&at)));
        }
    }
    Ok(())
}

/// Refuses a path with a segment that an entry has in other letter case.
fn check_case(root: &Path, path: &Path) -> Result<(), EntryError> {
    let mut at = PathBuf::new();
    for part in path.components() {
        let name = part.as_os_str().to_string_lossy().into_owned();
        if let Some(existing) = other_case(&root.join(&at), &name) {
            at.push(&name);
            return Err(EntryError::CaseConflict {
                name: shown(&at),
                existing: shown(&at.with_file_name(existing)),
            });
        }
        at.push(&name);
    }
    Ok(())
}

/// Whether the folder lists the path's last name as it is, and not in other letter case.
fn exact(root: &Path, path: &Path) -> bool {
    let (Some(folder), Some(name)) = (path.parent(), path.file_name()) else {
        return false;
    };
    fs::read_dir(root.join(folder))
        .into_iter()
        .flatten()
        .flatten()
        .any(|entry| entry.file_name() == name)
}

/// The entry of the folder named `name` in other letter case, if the folder has no `name`.
fn other_case(folder: &Path, name: &str) -> Option<String> {
    let names: Vec<String> = fs::read_dir(folder)
        .ok()?
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    if names.iter().any(|other| other == name) {
        return None;
    }
    let lower = name.to_lowercase();
    names
        .into_iter()
        .find(|other| other.to_lowercase() == lower)
}

fn shown(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// Where a change runs: the checkout and the workspace whose edit reservation it takes.
#[derive(Debug, Clone)]
pub struct Checkout {
    pub root: PathBuf,
    pub workspace: Option<PathBuf>,
}

impl Checkout {
    /// Runs `change` on the entry's path under the reservation, once its folder is checked as
    /// the edit tools check a path: in the checkout, without a link that leaves it, and outside
    /// `.git` and `.jj`. The entry itself is not followed, so a link is changed, not its target.
    fn change(
        &self,
        path: &Path,
        operation: Operation,
        change: impl FnOnce(&Path) -> io::Result<()>,
    ) -> Result<(), EntryError> {
        let failed = |error: String| {
            tracing::warn!(%error, path = %path.display(), "the project entry was not changed");
            EntryError::WriteFailed {
                operation,
                path: shown(path),
            }
        };
        let workspace = self.workspace.as_deref().unwrap_or(&self.root);
        let _reservation = trama_tools::reserve(
            workspace,
            &self.root,
            &trama_tools::CancellationToken::new(),
        )
        .map_err(failed)?;
        let entry = self.entry(path).map_err(failed)?;
        change(&entry).map_err(|error| failed(error.to_string()))
    }

    /// The entry's absolute path, with its folder resolved and checked.
    fn entry(&self, path: &Path) -> Result<PathBuf, String> {
        let name = path
            .file_name()
            .filter(|_| {
                path.components()
                    .all(|part| matches!(part, Component::Normal(_)))
            })
            .ok_or_else(|| format!("`{}` is not an entry of the checkout.", path.display()))?;
        let folder = path.parent().unwrap_or_else(|| Path::new(""));
        let probe = folder.join(PROBE);
        let resolved = trama_tools::path::writable_path(&self.root, &probe)?;
        let real_folder = resolved.real.parent().unwrap_or(&resolved.root);
        Ok(real_folder.join(name))
    }

    /// Creates the empty file or the folder, with the folders between.
    pub fn create(&self, path: &Path, kind: EntryKind) -> Result<(), EntryError> {
        let operation = match kind {
            EntryKind::File => Operation::CreateFile,
            EntryKind::Folder => Operation::CreateFolder,
        };
        self.change(path, operation, |entry| {
            if let Some(parent) = entry.parent() {
                fs::create_dir_all(parent)?;
            }
            match kind {
                EntryKind::File => OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(entry)
                    .map(drop),
                EntryKind::Folder => fs::create_dir(entry),
            }
        })
    }

    /// Renames the entry at `from` to `to`, in the same folder, never over another entry.
    pub fn rename(&self, from: &Path, to: &Path) -> Result<(), EntryError> {
        let target = self.entry(to).map_err(|error| {
            tracing::warn!(%error, path = %to.display(), "the project entry was not renamed");
            EntryError::WriteFailed {
                operation: Operation::Rename,
                path: shown(from),
            }
        })?;
        self.change(from, Operation::Rename, |entry| {
            if let Ok(existing) = fs::symlink_metadata(&target) {
                let source = fs::symlink_metadata(entry)?;
                if (existing.dev(), existing.ino()) != (source.dev(), source.ino()) {
                    return Err(io::Error::from(io::ErrorKind::AlreadyExists));
                }
            }
            fs::rename(entry, &target)
        })
    }

    /// Deletes the file, or the folder with everything in it, for good.
    pub fn delete(&self, path: &Path) -> Result<(), EntryError> {
        self.change(path, Operation::Delete, |entry| {
            if fs::symlink_metadata(entry)?.is_dir() {
                fs::remove_dir_all(entry)
            } else {
                fs::remove_file(entry)
            }
        })
    }

    /// Whether the person can change the folder's entries: it is in the checkout, outside `.git`
    /// and `.jj`, and the disk lets them write it.
    pub fn can_change(&self, folder: &Path) -> bool {
        trama_tools::path::writable_path(&self.root, &folder.join(PROBE)).is_ok()
            && fs::metadata(self.root.join(folder))
                .is_ok_and(|metadata| metadata.is_dir() && !metadata.permissions().readonly())
    }
}

/// A name that stands for an entry of a folder while the folder is checked; it never reaches the
/// disk.
const PROBE: &str = "\u{1}trama-entry";

#[cfg(test)]
#[path = "project_entry_tests.rs"]
mod tests;
