//! A exportação: os arquivos de uma linha do tempo escritos no disco do checkout.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use tempfile::{Builder, NamedTempFile};

use trama_core::{FileId, FileKind};

use crate::{Content, ContentHash, File, IndexEntry, SyncError, disk, paths};

/// O nome dos temporários, criados ao lado do arquivo de destino.
const TEMPORARY_PREFIX: &str = ".trama-";
const TEMPORARY_SUFFIX: &str = ".tmp";

fn write_error(path: &Path, error: impl ToString) -> SyncError {
    SyncError::Write {
        path: path.to_path_buf(),
        reason: error.to_string(),
    }
}

/// O que a escrita fez no disco, para o índice da montagem.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Exported {
    /// As entradas do índice que entram ou mudam.
    pub upserted: Vec<IndexEntry>,
    /// Os caminhos que saem do índice.
    pub removed: Vec<String>,
    /// Os caminhos que a escrita deixou como estavam, para o próximo sync.
    pub postponed: Vec<Postponed>,
}

/// Um caminho do disco que a escrita deixou como estava, para o próximo sync.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Postponed {
    /// O caminho relativo à raiz do checkout, separado por `/`.
    pub path: String,
    pub reason: PostponeReason,
}

/// Por que a escrita deixou um caminho do disco para o próximo sync.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PostponeReason {
    /// O arquivo mudou no disco depois do último sync e a mudança ainda não entrou na árvore; o
    /// próximo sync a importa.
    #[error("o arquivo mudou no disco depois do último sync")]
    Changed,
    /// O caminho tem algo que o índice não conhece e que a árvore nunca importou, como um arquivo
    /// ignorado pelo `.gitignore` do checkout.
    #[error("o caminho tem um arquivo que a árvore nunca importou")]
    Occupied,
    /// A escrita falhou, pelo motivo dado, como uma pasta sem permissão de escrita.
    #[error("{0}")]
    Failed(String),
    /// Uma pasta do caminho é um symlink no disco, e a escrita não passa por links: o arquivo
    /// iria parar, ou seria apagado, onde o link aponta, talvez fora do checkout.
    #[error("a pasta {folder} do caminho é um symlink no disco")]
    ThroughLink {
        /// A pasta, relativa à raiz do checkout, separada por `/`.
        folder: String,
    },
    /// O caminho fica num caminho que o sync do checkout deixa de fora, como a pasta de um
    /// repositório interno, que tem a própria árvore: escrever ali mudaria o outro checkout.
    #[error("o caminho fica em {within}, que o sync deste checkout deixa de fora")]
    Excluded {
        /// O caminho deixado de fora, relativo à raiz do checkout, separado por `/`.
        within: String,
    },
}

/// Os arquivos da linha do tempo que o disco, pelo índice, ainda não tem como estão nela.
pub fn outdated<'a>(files: &'a [File], index: &[IndexEntry]) -> Vec<&'a File> {
    let indexed: HashMap<&str, &IndexEntry> = index
        .iter()
        .map(|entry| (entry.path.as_str(), entry))
        .collect();
    files
        .iter()
        .filter(|file| {
            !indexed
                .get(file.path.as_str())
                .is_some_and(|entry| entry.reflects(file))
        })
        .collect()
}

