//! A exportação: os arquivos de uma linha do tempo escritos no disco do checkout.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use tempfile::{Builder, NamedTempFile};

use trama_core::FileId;

use crate::{Content, ContentHash, File, IndexEntry, SyncError, disk, paths};

/// O nome dos temporários, criados ao lado do arquivo de destino.
const TEMPORARY_PREFIX: &str = ".trama-";
const TEMPORARY_SUFFIX: &str = ".tmp";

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
/// quando é escrito no novo. Um caminho que só difere em maiúsculas do de um arquivo do índice que
/// sai dele é escrito depois que esse arquivo sai: num disco que não diferencia maiúsculas, os dois
/// são o mesmo caminho. Pelo mesmo motivo, o arquivo que só muda a caixa do próprio caminho é
/// renomeado no lugar, e cada escrita faz o disco grafar as pastas do caminho como a linha do
/// tempo, para o próximo sync não ler a grafia antiga como uma renomeação.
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
    let (writes, after_vacated) = plan.schedule(excluded, files, index);
    let late: HashSet<FileId> = after_vacated.iter().map(|file| file.id).collect();
    let moved: HashSet<FileId> = writes
        .iter()
        .map(|(file, _)| file.id)
        .chain(late.iter().copied())
        .collect();
    let mut gone = Vec::new();
    let mut sources = Vec::new();
    for entry in index {
        if wanted.contains(entry.path.as_str())
            || plan.postpone_if_changed(entry)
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
        if !plan.write(file, blobs, overwrite)? {
            failed.insert(file.id);
        }
    }
    let (sources_late, sources): (Vec<_>, Vec<_>) = sources
        .into_iter()
        .partition(|entry| late.contains(&entry.file));
    for entry in sources {
        if !failed.contains(&entry.file) {
            plan.remove(entry);
        }
    }
    // Os arquivos que saíam já saíram do disco: o caminho que só diferia em maiúsculas do de um
    // deles está livre, a não ser que ele tenha ficado, por ter mudado, ou que haja outra coisa lá.
    // O arquivo que só muda a caixa do próprio caminho, num disco que leva os dois ao mesmo lugar,
    // já está lá: o caminho antigo só sai do índice.
    plan.write_late(after_vacated, sources_late, blobs, &mut failed)?;
    Ok(plan.exported)
}

/// O índice consultado pela escrita e o que ela já decidiu.
struct Plan<'a> {
    root: &'a Path,
    at_path: HashMap<&'a str, &'a IndexEntry>,
    of_file: HashMap<FileId, &'a IndexEntry>,
    /// Os caminhos do índice sem diferenciar maiúsculas.
    folded: HashSet<String>,
    /// Os caminhos que o disco já grafa como a linha do tempo, conferidos nesta escrita.
    spelled: HashSet<String>,
    /// Se cada caminho conferido mudou no disco desde o último sync.
    checked: HashMap<&'a str, bool>,
    /// Os arquivos que ficam onde estão no disco até o próximo sync.
    held: HashSet<FileId>,
    exported: Exported,
}

impl<'a> Plan<'a> {
    fn write_late(
        &mut self,
        after_vacated: Vec<&File>,
        sources_late: Vec<&IndexEntry>,
        blobs: &HashMap<ContentHash, Vec<u8>>,
        failed: &mut HashSet<FileId>,
    ) -> Result<(), SyncError> {
        let mut in_place = HashSet::new();
        for file in after_vacated {
            let written = match self.respell_in_place(file, blobs)? {
                Some(written) => {
                    in_place.insert(file.id);
                    written
                }
                None => !self.postpone_if_occupied(&file.path) && self.write(file, blobs, false)?,
            };
            if !written {
                failed.insert(file.id);
            }
        }
        for entry in sources_late {
            if failed.contains(&entry.file) {
                continue;
            }
            if in_place.contains(&entry.file) {
                self.exported.removed.push(entry.path.clone());
            } else {
                self.remove(entry);
            }
        }
        Ok(())
    }

