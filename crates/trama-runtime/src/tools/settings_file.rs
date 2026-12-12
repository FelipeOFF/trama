//! A gravação de um arquivo de settings pela tool `trama_settings` (H45).
//!
//! A gravação é atômica: o conteúdo novo vai inteiro para um arquivo temporário na pasta do
//! arquivo, que um `rename` põe no lugar. Ela também não perde a escrita de outro processo: o
//! arquivo é lido e mudado sem trava, e só é gravado se ainda tem os bytes lidos; se mudou, a
//! mudança é refeita sobre o arquivo relido. Uma trava na pasta do arquivo põe a comparação e o
//! `rename` de dois processos do Trama um depois do outro. Um editor que não usa a trava só perde
//! a escrita se ela cair entre a comparação e o `rename`.
//!
//! Um arquivo de settings que é symlink continua symlink: a gravação vai ao arquivo que ele
//! aponta.

use std::fs::{self, File, Permissions};
use std::future::Future;
use std::io::{self, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use rustix::fs::{FlockOperation, flock};
use serde_json::{Map, Value};

use crate::regular_file;
use crate::settings;

/// Quantas vezes a mudança é refeita sobre o arquivo relido antes de desistir.
const ATTEMPTS: usize = 5;

/// As permissões de um arquivo de settings novo.
const NEW_FILE_MODE: u32 = 0o644;

/// O arquivo como foi lido.
#[derive(Debug, Clone)]
pub struct Snapshot {
    /// O arquivo que a gravação troca: o caminho pedido, ou o arquivo que o symlink dele aponta.
    path: PathBuf,
    /// Os bytes lidos; `None` quando o arquivo não existia.
    bytes: Option<Vec<u8>>,
    /// As settings do arquivo.
    pub values: Map<String, Value>,
}

/// Lê o arquivo de settings; um arquivo que não existe não tem nenhuma chave.
pub fn read(path: &Path) -> Result<Snapshot, String> {
    let path = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let bytes = match regular_file::read(&path) {
        Ok(bytes) => Some(bytes),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => {
            return Err(format!(
                "The settings file {} cannot be read: {error}",
                path.display()
            ));
        }
    };
    let values = match &bytes {
        Some(bytes) => settings::parse(&path, bytes).map_err(|error| error.to_string())?,
        None => Map::new(),
    };
    Ok(Snapshot {
        path,
        bytes,
        values,
    })
}

/// Applies a synchronous edit to the latest settings using the same writer as the settings tool.
pub fn edit(
    path: &Path,
    change: impl Fn(&mut Map<String, Value>),
) -> Result<Map<String, Value>, String> {
    for _ in 0..ATTEMPTS {
        let snapshot = read(path)?;
        let mut values = snapshot.values.clone();
        change(&mut values);
        if values == snapshot.values || replace(&snapshot, &values)? {
            return Ok(values);
        }
    }
    Err(format!(
        "The settings file {} kept changing while it was being saved.",
        path.display()
    ))
}

/// Applies the credential changes before and after a settings edit under the writer's lock.
/// Requests can still read the previous or new settings while the credential is absent.
pub fn edit_with_credentials(
    path: &Path,
    mut prepare: impl FnMut(&mut Map<String, Value>) -> Result<(), String>,
    finish: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    let path = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let dir = path.parent().ok_or("The settings file has no folder.")?;
    let lock = lock_directory(dir).map_err(|error| error.to_string())?;
    for _ in 0..ATTEMPTS {
        let snapshot = read(&path)?;
        let mut values = snapshot.values.clone();
        prepare(&mut values)?;
        if current_bytes(&snapshot.path).map_err(|error| error.to_string())? != snapshot.bytes {
            continue;
        }
        if values != snapshot.values {
            write_temporary(dir, &snapshot, &values).map_err(|error| error.to_string())?;
        }
        let result = finish();
        drop(lock);
        return result;
    }
    Err(format!(
        "The settings file {} kept changing while it was being saved.",
        path.display()
    ))
}

/// Muda o arquivo: `change` recebe as settings lidas e devolve as novas, ou o motivo da recusa,
/// e o arquivo só é gravado se ainda tem o que foi lido. Se outro processo o gravou no meio, ele
/// é relido e `change` roda de novo. Devolve as settings gravadas.
pub async fn update<F, Fut>(path: PathBuf, mut change: F) -> Result<Map<String, Value>, String>
where
    F: FnMut(Map<String, Value>) -> Fut,
    Fut: Future<Output = Result<Map<String, Value>, String>>,
{
    for _ in 0..ATTEMPTS {
        let snapshot = blocking({
            let path = path.clone();
            move || read(&path)
        })
        .await?;
        let values = change(snapshot.values.clone()).await?;
        if values == snapshot.values {
            return Ok(values);
        }
        let written = blocking(move || {
            replace(&snapshot, &values).map(|replaced| replaced.then_some(values))
        })
        .await?;
        if let Some(values) = written {
            return Ok(values);
        }
    }
    Err(format!(
        "The settings file {} kept changing while the tool wrote it, and nothing was written; \
         try again.",
        path.display()
    ))
}

/// Roda `work`, que lê ou grava o disco, numa thread de bloqueio.
pub async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|_| "The settings tool stopped before finishing.".to_owned())?
}

/// Grava `values` no arquivo se ele ainda tem os bytes lidos; `false` quando ele mudou.
fn replace(snapshot: &Snapshot, values: &Map<String, Value>) -> Result<bool, String> {
    write(snapshot, values).map_err(|error| {
        format!(
            "The settings file {} cannot be written: {error}",
            snapshot.path.display()
        )
    })
}

fn write(snapshot: &Snapshot, values: &Map<String, Value>) -> io::Result<bool> {
    let dir = snapshot
        .path
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "the file has no folder"))?;
    let _lock = lock_directory(dir)?;
    if current_bytes(&snapshot.path)? != snapshot.bytes {
        return Ok(false);
    }
    write_temporary(dir, snapshot, values)?;
    Ok(true)
}

fn lock_directory(dir: &Path) -> io::Result<File> {
    fs::create_dir_all(dir)?;
    let lock = File::open(dir)?;
    flock(&lock, FlockOperation::LockExclusive)?;
    Ok(lock)
}

/// Os bytes do arquivo como ele está agora; `None` quando ele não existe.
fn current_bytes(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match regular_file::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Grava `values` inteiro num arquivo temporário na pasta do arquivo, com as permissões do
/// arquivo antigo (ou as de um arquivo novo), e o `rename` o põe no lugar do arquivo.
fn write_temporary(dir: &Path, snapshot: &Snapshot, values: &Map<String, Value>) -> io::Result<()> {
    let mut text = serde_json::to_string_pretty(values)?;
    text.push('\n');
    let mut temporary = tempfile::Builder::new()
        .prefix(".settings.")
        .suffix(".tmp")
        .tempfile_in(dir)?;
    temporary.write_all(text.as_bytes())?;
    let permissions = match fs::metadata(&snapshot.path) {
        Ok(metadata) => metadata.permissions(),
        Err(_) => Permissions::from_mode(NEW_FILE_MODE),
    };
    temporary.as_file().set_permissions(permissions)?;
    temporary.as_file().sync_all()?;
    temporary
        .persist(&snapshot.path)
        .map_err(|error| error.error)?;
    Ok(())
}

#[cfg(test)]
#[path = "settings_file_tests.rs"]
mod tests;
