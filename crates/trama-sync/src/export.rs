//! A exportação: os arquivos de uma linha do tempo escritos no disco do checkout.

use std::collections::HashMap;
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

/// Escreve os arquivos da linha do tempo no checkout em `root`, onde nenhum deles existe ainda,
/// e devolve o índice do que ficou no disco.
///
/// Cada arquivo é escrito por inteiro num temporário na pasta de destino e só então renomeado
/// para o caminho: quem olha o disco nunca vê um arquivo pela metade. O rename não substitui o
/// que já esteja no caminho; um caminho ocupado é um erro. O bit de execução é mantido, e um link
/// vira symlink para o alvo. `blobs` traz o conteúdo dos binários, pelo hash.
pub fn export(
    root: &Path,
    files: &[File],
    blobs: &HashMap<ContentHash, Vec<u8>>,
) -> Result<Vec<IndexEntry>, SyncError> {
    files.iter().map(|file| write(root, file, blobs)).collect()
}

/// Escreve um arquivo de forma atômica e devolve como ele ficou no disco.
fn write(
    root: &Path,
    file: &File,
    blobs: &HashMap<ContentHash, Vec<u8>>,
) -> Result<IndexEntry, SyncError> {
    let path = root.join(&file.path);
    let dir = path.parent().unwrap_or(root);
    fs::create_dir_all(dir).map_err(|error| write_error(dir, error))?;
    let hash = match &file.content {
        Content::Text(text) => {
            persist(regular(dir, text.as_bytes(), file.executable), &path)?;
            ContentHash::of(text.as_bytes())
        }
        Content::Binary(hash) => {
            let bytes = blobs.get(hash).ok_or_else(|| {
                SyncError::Document(format!("o blob {hash} de {} não está guardado", file.path))
            })?;
            persist(regular(dir, bytes, file.executable), &path)?;
            *hash
        }
        Content::Link(target) => {
            persist(link(dir, target), &path)?;
            ContentHash::of(target.as_bytes())
        }
    };
    let entry = disk::stat(root, &file.path)?;
    Ok(IndexEntry::of(file.id, entry, file.content.kind(), hash))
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

/// Renomeia o temporário para o caminho, sem substituir o que esteja lá. Se falhar, o
/// temporário é apagado.
fn persist<F>(temporary: io::Result<NamedTempFile<F>>, path: &Path) -> Result<(), SyncError> {
    temporary
        .map_err(|error| write_error(path, error))?
        .persist_noclobber(path)
        .map(drop)
        .map_err(|error| write_error(path, error.error))
}
