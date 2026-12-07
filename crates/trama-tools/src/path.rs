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

use crate::{Context, regular_file};

/// Um membro de um workspace virtual: o apelido, o primeiro trecho dos caminhos dele, e a raiz.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Member {
    pub alias: String,
    pub root: PathBuf,
}

impl trama_core::MemberFolder for Member {
    fn alias(&self) -> &str {
        &self.alias
    }

    fn folder(&self) -> &Path {
        &self.root
    }
}

/// Um caminho resolvido e a raiz aberta que limita seus acessos seguintes.
#[derive(Debug)]
pub struct Resolved {
    pub real: PathBuf,
    pub root: PathBuf,
    root_dir: OwnedFd,
    /// O apelido do membro, num workspace virtual: o caminho mostrado começa por ele.
    alias: Option<String>,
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
        match (path.strip_prefix(&self.root), &self.alias) {
            (Ok(relative), None) if relative.as_os_str().is_empty() => ".".to_owned(),
            (Ok(relative), None) => relative.display().to_string(),
            (Ok(relative), Some(alias)) if relative.as_os_str().is_empty() => alias.clone(),
            (Ok(relative), Some(alias)) => format!("{alias}/{}", relative.display()),
            (Err(_), _) => path.display().to_string(),
        }
    }

    /// O mesmo caminho, mostrado a partir do apelido do membro.
    #[must_use]
    fn aliased(mut self, alias: &str) -> Self {
        self.alias = Some(alias.to_owned());
        self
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
    fn parent<'p>(&self, path: &'p Path, create: bool) -> io::Result<(OwnedFd, &'p OsStr)> {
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
                Err(rustix::io::Errno::NOENT) if create => {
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
        let (directory, name) = self.parent(path, true)?;
        super::write_file::write(directory, name, bytes, new)
    }

    /// Compares the existing file just before replacing it, under the caller's edit reservation.
    pub fn write_if_unchanged(&self, expected: &[u8], bytes: &[u8]) -> io::Result<bool> {
        let (directory, name) = self.parent(&self.real, false)?;
        super::write_file::write_if_unchanged(directory, name, expected, bytes)
    }

    /// Apaga o arquivo em `path`.
    pub fn remove(&self, path: &Path) -> io::Result<()> {
        let (directory, name) = self.parent(path, true)?;
        Ok(fs::unlinkat(&directory, name, AtFlags::empty())?)
    }

    /// Move o arquivo em `from` para `to`, que fica no checkout de `target`.
    pub fn rename(&self, from: &Path, target: &Self, to: &Path) -> io::Result<()> {
        let (source, name) = self.parent(from, false)?;
        let (destination, new_name) = target.parent(to, true)?;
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

    /// Opens the resolved entry for a reader that needs its own size or format checks.
    pub fn open_file(&self) -> io::Result<File> {
        Ok(File::from(self.open(&self.real, OFlags::empty())?))
    }

    pub fn can_write(&self) -> bool {
        self.open(&self.real, OFlags::WRONLY)
            .and_then(|file| File::from(file).metadata())
            .is_ok_and(|metadata| metadata.is_file())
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
pub(crate) fn revision(metadata: &fs::Stat) -> u64 {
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
    resolve_path(root, Path::new(path))
}

/// Resolves an existing path in the checkout, including non-UTF-8 filenames.
pub fn resolve_path(root: &Path, path: &Path) -> Result<Resolved, String> {
    let root = root
        .canonicalize()
        .map_err(|error| format!("The checkout root cannot be read: {error}"))?;
    let root_dir = fs::open(&root, read_flags() | OFlags::DIRECTORY, Mode::empty())
        .map_err(|error| format!("The checkout root cannot be read: {error}"))?;
    let lexical = normalized(&root.join(path));
    if !lexical.starts_with(&root) {
        return Err(format!(
            "`{}` is outside the checkout; tools only reach files inside it.",
            path.display()
        ));
    }
    let real = lexical.canonicalize().map_err(|error| match error.kind() {
        io::ErrorKind::NotFound => format!("`{}` does not exist.", path.display()),
        _ => format!("`{}` cannot be read: {error}", path.display()),
    })?;
    if !real.starts_with(&root) {
        return Err(format!(
            "`{}` goes through a symlink that leaves the checkout; tools only reach files \
             inside it.",
            path.display()
        ));
    }
    Ok(Resolved {
        real,
        root,
        root_dir,
        alias: None,
    })
}

/// Resolve um caminho que uma tool de edição vai gravar.
///
/// O arquivo pode ainda não existir, nem a pasta dele. A parte que existe é resolvida como em
/// [`resolve`]; a que falta fica como foi pedida. Um caminho com `.git` ou `.jj`, no pedido ou no
/// real, é recusado.
pub fn writable(root: &Path, path: &str) -> Result<Resolved, String> {
    writable_path(root, Path::new(path))
}

/// Resolves a writable path without converting its filename to UTF-8.
pub fn writable_path(root: &Path, path: &Path) -> Result<Resolved, String> {
    let asked = path.display();
    // Um marcador num caminho não volta ao valor (J38): gravar com ele criaria outro arquivo.
    if trama_core::redaction::has_marker(&path.to_string_lossy()) {
        return Err(format!(
            "`{asked}` has a redaction marker, and a path cannot be restored from one, so nothing \
             was written. Write the path without the marker."
        ));
    }
    let resolved_root = resolve(root, ".")?;
    let root = resolved_root.root;
    let lexical = normalized(&root.join(path));
    if !lexical.starts_with(&root) {
        return Err(format!(
            "`{asked}` is outside the checkout; tools only reach files inside it."
        ));
    }
    if lexical == root {
        return Err(format!("`{asked}` is the checkout root, not a file."));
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
        .map_err(|error| format!("`{asked}` cannot be written: {error}"))?;
    if !real.starts_with(&root) {
        return Err(format!(
            "`{asked}` goes through a symlink that leaves the checkout; tools only write files \
             inside it."
        ));
    }
    real.extend(missing.iter().rev());
    for candidate in [&lexical, &real] {
        if candidate.strip_prefix(&root).is_ok_and(in_version_control) {
            return Err(format!(
                "`{asked}` is inside a version control folder (`.git` or `.jj`), which the edit \
                 tools never write."
            ));
        }
    }
    Ok(Resolved {
        real,
        root,
        root_dir: resolved_root.root_dir,
        alias: None,
    })
}

/// Onde um caminho pedido cai num checkout com membros.
enum Located<'c> {
    /// O checkout não tem membros: o caminho é da raiz, como sempre.
    Plain,
    /// A raiz do workspace virtual, que só tem os membros.
    Virtual,
    /// Dentro de um membro, com o caminho relativo à raiz dele.
    Member(&'c Member, String),
}

/// Acha o membro de `path`: pelo apelido no primeiro trecho ou pelo caminho absoluto dentro da
/// raiz de um membro (K33). A project attached to the thread (#150) is reached the same way; in a
/// plain checkout, any other path stays in the checkout.
fn locate<'c>(context: &'c Context, path: &str) -> Result<Located<'c>, String> {
    let virtual_root = trama_core::Folders::of(&context.root, &context.members).is_virtual();
    if !virtual_root && context.attached.is_empty() {
        return Ok(Located::Plain);
    }
    let asked = Path::new(path);
    if asked.is_absolute() {
        return match in_member_root(context, asked) {
            Some(located) => Ok(located),
            None if !virtual_root => Ok(Located::Plain),
            None => Err(outside_members(context, path)),
        };
    }
    if virtual_root {
        in_virtual_root(context, path)
    } else {
        Ok(in_attached(context, asked))
    }
}

/// Where a relative path falls at the root of a virtual workspace: in the member or attachment its
/// first part names, or at the root, which only holds them.
fn in_virtual_root<'c>(context: &'c Context, path: &str) -> Result<Located<'c>, String> {
    let mut parts: Vec<&OsStr> = Vec::new();
    let asked = Path::new(path);
    for component in asked.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if parts.pop().is_none() {
                    return Err(outside_members(context, path));
                }
            }
            Component::Normal(name) => parts.push(name),
            Component::RootDir | Component::Prefix(_) => {
                return Err(outside_members(context, path));
            }
        }
    }
    let Some((first, rest)) = parts.split_first() else {
        return Ok(Located::Virtual);
    };
    if let Some(member) = context
        .members
        .iter()
        .find(|member| OsStr::new(&member.alias) == *first)
    {
        let rest: PathBuf = rest.iter().collect();
        return Ok(Located::Member(member, relative_text(&rest)));
    }
    let normalized: PathBuf = parts.iter().collect();
    attached_at(context, &normalized).ok_or_else(|| outside_members(context, path))
}

