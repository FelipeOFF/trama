use std::borrow::Cow;
use std::fs::File;
use std::io::{self, BufRead as _, BufReader, Read as _};
use std::path::{Path, PathBuf};

use crate::line_merge;

#[derive(Debug, Clone)]
pub struct FileDisk {
    pub root: PathBuf,
    pub path: PathBuf,
    pub workspace: Option<PathBuf>,
    pub limit: u64,
}

#[derive(Debug)]
pub struct DiskText {
    pub raw: String,
    pub writable: bool,
    pub real: PathBuf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileProblem {
    Deleted,
    Unavailable,
    Folder,
    Binary,
    TooLarge,
}

#[derive(Debug)]
pub enum Saved {
    Written(String),
    Changed(Result<DiskText, FileProblem>),
    Failed(String),
}

impl FileDisk {
    pub fn read(&self) -> Result<DiskText, FileProblem> {
        let resolved = trama_tools::path::resolve_path(&self.root, &self.path).map_err(|_| {
            std::fs::metadata(self.root.join(&self.path))
                .err()
                .map_or(FileProblem::Unavailable, |error| read_problem(&error))
        })?;
        let file = resolved.open_file().map_err(|error| read_problem(&error))?;
        let metadata = file.metadata().map_err(|_| FileProblem::Unavailable)?;
        if metadata.is_dir() {
            return Err(FileProblem::Folder);
        }
        if !metadata.is_file() {
            return Err(FileProblem::Deleted);
        }
        self.read_text(file, resolved.real)
            .unwrap_or(Err(FileProblem::Unavailable))
    }

    pub fn read_text(
        &self,
        file: File,
        real: PathBuf,
    ) -> io::Result<Result<DiskText, FileProblem>> {
        let mut reader = BufReader::with_capacity(8_000, file);
        if reader.fill_buf()?.contains(&0) {
            return Ok(Err(FileProblem::Binary));
        }
        let mut bytes = Vec::new();
        reader
            .take(self.limit.saturating_add(1))
            .read_to_end(&mut bytes)?;
        if bytes.len() as u64 > self.limit {
            return Ok(Err(FileProblem::TooLarge));
        }
        Ok(String::from_utf8(bytes)
            .map_err(|_| FileProblem::Binary)
            .map(|raw| DiskText {
                raw,
                writable: is_writable(&self.root, &self.path),
                real,
            }))
    }

    /// Saves the file and observes the successful write before releasing the reservation.
    pub fn save(&self, base: &str, text: String, observe: impl FnOnce(&str)) -> Saved {
        let raw = encode(base, text);
        let workspace = self.workspace.as_deref().unwrap_or(&self.root);
        let reservation = trama_tools::reserve(
            workspace,
            &self.root,
            &trama_tools::CancellationToken::new(),
        );
        let _reservation = match reservation {
            Ok(reservation) => reservation,
            Err(error) => return Saved::Failed(error),
        };
        let saved = trama_tools::path::writable_path(&self.root, &self.path).and_then(|resolved| {
            resolved
                .write_if_unchanged(base.as_bytes(), raw.as_bytes())
                .map_err(|error| error.to_string())
        });
        match saved {
            Ok(true) => {
                observe(&raw);
                Saved::Written(raw)
            }
            Ok(false) => Saved::Changed(self.read()),
            Err(error) => match self.read() {
                Ok(disk) if disk.raw == base && disk.writable => Saved::Failed(error),
                changed => Saved::Changed(changed),
            },
        }
    }
}

fn read_problem(error: &io::Error) -> FileProblem {
    match error.kind() {
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory => FileProblem::Deleted,
        _ => FileProblem::Unavailable,
    }
}

fn is_writable(root: &Path, path: &Path) -> bool {
    trama_tools::path::writable_path(root, path).is_ok_and(|resolved| resolved.can_write())
}

/// The Zed buffer uses LF internally and displays the document without its UTF-8 signature.
pub fn normalized(raw: &str) -> Cow<'_, str> {
    let body = raw.strip_prefix('\u{feff}').unwrap_or(raw);
    language::LineEnding::normalize_cow(Cow::Borrowed(body))
}

fn encode(base: &str, text: String) -> String {
    let has_bom = base.starts_with('\u{feff}');
    if !has_bom && !base.contains('\r') {
        return text;
    }
    let mut raw = String::with_capacity(text.len());
    if has_bom {
        raw.push('\u{feff}');
    }
    if base.contains('\r') {
        preserve_endings(base, &text, &mut raw);
    } else {
        raw.push_str(&text);
    }
    raw
}

fn preserve_endings(base: &str, text: &str, raw: &mut String) {
    let endings = endings_of(base);
    let fallback = endings.first().copied().unwrap_or("\n");
    let base = normalized(base);
    let old: Vec<_> = base.split_inclusive('\n').collect();
    let new: Vec<_> = text.split_inclusive('\n').collect();
    for op in line_merge::diff(&old, &new) {
        let old_range = op.old_range();
        let old_end = old_range.end;
        for (old_row, new_row) in (old_range.start..).zip(op.new_range()) {
            let line = new[new_row];
            if let Some(body) = line.strip_suffix('\n') {
                raw.push_str(body);
                let ending = endings.get(old_row).filter(|_| old_row < old_end);
                raw.push_str(ending.copied().unwrap_or(fallback));
            } else {
                raw.push_str(line);
            }
        }
    }
}

fn endings_of(raw: &str) -> Vec<&str> {
    let mut endings = Vec::new();
    let mut end = 0;
    for (offset, separator) in raw.match_indices(['\r', '\n']) {
        if offset < end {
            continue;
        }
        let ending = if raw[offset..].starts_with("\r\n") {
            "\r\n"
        } else {
            separator
        };
        end = offset + ending.len();
        endings.push(ending);
    }
    endings
}

#[cfg(test)]
#[path = "file_disk_tests.rs"]
mod tests;
