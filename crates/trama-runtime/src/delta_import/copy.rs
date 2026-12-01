//! A cópia dos dados do Delta numa pasta temporária (L132): os arquivos da raiz e a pasta da
//! conta de `current-user`, sem o `acp/` e sem as worktrees.
//!
//! Cada arquivo sai pelo `std::fs::copy`, que no macOS clona o arquivo (`fclonefileat`, o clone do
//! APFS, como o `cp -c`) e, num volume sem clone, copia os bytes (`fcopyfile`). O original só é
//! aberto para leitura.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use tempfile::TempDir;

use super::DeltaImportError;
use super::processes;

/// Os arquivos da raiz que vão para a cópia; só o `current-user` é obrigatório.
pub const ROOT_FILES: [&str; 4] = [
    CURRENT_USER,
    "system_id",
    "settings.json",
    "installation_record.json",
];
/// Os arquivos da pasta da conta que vão para a cópia; só o `data.sqlite` é obrigatório.
pub const ACCOUNT_FILES: [&str; 4] = [
    DATABASE,
    "data.sqlite-wal",
    "data.sqlite-shm",
    "settings.json",
];
/// O arquivo da raiz que diz a pasta da conta.
const CURRENT_USER: &str = "current-user";
/// O banco da conta.
const DATABASE: &str = "data.sqlite";
/// O prefixo da pasta temporária.
const PREFIX: &str = "trama-delta-import-";
/// A pasta da cópia dentro da temporária.
const COPY_DIR: &str = "delta";
/// A pasta das saídas do CLI dentro da temporária, fora da cópia.
const OUTPUT_DIR: &str = "out";

/// A cópia dos dados do Delta. Ao sair de escopo, inclusive num erro, ela para os apps do Delta
/// que o CLI subiu sobre a cópia e apaga a pasta temporária.
#[derive(Debug)]
pub struct StagedCopy {
    /// A pasta temporária, apagada no drop dela.
    _temp: TempDir,
    root: PathBuf,
    account: String,
}

impl StagedCopy {
    /// Copia os dados de `real_root` numa pasta temporária do sistema.
    pub fn create(real_root: &Path) -> Result<Self, DeltaImportError> {
        Self::create_in(real_root, &std::env::temp_dir())
    }

    /// Copia os dados de `real_root` numa pasta temporária dentro de `parent`.
    pub fn create_in(real_root: &Path, parent: &Path) -> Result<Self, DeltaImportError> {
        let account = current_user(real_root)?;
        let dir = tempfile::Builder::new()
            .prefix(PREFIX)
            .tempdir_in(parent)
            .map_err(|source| copy_error(parent, source))?;
        // O caminho resolvido é o que os processos do Delta veem no `--database-dir`.
        let base = dir
            .path()
            .canonicalize()
            .map_err(|source| copy_error(dir.path(), source))?;
        let root = base.join(COPY_DIR);
        let staged = Self {
            _temp: dir,
            root,
            account,
        };
        staged.fill(real_root)?;
        Ok(staged)
    }

    /// A raiz da cópia, o `--database-dir` do CLI do Delta.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// A pasta da conta dentro da cópia.
    pub fn account_dir(&self) -> PathBuf {
        self.root.join(&self.account)
    }

    /// A pasta das saídas do CLI, fora da cópia.
    pub fn output_dir(&self) -> PathBuf {
        self.root.with_file_name(OUTPUT_DIR)
    }

    fn fill(&self, real_root: &Path) -> Result<(), DeltaImportError> {
        let account = self.account_dir();
        for dir in [&account, &self.output_dir()] {
            fs::create_dir_all(dir).map_err(|source| copy_error(dir, source))?;
        }
        copy_files(real_root, &self.root, &ROOT_FILES)?;
        let real_account = real_root.join(&self.account);
        if !real_account.join(DATABASE).is_file() {
            return Err(DeltaImportError::Account {
                path: real_account.join(DATABASE),
            });
        }
        copy_files(&real_account, &account, &ACCOUNT_FILES)
    }
}

impl Drop for StagedCopy {
    fn drop(&mut self) {
        // A pasta sai depois, no drop do `TempDir`, quando nenhum app a usa mais.
        processes::stop_serving(&self.root);
    }
}

/// A pasta da conta, lida do `current-user` da raiz: um nome simples, sem `/`.
fn current_user(real_root: &Path) -> Result<String, DeltaImportError> {
    let file = real_root.join(CURRENT_USER);
    let text = fs::read_to_string(&file).map_err(|source| DeltaImportError::DataDir {
        path: file.clone(),
        source,
    })?;
    let account = text.trim();
    let simple =
        !account.is_empty() && account != "." && account != ".." && !account.contains(['/', '\0']);
    if simple && real_root.join(account).is_dir() {
        Ok(account.to_owned())
    } else {
        Err(DeltaImportError::Account { path: file })
    }
}

/// Copia os arquivos `names` de `from` para `to`; um que falta fica de fora.
fn copy_files(from: &Path, to: &Path, names: &[&str]) -> Result<(), DeltaImportError> {
    for name in names {
        let source = from.join(name);
        match fs::copy(&source, to.join(name)) {
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(copy_error(&source, error)),
        }
    }
    Ok(())
}

fn copy_error(path: &Path, source: io::Error) -> DeltaImportError {
    DeltaImportError::Copy {
        path: path.to_path_buf(),
        source,
    }
}
