//! A cópia dos dados do Delta numa pasta temporária (L132): os arquivos da raiz e a pasta da
//! conta de `current-user`, sem o `acp/` e sem as worktrees.
//!
//! Cada arquivo sai pelo `std::fs::copy`, que no macOS clona o arquivo (`fclonefileat`, o clone do
//! APFS, como o `cp -c`) e, num volume sem clone, copia os bytes (`fcopyfile`). O original só é
//! aberto para leitura.

use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};

use tempfile::TempDir;

use super::DeltaImportError;
use super::processes::same_or_inside;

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
pub const DATABASE: &str = "data.sqlite";
/// O prefixo da pasta temporária.
const PREFIX: &str = "trama-delta-import-";
/// A pasta da cópia dentro da temporária.
const COPY_DIR: &str = "delta";
/// A pasta das saídas do CLI dentro da temporária, fora da cópia.
const OUTPUT_DIR: &str = "out";

/// A cópia dos dados do Delta, descartada ao sair de escopo.
#[derive(Debug)]
pub struct StagedCopy {
    temp: TempDir,
    root: PathBuf,
    account: String,
}

impl StagedCopy {
    /// Copia os dados de `real_root` numa pasta temporária dentro de `parent`.
    pub fn create_in(real_root: &Path, parent: &Path) -> Result<Self, DeltaImportError> {
        let parent = parent
            .canonicalize()
            .map_err(|source| copy_error(parent, source))?;
        if same_or_inside(&parent, real_root) {
            return Err(copy_error(
                &parent,
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "a pasta temporária fica dentro dos dados do Delta",
                ),
            ));
        }
        let account = current_user(real_root)?;
        let dir = tempfile::Builder::new()
            .prefix(PREFIX)
            .tempdir_in(&parent)
            .map_err(|source| copy_error(&parent, source))?;
        let root = dir.path().join(COPY_DIR);
        let staged = Self {
            temp: dir,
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

    pub(super) fn close(self) -> Result<(), DeltaImportError> {
        let path = self.temp.path().to_path_buf();
        self.temp
            .close()
            .map_err(|source| DeltaImportError::Cleanup { path, source })
    }

    fn fill(&self, real_root: &Path) -> Result<(), DeltaImportError> {
        let account = self.account_dir();
        for dir in [&account, &self.output_dir()] {
            fs::create_dir_all(dir).map_err(|source| copy_error(dir, source))?;
        }
        let paths = ROOT_FILES.into_iter().map(PathBuf::from).chain(
            ACCOUNT_FILES
                .into_iter()
                .map(|file| Path::new(&self.account).join(file)),
        );
        let mut files = Vec::new();
        for relative in paths {
            let source = real_root.join(&relative);
            let before = file_stamp(&source)?;
            if before.is_none()
                && matches!(
                    relative.file_name().and_then(std::ffi::OsStr::to_str),
                    Some(CURRENT_USER | DATABASE)
                )
            {
                return Err(DeltaImportError::Account { path: source });
            }
            files.push((source, self.root.join(relative), before));
        }
        for (source, dest, before) in &files {
            if before.is_some() {
                fs::copy(source, dest).map_err(|error| copy_error(source, error))?;
            }
        }
        for (source, _, before) in files {
            if file_stamp(&source)? != before {
                return Err(DeltaImportError::SourceChanged { path: source });
            }
        }
        if current_user(&self.root)? != self.account {
            return Err(DeltaImportError::SourceChanged {
                path: real_root.join(CURRENT_USER),
            });
        }
        Ok(())
    }
}

/// A pasta da conta, lida do `current-user` da raiz: um nome simples, sem `/`.
fn current_user(real_root: &Path) -> Result<String, DeltaImportError> {
    let file = real_root.join(CURRENT_USER);
    let data_error = |source| DeltaImportError::DataDir {
        path: file.clone(),
        source,
    };
    let metadata = fs::symlink_metadata(&file).map_err(data_error)?;
    if !metadata.is_file() {
        return Err(data_error(not_regular()));
    }
    let text = fs::read_to_string(&file).map_err(data_error)?;
    let account = text.trim();
    let simple =
        !account.is_empty() && account != "." && account != ".." && !account.contains(['/', '\0']);
    if simple && fs::symlink_metadata(real_root.join(account)).is_ok_and(|m| m.is_dir()) {
        Ok(account.to_owned())
    } else {
        Err(DeltaImportError::Account { path: file })
    }
}

#[derive(PartialEq, Eq)]
struct FileStamp {
    device: u64,
    inode: u64,
    len: u64,
    modified: std::time::SystemTime,
}

fn file_stamp(path: &Path) -> Result<Option<FileStamp>, DeltaImportError> {
    match fs::symlink_metadata(path) {
        Ok(m) if m.is_file() && m.nlink() == 1 => Ok(Some(FileStamp {
            device: m.dev(),
            inode: m.ino(),
            len: m.len(),
            modified: m.modified().map_err(|source| copy_error(path, source))?,
        })),
        Ok(_) => Err(copy_error(path, not_regular())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(copy_error(path, error)),
    }
}

fn not_regular() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "esperava um arquivo regular sem links",
    )
}

fn copy_error(path: &Path, source: io::Error) -> DeltaImportError {
    DeltaImportError::Copy {
        path: path.to_path_buf(),
        source,
    }
}
