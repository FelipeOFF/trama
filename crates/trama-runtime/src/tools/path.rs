//! Os caminhos das tools ficam dentro do checkout, inclusive durante a abertura (H13).

use std::fs::File;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::{Component, Path, PathBuf};

use rustix::fd::OwnedFd;
use rustix::fs::{self, AtFlags, Dir, FileType, Mode, OFlags};

use crate::regular_file;

/// Um caminho resolvido e a raiz aberta que limita seus acessos seguintes.
#[derive(Debug)]
pub struct Resolved {
    pub real: PathBuf,
    pub root: PathBuf,
    root_dir: OwnedFd,
}

#[derive(Debug)]
pub struct Entry {
    pub path: PathBuf,
    pub kind: FileType,
}

impl Resolved {
    pub fn shown(&self, path: &Path) -> String {
        match path.strip_prefix(&self.root) {
            Ok(relative) if relative.as_os_str().is_empty() => ".".to_owned(),
            Ok(relative) => relative.display().to_string(),
            Err(_) => path.display().to_string(),
        }
    }

    /// Cada componente é aberto a partir do anterior, sem seguir um symlink novo entre o
    /// canonicalize e o open. O descritor da raiz também sobrevive à troca do caminho dela.
    fn open(&self, path: &Path, flags: OFlags) -> io::Result<OwnedFd> {
        let relative = path.strip_prefix(&self.root).map_err(|_| {
            io::Error::new(
                io::ErrorKind::PermissionDenied,
                "path is outside the checkout",
            )
        })?;
        let mut directory = self.root_dir.try_clone()?;
        let mut parts = relative.components().peekable();
        while let Some(part) = parts.next() {
            let Component::Normal(name) = part else {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "invalid path component",
                ));
            };
            let flags = if parts.peek().is_some() {
                OFlags::DIRECTORY
            } else {
                flags
            };
            directory = fs::openat(&directory, name, read_flags() | flags, Mode::empty())?;
        }
        Ok(directory)
    }

    pub fn read(&self, path: &Path) -> io::Result<Vec<u8>> {
        regular_file::read_opened(File::from(self.open(path, OFlags::empty())?))
    }

    pub fn entries(&self, path: &Path) -> io::Result<Vec<Entry>> {
        let mut directory = Dir::read_from(self.open(path, OFlags::DIRECTORY)?)?;
        let mut entries = Vec::new();
        while let Some(entry) = directory.next() {
            let entry = entry?;
            let name = entry.file_name();
            if matches!(name.to_bytes(), b"." | b"..") {
                continue;
            }
            let metadata = fs::statat(directory.fd()?, name, AtFlags::SYMLINK_NOFOLLOW)?;
            entries.push(Entry {
                path: path.join(std::ffi::OsStr::from_bytes(name.to_bytes())),
                kind: FileType::from_raw_mode(metadata.st_mode),
            });
        }
        entries.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(entries)
    }
}

const fn read_flags() -> OFlags {
    OFlags::RDONLY
        .union(OFlags::NOFOLLOW)
        .union(OFlags::CLOEXEC)
        .union(OFlags::NONBLOCK)
}

pub fn resolve(root: &Path, path: &str) -> Result<Resolved, String> {
    let root = root
        .canonicalize()
        .map_err(|error| format!("The checkout root cannot be read: {error}"))?;
    let root_dir = fs::open(&root, read_flags() | OFlags::DIRECTORY, Mode::empty())
        .map_err(|error| format!("The checkout root cannot be read: {error}"))?;
    let lexical = normalized(&root.join(path));
    if !lexical.starts_with(&root) {
        return Err(format!(
            "`{path}` is outside the checkout; tools only reach files inside it."
        ));
    }
    let real = lexical.canonicalize().map_err(|error| match error.kind() {
        io::ErrorKind::NotFound => format!("`{path}` does not exist."),
        _ => format!("`{path}` cannot be read: {error}"),
    })?;
    if !real.starts_with(&root) {
        return Err(format!(
            "`{path}` goes through a symlink that leaves the checkout; tools only reach files \
             inside it."
        ));
    }
    Ok(Resolved {
        real,
        root,
        root_dir,
    })
}

fn normalized(path: &Path) -> PathBuf {
    let mut normal = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                normal.pop();
            }
            other => normal.push(other),
        }
    }
    normal
}

#[cfg(test)]
#[path = "path_tests.rs"]
mod tests;
