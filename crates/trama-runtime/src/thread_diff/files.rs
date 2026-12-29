use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

use sha2::{Digest as _, Sha256};
use similar::{DiffOp, TextDiff};

use super::{DiffError, FileDiff, FileStatus, LineCounts, LineOp, Side};

/// How long the line diff of a file can take before it settles for a coarser one.
const DIFF_TIMEOUT: Duration = Duration::from_secs(1);
/// The largest side of a file, in bytes, the diff reads as text; a larger one shows as binary.
pub const MAX_TEXT_BYTES: usize = 4 * 1024 * 1024;
/// How many bytes are looked at for a NUL, as git does.
const BINARY_PROBE: usize = 8000;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum BinaryHash {
    Skip,
    Compute,
}

pub(super) fn working_file_diff(
    root: &Path,
    path: PathBuf,
    old_path: Option<PathBuf>,
    old: Side,
) -> Result<FileDiff, DiffError> {
    let (new, binary_hash) = read_disk(root, &path, BinaryHash::Compute)?;
    let mut diff = file_diff(path, old, new);
    diff.binary_hash = binary_hash;
    if old_path.is_some() && diff.new != Side::Absent {
        diff.status = FileStatus::Renamed;
        diff.old_path = old_path;
    }
    Ok(diff)
}

/// The working tree's side. Links are shown as links, and a replaced parent looks deleted.
type WorkingSide = (Side, Option<[u8; 32]>);

pub(super) fn read_disk(
    root: &Path,
    path: &Path,
    hash: BinaryHash,
) -> Result<WorkingSide, DiffError> {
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
                .map(|target| disk_side(target.to_bytes(), hash))
                .map_err(|error| unreadable(error.into()));
        }
        Err(error) => return Err(unreadable(error.into())),
    };
    let metadata = file.metadata().map_err(unreadable)?;
    if !metadata.is_file() {
        return Ok((Side::Binary, None));
    }
    read_regular_file(file, metadata.len(), hash).map_err(unreadable)
}

fn read_regular_file(
    mut file: impl Read,
    size: u64,
    hash: BinaryHash,
) -> std::io::Result<WorkingSide> {
    let mut bytes = Vec::new();
    if size <= MAX_TEXT_BYTES as u64 {
        file.by_ref()
            .take(MAX_TEXT_BYTES as u64 + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() <= MAX_TEXT_BYTES {
            return Ok(disk_side(&bytes, hash));
        }
    }
    if hash == BinaryHash::Skip {
        return Ok((Side::Binary, None));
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

fn disk_side(bytes: &[u8], hash: BinaryHash) -> WorkingSide {
    let side = side(bytes);
    let hash =
        (side == Side::Binary && hash == BinaryHash::Compute).then(|| Sha256::digest(bytes).into());
    (side, hash)
}

/// The side of the bytes: text when they are UTF-8 without a NUL near the start.
pub(super) fn side(bytes: &[u8]) -> Side {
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
    let (counts, ops) = texts(&old, &new).map_or_else(
        || (LineCounts::default(), Vec::new()),
        |(old, new)| {
            let diff = diff_lines(old, new);
            (count_ops(diff.ops()), line_operations(diff.ops()))
        },
    );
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

pub(super) fn count_lines(old: &Side, new: &Side) -> LineCounts {
    texts(old, new).map_or_else(LineCounts::default, |(old, new)| {
        count_ops(diff_lines(old, new).ops())
    })
}

fn texts<'a>(old: &'a Side, new: &'a Side) -> Option<(&'a str, &'a str)> {
    match (old, new) {
        (Side::Binary, _) | (_, Side::Binary) => None,
        _ => Some((old.text().unwrap_or(""), new.text().unwrap_or(""))),
    }
}

fn diff_lines<'a>(old: &'a str, new: &'a str) -> TextDiff<'a, 'a, 'a, str> {
    TextDiff::configure()
        .timeout(DIFF_TIMEOUT)
        .diff_lines(old, new)
}

fn count_ops(ops: &[DiffOp]) -> LineCounts {
    let mut counts = LineCounts::default();
    for op in ops {
        if !matches!(op, DiffOp::Equal { .. }) {
            counts.added += op.new_range().len();
            counts.deleted += op.old_range().len();
        }
    }
    counts
}

fn line_operations(diff: &[DiffOp]) -> Vec<LineOp> {
    let mut ops = Vec::new();
    for op in diff {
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

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn branch_diff_count_never_reads_a_file_known_to_be_oversized() {
        struct Unreadable;
        impl Read for Unreadable {
            fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
                Err(std::io::Error::other("oversized content was read"))
            }
        }

        let size = MAX_TEXT_BYTES as u64 + 1;
        assert_eq!(
            read_regular_file(Unreadable, size, BinaryHash::Skip).unwrap(),
            (Side::Binary, None)
        );
        assert!(read_regular_file(Unreadable, size, BinaryHash::Compute).is_err());
        assert_eq!(
            disk_side(b"\0binary", BinaryHash::Skip),
            (Side::Binary, None)
        );
        assert!(disk_side(b"\0binary", BinaryHash::Compute).1.is_some());
    }
}
