//! A leitura do disco: o walk que segue o `.gitignore` e o conteúdo de cada entrada.

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use ignore::gitignore::Gitignore;
use ignore::{DirEntry, WalkBuilder};

use crate::content::Loaded;
use crate::{SyncError, paths};

/// Quanto antes do walk um mtime ainda não prova que o arquivo parou de mudar. Cobre os relógios
/// de disco grossos, de até 2 s, em que uma edição logo depois do sync fica com o mesmo mtime.
const UNSETTLED: Duration = Duration::from_secs(2);

/// Uma entrada do disco: um arquivo comum ou um symlink, com o que o índice compara.
#[derive(Debug, Clone)]
pub struct Entry {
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

pub fn disk_error(path: &Path, error: impl ToString) -> SyncError {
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
pub fn walk(root: &Path, excluded: &[PathBuf]) -> Result<Vec<Entry>, SyncError> {
    let mut builder = WalkBuilder::new(root);
    builder
        .standard_filters(false)
        .hidden(false)
        .parents(false)
        .follow_links(false)
        .sort_by_file_name(std::cmp::Ord::cmp);
    let excluded = excluded.to_vec();
    let base = root.to_path_buf();
    let ignores = Ignores::new(root);
    builder.filter_entry(move |entry: &DirEntry| {
        // Um nome fora de UTF-8 não decide aqui: a leitura dele dá o erro tipado.
        let Ok(path) = relative(&base, entry.path()) else {
            return true;
        };
        let is_dir = entry.file_type().is_some_and(|kind| kind.is_dir());
        !paths::through_git(&path)
            && paths::excluded_by(&path, &excluded).is_none()
            && !ignores.ignored(entry.path(), is_dir)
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

/// The rules of the checkout's `.gitignore` files, read once per folder, as the walk of the
/// `ignore` crate reads them: the rule of the deepest file that matches decides. Only a regular
/// file is read: a FIFO or a device named `.gitignore` would hold the walk open.
struct Ignores {
    root: PathBuf,
    folders: Mutex<HashMap<PathBuf, Arc<Gitignore>>>,
}

impl Ignores {
    fn new(root: &Path) -> Self {
        Self {
            root: root.to_path_buf(),
            folders: Mutex::new(HashMap::new()),
        }
    }

    /// Whether the `.gitignore` files of the folders from the root to the entry's ignore it.
    fn ignored(&self, path: &Path, is_dir: bool) -> bool {
        let Some(parent) = path.parent() else {
            return false;
        };
        let Ok(inside) = parent.strip_prefix(&self.root) else {
            return false;
        };
        let mut folders = vec![self.root.clone()];
        for part in inside.components() {
            let next = folders[folders.len() - 1].join(part);
            folders.push(next);
        }
        for folder in folders.iter().rev() {
            let rules = self.rules(folder);
            let matched = rules.matched(path, is_dir);
            if matched.is_ignore() {
                return true;
            }
            if matched.is_whitelist() {
                return false;
            }
        }
        false
    }

    fn rules(&self, folder: &Path) -> Arc<Gitignore> {
        let mut folders = self.folders.lock().unwrap_or_else(PoisonError::into_inner);
        Arc::clone(
            folders
                .entry(folder.to_path_buf())
                .or_insert_with(|| Arc::new(gitignore(folder))),
        )
    }
}

/// The rules of the folder's `.gitignore`; none when it is not a regular file. A line that is not
/// a valid rule is left out, and the others stay.
fn gitignore(folder: &Path) -> Gitignore {
    let path = folder.join(".gitignore");
    if !fs::metadata(&path).is_ok_and(|metadata| metadata.is_file()) {
        return Gitignore::empty();
    }
    Gitignore::new(&path).0
}

/// A entrada no caminho `relative`, como o walk a veria agora.
pub fn stat(root: &Path, relative: &str) -> Result<Entry, SyncError> {
    entry(root, &root.join(relative), settled_before())
}

/// A primeira pasta do caminho `relative` que é um symlink no disco, se houver: escrever no
/// caminho passaria por ela. Uma pasta que não existe é criada de verdade pela escrita.
pub fn link_in_path(root: &Path, relative: &str) -> Option<String> {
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
pub fn respell(dir: &Path, name: &str) -> io::Result<bool> {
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
pub fn same_entry(root: &Path, a: &str, b: &str) -> bool {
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
pub fn read(root: &Path, entry: &Entry) -> Result<Loaded, SyncError> {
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
#[path = "disk_tests.rs"]
mod tests;
