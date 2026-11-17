//! A exportação: os arquivos de uma linha do tempo escritos no disco do checkout.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{self, Write as _};
use std::path::Path;

use tempfile::{Builder, NamedTempFile};

use crate::{Content, ContentHash, File, IndexEntry, SyncError, disk};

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
/// Cada arquivo é escrito por inteiro num temporário na pasta de destino e só então renomeado
/// para o caminho: quem olha o disco nunca vê um arquivo pela metade. O bit de execução é mantido,
/// e um link vira symlink para o alvo. Uma pasta que fica vazia quando o arquivo sai é apagada.
/// `blobs` traz o conteúdo dos binários a escrever, pelo hash.
pub fn export(
    root: &Path,
    files: &[File],
    index: &[IndexEntry],
    blobs: &HashMap<ContentHash, Vec<u8>>,
) -> Result<Exported, SyncError> {
    let wanted: HashSet<&str> = files.iter().map(|file| file.path.as_str()).collect();
    let indexed: HashSet<&str> = index.iter().map(|entry| entry.path.as_str()).collect();
    let mut exported = Exported::default();
    for entry in index {
        if !wanted.contains(entry.path.as_str()) {
            remove(root, &entry.path)?;
            exported.removed.push(entry.path.clone());
        }
    }
    for file in outdated(files, index) {
        let overwrite = indexed.contains(file.path.as_str());
        exported.upserted.push(write(root, file, blobs, overwrite)?);
    }
    Ok(exported)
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
/// caminho ocupado é um erro.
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