/// Escreve no checkout em `root` os arquivos da linha do tempo que o disco ainda não tem como
/// estão nela, apaga os que saíram dela, comparando com o índice da montagem, e devolve o que muda
/// no índice.
///
/// Um arquivo dentro dos caminhos de `excluded`, relativos à raiz, os mesmos que a importação deixa
/// de fora, como a pasta de um repositório interno, não é escrito: fica em
/// [`Exported::postponed`], e a cópia antiga, se ele mudou de caminho, fica onde está.
///
/// Antes de substituir ou apagar um arquivo, confere que o disco ainda tem o que o índice registra,
/// pelo conteúdo. Um arquivo que mudou depois do último sync e ainda não entrou na árvore não é
/// tocado: ele fica em [`Exported::postponed`], o índice deixa de confiar no mtime dele, e o
/// próximo sync o importa. O mesmo vale para um caminho que o índice não tem e onde já há algo, e
/// para o arquivo cuja escrita falhou. Um arquivo que muda de caminho só sai do caminho antigo
/// quando é escrito no novo.
///
/// Cada arquivo é escrito por inteiro num temporário na pasta de destino e só então renomeado
/// para o caminho: quem olha o disco nunca vê um arquivo pela metade. O bit de execução é mantido,
/// e um link vira symlink para o alvo. Uma pasta que fica vazia quando o arquivo sai é apagada.
/// `blobs` traz o conteúdo dos binários a escrever, pelo hash.
pub fn export(
    root: &Path,
    excluded: &[PathBuf],
    files: &[File],
    index: &[IndexEntry],
    blobs: &HashMap<ContentHash, Vec<u8>>,
) -> Result<Exported, SyncError> {
    let mut plan = Plan::new(root, index);
    let wanted: HashSet<&str> = files.iter().map(|file| file.path.as_str()).collect();
    let mut writes = Vec::new();
    for file in outdated(files, index) {
        if let Some(within) = paths::excluded_by(&file.path, excluded) {
            plan.exported.postponed.push(Postponed {
                path: file.path.clone(),
                reason: PostponeReason::Excluded { within },
            });
            plan.held.insert(file.id);
            continue;
        }
        let target = plan.at_path.get(file.path.as_str()).copied();
        let source = plan
            .of_file
            .get(&file.id)
            .copied()
            .filter(|entry| entry.path != file.path);
        // O arquivo no caminho e a cópia antiga só saem do disco se não mudaram desde o sync.
        let changed: Vec<bool> = [target, source]
            .into_iter()
            .flatten()
            .map(|entry| plan.changed(entry))
            .collect();
        let occupied = target.is_none() && plan.occupied(&file.path);
        if changed.contains(&true) || occupied {
            plan.held.insert(file.id);
        } else {
            writes.push((file, target.is_some()));
        }
    }
    let moved: HashSet<FileId> = writes.iter().map(|(file, _)| file.id).collect();
    let mut gone = Vec::new();
    let mut sources = Vec::new();
    for entry in index {
        if wanted.contains(entry.path.as_str())
            || plan.changed(entry)
            || plan.held.contains(&entry.file)
        {
            continue;
        }
        if moved.contains(&entry.file) {
            sources.push(entry);
        } else {
            gone.push(entry);
        }
    }
    for entry in gone {
        plan.remove(entry);
    }
    let mut failed = HashSet::new();
    for (file, overwrite) in writes {
        // Conferido na hora da escrita: um link escrito antes, no mesmo export, também conta.
        if let Some(folder) = disk::link_in_path(root, &file.path) {
            plan.exported.postponed.push(Postponed {
                path: file.path.clone(),
                reason: PostponeReason::ThroughLink { folder },
            });
            failed.insert(file.id);
            continue;
        }
        match write(root, file, blobs, overwrite) {
            Ok(written) => plan.exported.upserted.push(written),
            Err(error @ SyncError::Document(_)) => return Err(error),
            Err(error) => {
                plan.fail(&file.path, error);
                failed.insert(file.id);
            }
        }
    }
    for entry in sources {
        if !failed.contains(&entry.file) {
            plan.remove(entry);
        }
    }
    Ok(plan.exported)
}

/// O índice consultado pela escrita e o que ela já decidiu.
struct Plan<'a> {
    root: &'a Path,
    at_path: HashMap<&'a str, &'a IndexEntry>,
    of_file: HashMap<FileId, &'a IndexEntry>,
    /// Se cada caminho conferido mudou no disco desde o último sync.
    checked: HashMap<&'a str, bool>,
    /// Os arquivos que ficam onde estão no disco até o próximo sync.
    held: HashSet<FileId>,
    exported: Exported,
}

impl<'a> Plan<'a> {
    fn new(root: &'a Path, index: &'a [IndexEntry]) -> Self {
        Plan {
            root,
            at_path: index
                .iter()
                .map(|entry| (entry.path.as_str(), entry))
                .collect(),
            of_file: index.iter().map(|entry| (entry.file, entry)).collect(),
            checked: HashMap::new(),
            held: HashSet::new(),
            exported: Exported::default(),
        }
    }

    /// Se o disco não tem mais o que a entrada registra. Um arquivo que mudou fica para o próximo
    /// sync, que relê o conteúdo dele.
    fn changed(&mut self, entry: &'a IndexEntry) -> bool {
        if let Some(changed) = self.checked.get(entry.path.as_str()) {
            return *changed;
        }
        let changed = differs(self.root, entry);
        self.checked.insert(&entry.path, changed);
        if changed {
            self.exported.postponed.push(Postponed {
                path: entry.path.clone(),
                reason: PostponeReason::Changed,
            });
            self.exported.upserted.push(IndexEntry {
                mtime: None,
                ..entry.clone()
            });
        }
        changed
    }

    /// Se o caminho, que o índice não tem, já tem algo no disco. O que estiver lá fica.
    fn occupied(&mut self, path: &str) -> bool {
        let occupied = !matches!(
            fs::symlink_metadata(self.root.join(path)),
            Err(error) if error.kind() == io::ErrorKind::NotFound
        );
        if occupied {
            self.exported.postponed.push(Postponed {
                path: path.to_owned(),
                reason: PostponeReason::Occupied,
            });
        }
        occupied
    }

    /// Apaga o arquivo da entrada; se não der, ele fica no disco e no índice até o próximo sync.
    /// Uma pasta do caminho que virou symlink também o deixa onde está: apagar passaria pelo link.
    fn remove(&mut self, entry: &IndexEntry) {
        if let Some(folder) = disk::link_in_path(self.root, &entry.path) {
            self.exported.postponed.push(Postponed {
                path: entry.path.clone(),
                reason: PostponeReason::ThroughLink { folder },
            });
            return;
        }
        match remove(self.root, &entry.path) {
            Ok(()) => self.exported.removed.push(entry.path.clone()),
            Err(error) => self.fail(&entry.path, error),
        }
    }

