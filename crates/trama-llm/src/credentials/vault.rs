//! O cofre de segredos com nome (I51, I54): o valor de cada segredo, ou a referência `op://` que o
//! aponta no 1Password, num arquivo cifrado ao lado do das credenciais, `secrets.enc`, com a mesma
//! chave de cifra. Um arquivo à parte deixa um Trama mais antigo, que não conhece o cofre, gravar
//! as credenciais sem apagar os segredos.

use std::collections::BTreeMap;
use std::fmt;
use std::path::Path;

use serde::{Deserialize, Serialize};

use super::store::Store;
use super::{CredentialError, EncryptedFile, KeySource};

/// O que o cofre guarda de um segredo.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum StoredSecret {
    /// O valor.
    Value { value: String },
    /// Uma referência `op://cofre/item/campo` do 1Password, resolvida na hora do uso.
    Reference { reference: String },
}

impl fmt::Debug for StoredSecret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Value { .. } => f.write_str("Value(..)"),
            // A referência não é segredo: ela só aponta o item.
            Self::Reference { reference } => f.debug_tuple("Reference").field(reference).finish(),
        }
    }
}

/// O que o arquivo guarda.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Document {
    secrets: BTreeMap<String, StoredSecret>,
}

/// Os segredos guardados numa pasta, cifrados com a chave de `keys`.
#[derive(Debug)]
pub struct Vault {
    store: Store,
}

impl Vault {
    /// O cofre em `dir`, cifrado com a chave de `keys`. Nada é lido aqui.
    pub fn new(dir: impl AsRef<Path>, keys: impl KeySource + 'static) -> Self {
        Self {
            store: Store::new(dir.as_ref(), EncryptedFile::Secrets, Box::new(keys)),
        }
    }

    /// O arquivo cifrado.
    pub fn path(&self) -> &Path {
        self.store.path()
    }

    /// Todos os segredos guardados, pelo nome. Sem arquivo, nenhum, sem ler a chave.
    pub fn secrets(&self) -> Result<BTreeMap<String, StoredSecret>, CredentialError> {
        Ok(self.store.read::<Document>()?.secrets)
    }

    /// Guarda os segredos, cada um no lugar do que tiver o mesmo nome, numa gravação só.
    pub fn set(
        &self,
        secrets: impl IntoIterator<Item = (String, StoredSecret)>,
    ) -> Result<(), CredentialError> {
        self.store.update(true, |document: &mut Document| {
            document.secrets.extend(secrets);
            true
        })
    }

    /// Apaga o segredo e diz se ele estava guardado.
    pub fn remove(&self, name: &str) -> Result<bool, CredentialError> {
        let mut removed = false;
        self.store.update(false, |document: &mut Document| {
            removed = document.secrets.remove(name).is_some();
            removed
        })?;
        Ok(removed)
    }
}
