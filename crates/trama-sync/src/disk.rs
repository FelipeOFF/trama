//! A leitura do disco: o walk que segue o `.gitignore` e o conteúdo de cada entrada.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use ignore::{DirEntry, WalkBuilder};

use crate::{Content, ContentHash, SyncError, TEXT_LIMIT};

/// Quanto antes do walk um mtime ainda não prova que o arquivo parou de mudar. Cobre os relógios
/// de disco grossos, de até 2 s, em que uma edição logo depois do sync fica com o mesmo mtime.
const UNSETTLED: Duration = Duration::from_secs(2);

/// Uma entrada do disco: um arquivo comum ou um symlink, com o que o índice compara.
#[derive(Debug, Clone)]
pub(crate) struct Entry {
    /// O caminho relativo à raiz, separado por `/`.
    pub(crate) path: String,
    pub(crate) link: bool,
    pub(crate) executable: bool,
    pub(crate) size: u64,
    /// O mtime em nanossegundos desde a época Unix.
    pub(crate) mtime: i64,
    /// Se o mtime é recente demais para provar, num sync seguinte, que o arquivo não mudou.
    pub(crate) unsettled: bool,
}

/// O conteúdo lido de uma entrada.
#[derive(Debug, Clone)]
pub(crate) struct Read {
    pub(crate) content: Content,
    pub(crate) hash: ContentHash,
    /// Os bytes, quando o conteúdo é binário e vai para um blob.
    pub(crate) blob: Option<Vec<u8>>,
}

pub(crate) fn disk_error(path: &Path, error: impl ToString) -> SyncError {
    SyncError::Disk {
        path: path.to_path_buf(),
        reason: error.to_string(),
    }
}

/// O caminho relativo em UTF-8, separado por `/`.
fn relative(root: &Path, path: &Path) -> Result<String, SyncError> {
    let relative = path
        .strip_prefix(root)
        .map_err(|error| disk_error(path, error))?;
    let parts = relative
        .components()
        .map(|part| {
            part.as_os_str()
                .to_str()
                .ok_or_else(|| SyncError::NonUtf8Path {
                    path: path.to_path_buf(),
                })
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(parts.join("/"))
}

/// As entradas do checkout em `root`, por caminho.
///
/// Segue os `.gitignore` do checkout mesmo fora de um repositório git, e só eles: nem os de
/// fora da raiz, nem o `.git/info/exclude`, nem o global da pessoa, que mudam de máquina para
/// máquina. Pula todo `.git`, em qualquer nível, e os caminhos de `excluded`, relativos à raiz.
/// Um symlink vira entrada e não é seguido.
pub(crate) fn walk(root: &Path, excluded: &[PathBuf]) -> Result<Vec<Entry>, SyncError> {
    let mut builder = WalkBuilder::new(root);
    builder
        .standard_filters(false)
        .git_ignore(true)
        .require_git(false)
        .hidden(false)
        .parents(false)
        .follow_links(false)
        .sort_by_file_name(|a, b| a.cmp(b));
    let excluded: Vec<PathBuf> = excluded.iter().map(|path| root.join(path)).collect();
    builder.filter_entry(move |entry: &DirEntry| {
        entry.file_name() != ".git" && !excluded.iter().any(|path| entry.path() == path)
    });
    let settled_before = settled_before();
    let mut entries = Vec::new();
    for found in builder.build() {
        let found = found.map_err(|error| disk_error(root, error))?;
        let Some(file_type) = found.file_type() else {
            continue;
        };
        if found.depth() == 0 || !(file_type.is_file() || file_type.is_symlink()) {
            continue;
        }
        entries.push(entry(root, found.path(), settled_before)?);
    }
    Ok(entries)
}

/// A entrada no caminho `relative`, como o walk a veria agora.
pub(crate) fn stat(root: &Path, relative: &str) -> Result<Entry, SyncError> {
    entry(root, &root.join(relative), settled_before())
}

/// O instante antes do qual um mtime prova que o arquivo parou de mudar.
fn settled_before() -> SystemTime {
    SystemTime::now()
        .checked_sub(UNSETTLED)
        .unwrap_or(UNIX_EPOCH)
}

fn entry(root: &Path, path: &Path, settled_before: SystemTime) -> Result<Entry, SyncError> {
    let metadata = fs::symlink_metadata(path).map_err(|error| disk_error(path, error))?;
    let modified = metadata
        .modified()
        .map_err(|error| disk_error(path, error))?;
    let link = metadata.file_type().is_symlink();
    Ok(Entry {
        path: relative(root, path)?,
        link,
        executable: !link && executable(&metadata),
        size: metadata.len(),
        mtime: nanos(modified),
        unsettled: modified >= settled_before,
    })
}

#[cfg(unix)]
fn executable(metadata: &fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    metadata.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
fn executable(_metadata: &fs::Metadata) -> bool {
    false
}

fn nanos(time: SystemTime) -> i64 {
    match time.duration_since(UNIX_EPOCH) {
        Ok(after) => i64::try_from(after.as_nanos()).unwrap_or(i64::MAX),
        Err(before) => i64::try_from(before.duration().as_nanos()).map_or(i64::MIN, |n| -n),
    }
}

/// O conteúdo da entrada: texto UTF-8 de até [`TEXT_LIMIT`] bytes, binário ou o alvo do link.
pub(crate) fn read(root: &Path, entry: &Entry) -> Result<Read, SyncError> {
    let path = root.join(&entry.path);
    if entry.link {
        let target = fs::read_link(&path).map_err(|error| disk_error(&path, error))?;
        let target = target
            .to_str()
            .ok_or_else(|| SyncError::NonUtf8Path { path: path.clone() })?
            .to_owned();
        return Ok(Read {
            hash: ContentHash::of(target.as_bytes()),
            content: Content::Link(target),
            blob: None,
        });
    }
    let mut bytes = fs::read(&path).map_err(|error| disk_error(&path, error))?;
    let hash = ContentHash::of(&bytes);
    if bytes.len() <= TEXT_LIMIT {
        match String::from_utf8(bytes) {
            Ok(text) => {
                return Ok(Read {
                    content: Content::Text(text),
                    hash,
                    blob: None,
                });
            }
            Err(error) => bytes = error.into_bytes(),
        }
    }
    Ok(Read {
        content: Content::Binary(hash),
        hash,
        blob: Some(bytes),
    })
}

/// Se o checkout em `root` aceita escrita: cria na raiz um arquivo temporário, já apagado.
///
/// O erro traz o motivo, como a permissão negada.
pub fn check_writable(root: &Path) -> io::Result<()> {
    tempfile::tempfile_in(root).map(drop)
}