    fn fail(&mut self, path: &str, error: SyncError) {
        self.exported.postponed.push(Postponed {
            path: path.to_owned(),
            reason: PostponeReason::Failed(error.to_string()),
        });
    }
}

/// Se o disco tem, no caminho da entrada, outra coisa que não o que ela registra. Confere o
/// conteúdo mesmo com tamanho e mtime iguais, que não provam que o arquivo continua o mesmo.
fn differs(root: &Path, entry: &IndexEntry) -> bool {
    let Ok(found) = disk::stat(root, &entry.path) else {
        return true;
    };
    if found.link != (entry.kind == FileKind::Link)
        || found.executable != entry.executable
        || found.size != entry.size
    {
        return true;
    }
    disk::read(root, &found).map_or(true, |read| {
        read.hash != entry.hash || read.content.kind() != entry.kind
    })
}

/// Apaga o arquivo e as pastas acima dele que ficam vazias, até a raiz.
fn remove(root: &Path, relative: &str) -> Result<(), SyncError> {
    let path = root.join(relative);
    match fs::remove_file(&path) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(write_error(&path, error)),
    }
    for dir in path.ancestors().skip(1) {
        if dir == root || fs::remove_dir(dir).is_err() {
            break;
        }
    }
    Ok(())
}

/// Escreve um arquivo de forma atômica e devolve como ele ficou no disco. Sem `overwrite`, um
/// caminho ocupado é um erro. Só um blob que falta é [`SyncError::Document`]; o resto é do disco.
fn write(
    root: &Path,
    file: &File,
    blobs: &HashMap<ContentHash, Vec<u8>>,
    overwrite: bool,
) -> Result<IndexEntry, SyncError> {
    let path = root.join(&file.path);
    let dir = path.parent().unwrap_or(root);
    fs::create_dir_all(dir).map_err(|error| write_error(dir, error))?;
    let temporary = match &file.content {
        Content::Text(text) => regular(dir, text.as_bytes(), file.executable).map(Temporary::File),
        Content::Binary(hash) => {
            let bytes = blobs.get(hash).ok_or_else(|| {
                SyncError::Document(format!("o blob {hash} de {} não está guardado", file.path))
            })?;
            regular(dir, bytes, file.executable).map(Temporary::File)
        }
        Content::Link(target) => link(dir, target).map(Temporary::Link),
    };
    let temporary = temporary.map_err(|error| write_error(&path, error))?;
    temporary
        .persist(&path, overwrite)
        .map_err(|error| write_error(&path, error))?;
    let entry = disk::stat(root, &file.path)?;
    Ok(IndexEntry::of(
        file.id,
        entry,
        file.content.kind(),
        file.content.hash(),
    ))
}

/// Um temporário pronto para virar o arquivo: um arquivo comum ou um symlink.
enum Temporary {
    File(NamedTempFile),
    Link(NamedTempFile<()>),
}

impl Temporary {
    /// Renomeia o temporário para o caminho; sem `overwrite`, não substitui o que esteja lá. Se
    /// falhar, o temporário é apagado.
    fn persist(self, path: &Path, overwrite: bool) -> io::Result<()> {
        match (self, overwrite) {
            (Temporary::File(file), true) => file.persist(path).map(drop).map_err(|e| e.error),
            (Temporary::File(file), false) => {
                file.persist_noclobber(path).map(drop).map_err(|e| e.error)
            }
            (Temporary::Link(link), true) => link.persist(path).map_err(|e| e.error),
            (Temporary::Link(link), false) => link.persist_noclobber(path).map_err(|e| e.error),
        }
    }
}

fn temporary() -> Builder<'static, 'static> {
    let mut builder = Builder::new();
    builder.prefix(TEMPORARY_PREFIX).suffix(TEMPORARY_SUFFIX);
    builder
}

/// Um temporário em `dir` com os bytes, com ou sem o bit de execução.
fn regular(dir: &Path, bytes: &[u8], executable: bool) -> io::Result<NamedTempFile> {
    let mut builder = temporary();
    set_mode(&mut builder, executable);
    let mut file = builder.tempfile_in(dir)?;
    file.write_all(bytes)?;
    Ok(file)
}

/// Como num arquivo criado à mão, a umask da pessoa decide o resto do modo.
#[cfg(unix)]
fn set_mode(builder: &mut Builder<'_, '_>, executable: bool) {
    use std::os::unix::fs::PermissionsExt;
    let mode = if executable { 0o777 } else { 0o666 };
    builder.permissions(fs::Permissions::from_mode(mode));
}

#[cfg(not(unix))]
fn set_mode(_builder: &mut Builder<'_, '_>, _executable: bool) {}

/// Um symlink temporário em `dir`, apontando para `target`.
fn link(dir: &Path, target: &str) -> io::Result<NamedTempFile<()>> {
    temporary().make_in(dir, |path| symlink(target, path))
}

#[cfg(unix)]
fn symlink(target: &str, path: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(target, path)
}

#[cfg(not(unix))]
fn symlink(_target: &str, _path: &Path) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "links só são escritos em sistemas unix",
    ))
}
