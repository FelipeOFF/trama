//! Os caminhos das tools ficam dentro do checkout, inclusive durante a abertura (H13).
//!
//! As tools de edição também não gravam em pasta de controle de versão (`.git`, `.jj`), nem
//! pelo caminho pedido nem pelo caminho real.

use std::ffi::OsStr;
use std::fs::File;
use std::hash::{DefaultHasher, Hash, Hasher};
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
    pub revision: u64,
}

impl Resolved {
    /// A reserva vale até este descritor fechar e também coordena outros processos do runtime.
    pub fn try_lock(&self) -> io::Result<()> {
        Ok(fs::flock(
            &self.root_dir,
            fs::FlockOperation::NonBlockingLockExclusive,
        )?)
    }

    pub fn unlock(&self) -> io::Result<()> {
        Ok(fs::flock(&self.root_dir, fs::FlockOperation::Unlock)?)
    }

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
        let mut directory = self.root_dir.try_clone()?;
        let mut parts = self.parts(path)?.into_iter().peekable();
        while let Some(name) = parts.next() {
            let flags = if parts.peek().is_some() {
                OFlags::DIRECTORY
            } else {
                flags
            };
            directory = fs::openat(&directory, name, read_flags() | flags, Mode::empty())?;
        }
        Ok(directory)
    }

    /// Os nomes do caminho a partir da raiz.
    fn parts<'p>(&self, path: &'p Path) -> io::Result<Vec<&'p OsStr>> {
        let relative = path.strip_prefix(&self.root).map_err(|_| {
            io::Error::new(
                io::ErrorKind::PermissionDenied,
                "path is outside the checkout",
            )
        })?;
        relative
            .components()
            .map(|part| match part {
                Component::Normal(name) => Ok(name),
                _ => Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "invalid path component",
                )),
            })
            .collect()
    }

    /// A pasta de `path` aberta pelo mesmo caminho seguro, com as pastas que faltam criadas, e o
    /// nome do arquivo nela.
    fn parent<'p>(&self, path: &'p Path) -> io::Result<(OwnedFd, &'p OsStr)> {
        let mut parts = self.parts(path)?;
        let name = parts.pop().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "the checkout root is not a file",
            )
        })?;
        let mut directory = self.root_dir.try_clone()?;
        for part in parts {
            let flags = read_flags() | OFlags::DIRECTORY;
            directory = match fs::openat(&directory, part, flags, Mode::empty()) {
                Err(rustix::io::Errno::NOENT) => {
                    fs::mkdirat(&directory, part, Mode::from_raw_mode(0o777))?;
                    fs::openat(&directory, part, flags, Mode::empty())?
                }
                opened => opened?,
            };
        }
        Ok((directory, name))
    }

    /// Grava o arquivo em `path` com `bytes`. Um arquivo `new` não pode existir ainda; um que
    /// existe fica com as permissões dele.
    pub fn write(&self, path: &Path, bytes: &[u8], new: bool) -> io::Result<()> {
        let (directory, name) = self.parent(path)?;
        super::write_file::write(directory, name, bytes, new)
    }

    /// Apaga o arquivo em `path`.
    pub fn remove(&self, path: &Path) -> io::Result<()> {
        let (directory, name) = self.parent(path)?;
        Ok(fs::unlinkat(&directory, name, AtFlags::empty())?)
    }

    /// Move o arquivo em `from` para `to`, que fica no checkout de `target`.
    pub fn rename(&self, from: &Path, target: &Self, to: &Path) -> io::Result<()> {
        let (source, name) = self.parent(from)?;
        let (destination, new_name) = target.parent(to)?;
        Ok(fs::renameat_with(
            &source,
            name,
            &destination,
            new_name,
            fs::RenameFlags::NOREPLACE,
        )?)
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
                revision: revision(&metadata),
            });
        }
        entries.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(entries)
    }
}

/// Leituras mudam atime, e o marcador altera a pasta que o contém; nenhum dos dois é edição.
fn revision(metadata: &fs::Stat) -> u64 {
    let mut hash = DefaultHasher::new();
    (metadata.st_dev, metadata.st_ino, metadata.st_mode).hash(&mut hash);
    if FileType::from_raw_mode(metadata.st_mode) != FileType::Directory {
        (
            metadata.st_size,
            metadata.st_mtime,
            metadata.st_mtime_nsec,
            metadata.st_ctime,
            metadata.st_ctime_nsec,
        )
            .hash(&mut hash);
    }
    hash.finish()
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

/// Resolve um caminho que uma tool de edição vai gravar.
///
/// O arquivo pode ainda não existir, nem a pasta dele. A parte que existe é resolvida como em
/// [`resolve`]; a que falta fica como foi pedida. Um caminho com `.git` ou `.jj`, no pedido ou no
/// real, é recusado.
pub fn writable(root: &Path, path: &str) -> Result<Resolved, String> {
    // Um marcador num caminho não volta ao valor (J38): gravar com ele criaria outro arquivo.
    if trama_core::redaction::has_marker(path) {
        return Err(format!(
            "`{path}` has a redaction marker, and a path cannot be restored from one, so nothing \
             was written. Write the path without the marker."
        ));
    }
    let resolved_root = resolve(root, ".")?;
    let root = resolved_root.root;
    let lexical = normalized(&root.join(path));
    if !lexical.starts_with(&root) {
        return Err(format!(
            "`{path}` is outside the checkout; tools only reach files inside it."
        ));
    }
    if lexical == root {
        return Err(format!("`{path}` is the checkout root, not a file."));
    }
    let mut existing = lexical.as_path();
    let mut missing = Vec::new();
    while std::fs::symlink_metadata(existing).is_err() {
        let Some(name) = existing.file_name() else {
            break;
        };
        missing.push(name.to_owned());
        existing = existing.parent().unwrap_or(&root);
    }
    let mut real = existing
        .canonicalize()
        .map_err(|error| format!("`{path}` cannot be written: {error}"))?;
    if !real.starts_with(&root) {
        return Err(format!(
            "`{path}` goes through a symlink that leaves the checkout; tools only write files \
             inside it."
        ));
    }
    real.extend(missing.iter().rev());
    for candidate in [&lexical, &real] {
        if candidate.strip_prefix(&root).is_ok_and(in_version_control) {
            return Err(format!(
                "`{path}` is inside a version control folder (`.git` or `.jj`), which the edit \
                 tools never write."
            ));
        }
    }
    Ok(Resolved {
        real,
        root,
        root_dir: resolved_root.root_dir,
    })
}

/// Se algum componente do caminho é uma pasta de controle de versão.
fn in_version_control(relative: &Path) -> bool {
    relative.components().any(|part| {
        let Component::Normal(name) = part else {
            return false;
        };
        [".git", ".jj"]
            .iter()
            .any(|vcs| name.as_bytes().eq_ignore_ascii_case(vcs.as_bytes()))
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