/// The member or attachment whose root holds the absolute path, if one does.
fn in_member_root<'c>(context: &'c Context, asked: &Path) -> Option<Located<'c>> {
    let lexical = normalized(asked);
    for member in context.members.iter().chain(&context.attached) {
        let canonical = member
            .root
            .canonicalize()
            .unwrap_or_else(|_| member.root.clone());
        for base in [&member.root, &canonical] {
            if let Ok(rest) = lexical.strip_prefix(base) {
                return Some(Located::Member(member, relative_text(rest)));
            }
        }
    }
    None
}

/// Where a relative path falls in a plain checkout with attached projects: in the attachment its
/// first part names, or in the checkout.
fn in_attached<'c>(context: &'c Context, asked: &Path) -> Located<'c> {
    attached_at(context, asked.strip_prefix(".").unwrap_or(asked)).unwrap_or(Located::Plain)
}

/// The matching attachment. Members of attached virtual workspaces precede their parent alias.
fn attached_at<'c>(context: &'c Context, asked: &Path) -> Option<Located<'c>> {
    context.attached.iter().find_map(|member| {
        asked
            .strip_prefix(&member.alias)
            .ok()
            .map(|rest| Located::Member(member, relative_text(rest)))
    })
}

fn relative_text(rest: &Path) -> String {
    if rest.as_os_str().is_empty() {
        ".".to_owned()
    } else {
        rest.display().to_string()
    }
}

