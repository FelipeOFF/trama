//! A leitura do disco: o walk que segue o `.gitignore` e o conteúdo de cada entrada.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use ignore::{DirEntry, WalkBuilder};

use crate::content::Loaded;
use crate::{SyncError, paths};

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
/// máquina. Pula todo `.git`, em qualquer nível, e os caminhos de `excluded`, relativos à raiz,
/// sem diferenciar maiúsculas. Um symlink vira entrada e não é seguido.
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
    let excluded = excluded.to_vec();
    let base = root.to_path_buf();
    builder.filter_entry(move |entry: &DirEntry| {
        // Um nome fora de UTF-8 não decide aqui: a leitura dele dá o erro tipado.
        let Ok(path) = relative(&base, entry.path()) else {
            return true;
        };
        !paths::through_git(&path) && paths::excluded_by(&path, &excluded).is_none()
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

/// A primeira pasta do caminho `relative` que é um symlink no disco, se houver: escrever no
/// caminho passaria por ela. Uma pasta que não existe é criada de verdade pela escrita.
pub(crate) fn link_in_path(root: &Path, relative: &str) -> Option<String> {
    let parts: Vec<&str> = relative.split('/').collect();
    for end in 1..parts.len() {
        let folder = parts[..end].join("/");
        match fs::symlink_metadata(root.join(&folder)) {
            Ok(metadata) if metadata.file_type().is_symlink() => return Some(folder),
            Ok(_) => {}
            Err(_) => return None,
        }
    }
    None
}

/// Se o disco tem `name` em `dir`; quando ele o tem com outra caixa, renomeia para `name`. Num disco
/// que não diferencia maiúsculas, `dir/name` já leva à entrada, mas ela guarda a grafia de quem a
/// criou. Num disco que diferencia, `dir/name` só existe com a grafia exata, e nada é renomeado.
pub(crate) fn respell(dir: &Path, name: &str) -> io::Result<bool> {
    let wanted = dir.join(name);
    match fs::symlink_metadata(&wanted) {
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    }
    let mut variant = None;
    for entry in fs::read_dir(dir)? {
        let found = entry?.file_name();
        if found == name {
            return Ok(true);
        }
        if found
            .to_str()
            .is_some_and(|found| paths::folded(found) == paths::folded(name))
        {
            variant = Some(found);
        }
    }
    if let Some(variant) = variant {
        fs::rename(dir.join(variant), &wanted)?;
    }
    Ok(true)
}

/// Se os dois caminhos levam à mesma entrada do disco, como num disco que não diferencia
/// maiúsculas dois caminhos que só diferem nelas.
#[cfg(unix)]
pub(crate) fn same_entry(root: &Path, a: &str, b: &str) -> bool {
    use std::os::unix::fs::MetadataExt;
    match (
        fs::symlink_metadata(root.join(a)),
        fs::symlink_metadata(root.join(b)),
    ) {
        (Ok(a), Ok(b)) => (a.dev(), a.ino()) == (b.dev(), b.ino()),
        _ => false,
    }
}

#[cfg(not(unix))]
pub(crate) fn same_entry(_root: &Path, _a: &str, _b: &str) -> bool {
    false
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

/// O conteúdo da entrada: texto UTF-8 de até [`crate::TEXT_LIMIT`] bytes, binário ou o alvo do
/// link.
pub(crate) fn read(root: &Path, entry: &Entry) -> Result<Loaded, SyncError> {
    let path = root.join(&entry.path);
    if entry.link {
        let target = fs::read_link(&path).map_err(|error| disk_error(&path, error))?;
        let target = target
            .to_str()
            .ok_or_else(|| SyncError::NonUtf8Path { path: path.clone() })?
            .to_owned();
        return Ok(Loaded::link(target));
    }
    let bytes = fs::read(&path).map_err(|error| disk_error(&path, error))?;
    Ok(Loaded::file(bytes))
}

/// Se o checkout em `root` aceita escrita: cria na raiz um arquivo temporário, já apagado.
///
/// O erro traz o motivo, como a permissão negada.
pub fn check_writable(root: &Path) -> io::Result<()> {
    tempfile::tempfile_in(root).map(drop)
}

#[cfg(all(test, unix))]
mod tests {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    use super::*;

    // Um nome fora de UTF-8 só existe num disco que o aceita, como os do Linux; o APFS o recusa, e o
    // teste fica no caminho, sem passar pelo disco.
    #[test]
    fn a_path_that_is_not_utf8_is_a_typed_error() {
        let root = Path::new("/checkout");
        let path = root.join("src").join(OsStr::from_bytes(b"\xff.txt"));

        let error = relative(root, &path).unwrap_err();

        assert!(
            matches!(&error, SyncError::NonUtf8Path { path: found } if *found == path),
            "{error:?}"
        );
    }
}
