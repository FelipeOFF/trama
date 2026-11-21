//! Um documento JSON num arquivo cifrado da pasta do Trama: a leitura, a gravação atômica e a
//! trava entre processos, divididas pelas credenciais e pelo cofre de segredos.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::{fs, io};

use serde::Serialize;
use serde::de::DeserializeOwned;
use zeroize::Zeroizing;

use super::file::{self, OpenError, Sealed};
use super::{CipherKey, CredentialError, EncryptedFile, KeySource};

/// O arquivo cifrado de um [`EncryptedFile`] numa pasta, com a chave de `keys`.
pub(super) struct Store {
    path: PathBuf,
    contents: EncryptedFile,
    keys: Box<dyn KeySource>,
    /// Uma gravação por vez no processo; entre processos, a trava do arquivo ao lado. Duas que
    /// lessem o mesmo documento perderiam uma à outra, e duas chaves novas ao mesmo tempo
    /// deixariam um arquivo sem a chave dele.
    writes: Mutex<()>,
}

impl std::fmt::Debug for Store {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Store")
            .field("path", &self.path)
            .field("keys", &self.keys)
            .finish_non_exhaustive()
    }
}

impl Store {
    pub(super) fn new(dir: &Path, contents: EncryptedFile, keys: Box<dyn KeySource>) -> Self {
        Self {
            path: dir.join(contents.file_name()),
            contents,
            keys,
            writes: Mutex::new(()),
        }
    }

    pub(super) fn path(&self) -> &Path {
        &self.path
    }

    /// O documento guardado; sem arquivo, o documento vazio, sem ler a chave, para uma leitura
    /// não criar chave no keychain.
    pub(super) fn read<D: DeserializeOwned + Default>(&self) -> Result<D, CredentialError> {
        self.open().map(|(document, _)| document)
    }

    /// Muda o documento com `change` e o grava quando `change` diz que ele mudou. Ler, decidir e
    /// gravar acontece com o arquivo travado: outro processo do Trama que grave ao mesmo tempo
    /// espera este terminar. Sem a pasta, `create` falso não faz nada, para uma remoção não criar
    /// a pasta.
    pub(super) fn update<D: Serialize + DeserializeOwned + Default>(
        &self,
        create: bool,
        change: impl FnOnce(&mut D) -> bool,
    ) -> Result<(), CredentialError> {
        let _writing = self.writes.lock().unwrap_or_else(PoisonError::into_inner);
        if !create && !self.dir().exists() {
            return Ok(());
        }
        let _locked = self.lock()?;
        let (mut document, key) = self.open::<D>()?;
        if !change(&mut document) {
            return Ok(());
        }
        self.write(&document, key)
    }

    /// A pasta do arquivo cifrado.
    fn dir(&self) -> &Path {
        self.path.parent().unwrap_or_else(|| Path::new("."))
    }

    /// Trava o arquivo da trava para este processo, esperando o outro que o tenha travado. O
    /// cifrado é trocado a cada gravação, então a trava não pode ficar nele. A trava sai quando o
    /// arquivo devolvido fecha.
    fn lock(&self) -> Result<fs::File, CredentialError> {
        let dir = self.dir();
        let path = dir.join(self.contents.lock_name());
        let locking = || {
            create_private_dir(dir)?;
            let mut options = fs::OpenOptions::new();
            options.create(true).truncate(false).write(true);
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
            let file = options.open(&path)?;
            file.lock()?;
            Ok(file)
        };
        locking().map_err(|source| CredentialError::Io {
            contents: self.contents,
            path,
            source,
        })
    }

    /// O documento guardado e a chave que o abriu; sem arquivo, o documento vazio e nenhuma chave
    /// lida.
    fn open<D: DeserializeOwned + Default>(
        &self,
    ) -> Result<(D, Option<CipherKey>), CredentialError> {
        let sealed = match fs::read(&self.path) {
            Ok(sealed) => sealed,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok((D::default(), None));
            }
            Err(source) => return Err(self.io(source)),
        };
        let sealed = Sealed::parse(&sealed).map_err(|error| self.unreadable(error))?;
        let key = self
            .keys
            .load()?
            .ok_or_else(|| CredentialError::MissingKey {
                path: self.path.clone(),
            })?;
        let plaintext = sealed
            .open(&key, self.contents.associated_data())
            .map_err(|error| self.unreadable(error))?;
        let document =
            serde_json::from_slice(&plaintext).map_err(|_| CredentialError::Corrupted {
                contents: self.contents,
                path: self.path.clone(),
            })?;
        Ok((document, Some(key)))
    }

    /// Grava o documento cifrado no lugar do arquivo, de uma vez: quem lê ao mesmo tempo vê o
    /// arquivo antigo ou o novo, nunca um pedaço.
    fn write(
        &self,
        document: &impl Serialize,
        key: Option<CipherKey>,
    ) -> Result<(), CredentialError> {
        let key = match key {
            Some(key) => key,
            None => self.key_for_a_new_file()?,
        };
        let plaintext = Zeroizing::new(
            serde_json::to_vec(document).map_err(|error| self.io(io::Error::other(error)))?,
        );
        let sealed = file::seal(&key, &plaintext, self.contents.associated_data())?;
        let dir = self.dir();
        create_private_dir(dir).map_err(|source| self.io(source))?;
        // O temporário nasce só com permissão do dono (0600) e na mesma pasta, para o rename ser
        // atômico.
        let mut temporary =
            tempfile::NamedTempFile::new_in(dir).map_err(|source| self.io(source))?;
        temporary
            .write_all(&sealed)
            .and_then(|()| temporary.as_file().sync_all())
            .map_err(|source| self.io(source))?;
        temporary
            .persist(&self.path)
            .map_err(|error| self.io(error.error))?;
        Ok(())
    }

    /// A chave que já está na fonte, ou uma nova guardada nela.
    fn key_for_a_new_file(&self) -> Result<CipherKey, CredentialError> {
        if let Some(key) = self.keys.load()? {
            return Ok(key);
        }
        let key = CipherKey::generate()?;
        self.keys.store(&key)?;
        Ok(key)
    }

    fn unreadable(&self, error: OpenError) -> CredentialError {
        let (contents, path) = (self.contents, self.path.clone());
        match error {
            OpenError::UnsupportedVersion(version) => CredentialError::UnsupportedVersion {
                contents,
                path,
                version,
            },
            OpenError::Undecryptable => CredentialError::Undecryptable { contents, path },
        }
    }

    fn io(&self, source: io::Error) -> CredentialError {
        CredentialError::Io {
            contents: self.contents,
            path: self.path.clone(),
            source,
        }
    }
}

/// Cria a pasta e as que faltarem acima dela, só com permissão do dono.
fn create_private_dir(dir: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(dir)
}