    fn schedule<'b>(
        &mut self,
        excluded: &[PathBuf],
        files: &'b [File],
        index: &[IndexEntry],
    ) -> (Vec<(&'b File, bool)>, Vec<&'b File>) {
        let mut writes = Vec::new();
        let mut after_vacated = Vec::new();
        for file in outdated(files, index) {
            if let Some(within) = paths::excluded_by(&file.path, excluded) {
                self.exported.postponed.push(Postponed {
                    path: file.path.clone(),
                    reason: PostponeReason::Excluded { within },
                });
                self.held.insert(file.id);
                continue;
            }
            let target = self.at_path.get(file.path.as_str()).copied();
            let source = self
                .of_file
                .get(&file.id)
                .copied()
                .filter(|entry| entry.path != file.path);
            // O arquivo no caminho e a cópia antiga só saem do disco se não mudaram desde o sync.
            let changed: Vec<bool> = [target, source]
                .into_iter()
                .flatten()
                .map(|entry| self.postpone_if_changed(entry))
                .collect();
            let vacated = target.is_none() && self.case_variant_indexed(&file.path);
            let occupied = target.is_none() && !vacated && self.postpone_if_occupied(&file.path);
            if changed.contains(&true) || occupied {
                self.held.insert(file.id);
            } else if vacated {
                after_vacated.push(file);
            } else {
                writes.push((file, target.is_some()));
            }
        }
        (writes, after_vacated)
    }

    fn new(root: &'a Path, index: &'a [IndexEntry]) -> Self {
        Plan {
            root,
            at_path: index
                .iter()
                .map(|entry| (entry.path.as_str(), entry))
                .collect(),
            of_file: index.iter().map(|entry| (entry.file, entry)).collect(),
            folded: index
                .iter()
                .map(|entry| paths::folded(&entry.path))
                .collect(),
            spelled: HashSet::new(),
            checked: HashMap::new(),
            held: HashSet::new(),
            exported: Exported::default(),
        }
    }

    /// Se o disco não tem mais o que a entrada registra; um arquivo que mudou fica em
    /// [`Exported::postponed`] para o próximo sync, que relê o conteúdo dele.
    fn postpone_if_changed(&mut self, entry: &'a IndexEntry) -> bool {
        if let Some(changed) = self.checked.get(entry.path.as_str()) {
            return *changed;
        }
        let changed = entry.changed_on_disk(self.root);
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

    /// Se o índice tem um caminho que só difere de `path`, que ele não tem, em maiúsculas: o de um
    /// arquivo que sai dali, já que a linha do tempo nunca tem os dois.
    fn case_variant_indexed(&self, path: &str) -> bool {
        self.folded.contains(&paths::folded(path))
    }

    /// Escreve o arquivo, se nenhuma pasta do caminho é um symlink, e devolve se escreveu; o que
    /// não foi escrito fica em [`Exported::postponed`]. Antes, as pastas que o disco já tem com
    /// outra caixa passam a ter a do caminho.
    fn write(
        &mut self,
        file: &File,
        blobs: &HashMap<ContentHash, Vec<u8>>,
        overwrite: bool,
    ) -> Result<bool, SyncError> {
        if !self.respell(file, false) {
            return Ok(false);
        }
        match write(self.root, file, blobs, overwrite) {
            Ok(written) => {
                self.exported.upserted.push(written);
                Ok(true)
            }
            Err(error @ SyncError::Document(_)) => Err(error),
            Err(error) => {
                self.fail(&file.path, error);
                Ok(false)
            }
        }
    }

    /// Faz o disco grafar as pastas do caminho do arquivo, e com `name` também o nome, como o
    /// caminho, onde o disco já as tem com outra caixa: num disco que não diferencia maiúsculas, a
    /// pasta fica com a grafia de quem a criou. Devolve se o caminho pode ser escrito; um caminho
    /// que passa por um symlink, ou cuja grafia não pôde mudar, fica em [`Exported::postponed`].
    fn respell(&mut self, file: &File, name: bool) -> bool {
        // Conferido na hora da escrita: um link escrito antes, no mesmo export, também conta.
        if let Some(folder) = disk::link_in_path(self.root, &file.path) {
            self.exported.postponed.push(Postponed {
                path: file.path.clone(),
                reason: PostponeReason::ThroughLink { folder },
            });
            return false;
        }
        let parts: Vec<&str> = file.path.split('/').collect();
        let count = parts.len() - usize::from(!name);
        let mut prefix = String::new();
        for part in &parts[..count] {
            let dir = self.root.join(&prefix);
            if !prefix.is_empty() {
                prefix.push('/');
            }
            prefix.push_str(part);
            if self.spelled.contains(&prefix) {
                continue;
            }
            match disk::respell(&dir, part) {
                Ok(true) => {
                    self.spelled.insert(prefix.clone());
                }
                // O resto do caminho a escrita cria, com a grafia dele.
                Ok(false) => break,
                Err(error) => {
                    self.fail(&file.path, SyncError::write(&dir.join(part), error));
                    return false;
                }
            }
        }
        true
    }

    /// O arquivo que só muda a caixa do próprio caminho, num disco que leva o caminho antigo e o
    /// novo à mesma entrada: o disco passa a grafar o caminho novo, e o conteúdo só é escrito se
    /// mudou. Devolve se o arquivo ficou no caminho novo, ou `None` se o disco tem os dois caminhos
    /// separados, e a escrita segue como numa mudança de caminho qualquer.
    fn respell_in_place(
        &mut self,
        file: &File,
        blobs: &HashMap<ContentHash, Vec<u8>>,
    ) -> Result<Option<bool>, SyncError> {
        let Some(source) = self.of_file.get(&file.id).copied() else {
            return Ok(None);
        };
        if paths::folded(&source.path) != paths::folded(&file.path)
            || !disk::same_entry(self.root, &source.path, &file.path)
        {
            return Ok(None);
        }
        if !self.respell(file, true) {
            return Ok(Some(false));
        }
        let unchanged = source.kind == file.content.kind()
            && source.hash == file.content.hash()
            && source.executable == file.executable;
        if !unchanged {
            return self.write(file, blobs, true).map(Some);
        }
        match disk::stat(self.root, &file.path) {
            Ok(entry) => {
                let entry = IndexEntry::of(file.id, entry, source.kind, source.hash);
                self.exported.upserted.push(entry);
                Ok(Some(true))
            }
            Err(error) => {
                self.fail(&file.path, error);
                Ok(Some(false))
            }
        }
    }

    /// Se o caminho, que o índice não tem, já tem algo no disco; o que estiver lá fica, e o caminho
    /// entra em [`Exported::postponed`].
    fn postpone_if_occupied(&mut self, path: &str) -> bool {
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

/// Apaga o arquivo e as pastas acima dele que ficam vazias, até a raiz.
fn remove(root: &Path, relative: &str) -> Result<(), SyncError> {
    let path = root.join(relative);
    match fs::remove_file(&path) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(SyncError::write(&path, error)),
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
    fs::create_dir_all(dir).map_err(|error| SyncError::write(dir, error))?;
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
    let temporary = temporary.map_err(|error| SyncError::write(&path, error))?;
    temporary
        .persist(&path, overwrite)
        .map_err(|error| SyncError::write(&path, error))?;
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
            (Self::File(file), true) => file.persist(path).map(drop).map_err(|e| e.error),
            (Self::File(file), false) => {
                file.persist_noclobber(path).map(drop).map_err(|e| e.error)
            }
            (Self::Link(link), true) => link.persist(path).map_err(|e| e.error),
            (Self::Link(link), false) => link.persist_noclobber(path).map_err(|e| e.error),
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