/// Os apelidos, como o modelo os escreve.
fn aliases(context: &Context) -> String {
    context
        .members
        .iter()
        .chain(&context.attached)
        .map(|member| format!("`{}/`", member.alias))
        .collect::<Vec<_>>()
        .join(", ")
}

fn outside_members(context: &Context, path: &str) -> String {
    format!(
        "`{path}` is outside the members; tools only reach files inside them. Start the path \
         with a member ({}) or give an absolute path inside one.",
        aliases(context)
    )
}

/// O erro de um caminho que é a raiz do workspace virtual, onde só há os membros.
pub fn virtual_root(context: &Context, path: &str) -> String {
    format!(
        "`{path}` is the root of the virtual workspace, which only holds the members: {}.",
        aliases(context)
    )
}

/// Resolve um caminho de leitura da chamada, como [`resolve`], pelo membro num workspace
/// virtual.
pub fn resolve_in(context: &Context, path: &str) -> Result<Resolved, String> {
    match locate(context, path)? {
        Located::Plain => resolve(&context.root, path),
        Located::Virtual => Err(virtual_root(context, path)),
        Located::Member(member, rest) => {
            resolve(&member.root, &rest).map(|resolved| resolved.aliased(&member.alias))
        }
    }
}

/// Resolve um caminho que uma tool de edição vai gravar, como [`writable`], pelo membro num
/// workspace virtual.
pub fn writable_in(context: &Context, path: &str) -> Result<Resolved, String> {
    match locate(context, path)? {
        Located::Plain => writable(&context.root, path),
        Located::Virtual => Err(virtual_root(context, path)),
        Located::Member(member, rest) => {
            writable(&member.root, &rest).map(|resolved| resolved.aliased(&member.alias))
        }
    }
}

/// A raiz de cada membro, resolvida, quando o caminho pedido é a raiz do workspace virtual;
/// `None` nos outros caminhos.
pub fn members_at(context: &Context, path: &str) -> Result<Option<Vec<Resolved>>, String> {
    if !matches!(locate(context, path)?, Located::Virtual) {
        return Ok(None);
    }
    context
        .members
        .iter()
        .chain(&context.attached)
        .filter(|member| !member.alias.contains('/'))
        .map(|member| resolve(&member.root, ".").map(|resolved| resolved.aliased(&member.alias)))
        .collect::<Result<Vec<_>, _>>()
        .map(Some)
}

/// Se algum componente do caminho é uma pasta de controle de versão.
pub fn in_version_control(relative: &Path) -> bool {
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
