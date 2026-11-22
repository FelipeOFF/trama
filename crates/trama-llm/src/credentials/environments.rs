//! As credenciais dos ambientes remotos (R08): a senha ou a chave privada própria de cada
//! ambiente, pelo nome dele, num arquivo cifrado ao lado do das credenciais, `environments.enc`,
//! com a mesma chave de cifra. Um arquivo à parte deixa um Trama mais antigo, que não conhece os
//! ambientes, gravar as credenciais e o cofre sem apagar as dos ambientes.

use std::collections::BTreeMap;
use std::fmt;
use std::path::Path;

use serde::{Deserialize, Serialize};

use super::store::Store;
use super::{CredentialError, EncryptedFile, KeySource};

/// O que fica guardado de um ambiente.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum EnvironmentSecret {
    /// A senha do SSH.
    Password { password: String },
    /// A chave privada própria do ambiente, no formato que o `ssh-add` lê.
    PrivateKey { key: String },
}

impl fmt::Debug for EnvironmentSecret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Password { .. } => f.write_str("Password(..)"),
            Self::PrivateKey { .. } => f.write_str("PrivateKey(..)"),
        }
    }
}

/// O que o arquivo guarda.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Document {
    environments: BTreeMap<String, EnvironmentSecret>,
}

/// As credenciais dos ambientes guardadas numa pasta, cifradas com a chave de `keys`.
#[derive(Debug)]
pub struct EnvironmentCredentials {
    store: Store,
}

impl EnvironmentCredentials {
    /// As credenciais em `dir`, cifradas com a chave de `keys`. Nada é lido aqui.
    pub fn new(dir: impl AsRef<Path>, keys: impl KeySource + 'static) -> Self {
        Self {
            store: Store::new(dir.as_ref(), EncryptedFile::Environments, Box::new(keys)),
        }
    }

    /// O arquivo cifrado.
    pub fn path(&self) -> &Path {
        self.store.path()
    }

    /// A credencial de cada ambiente que tem uma, pelo nome. Sem arquivo, nenhuma, sem ler a
    /// chave.
    pub fn all(&self) -> Result<BTreeMap<String, EnvironmentSecret>, CredentialError> {
        Ok(self.store.read::<Document>()?.environments)
    }

    /// Guarda a credencial do ambiente, no lugar da que houver.
    pub fn set(&self, name: &str, secret: EnvironmentSecret) -> Result<(), CredentialError> {
        self.store.update(true, |document: &mut Document| {
            document.environments.insert(name.to_owned(), secret);
            true
        })
    }

    /// Apaga a credencial do ambiente e diz se havia uma.
    pub fn remove(&self, name: &str) -> Result<bool, CredentialError> {
        let mut removed = false;
        self.store.update(false, |document: &mut Document| {
            removed = document.environments.remove(name).is_some();
            removed
        })?;
        Ok(removed)
    }
}
