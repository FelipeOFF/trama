//! A chave de cifra das credenciais e de onde ela vem.

use std::fmt;

use chacha20poly1305::aead::Generate;
use zeroize::Zeroizing;

/// A chave que cifra o arquivo de credenciais: 32 bytes aleatórios.
pub struct CipherKey(Zeroizing<[u8; 32]>);

impl CipherKey {
    /// A chave com estes bytes.
    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(Zeroizing::new(bytes))
    }

    /// Uma chave nova, sorteada.
    pub(crate) fn generate() -> Result<Self, KeyError> {
        let key = chacha20poly1305::Key::try_generate()
            .map_err(|error| KeyError::new(format!("não foi possível sortear a chave: {error}")))?;
        Ok(Self::from_bytes(key.into()))
    }

    /// Os bytes da chave, para a fonte guardá-los.
    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl fmt::Debug for CipherKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("CipherKey(..)")
    }
}

/// Por que a fonte não leu ou não guardou a chave.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct KeyError(String);

impl KeyError {
    /// O erro com a mensagem dada, para a pessoa.
    pub fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

/// Onde a chave de cifra fica guardada: o keychain, ou outra fonte nos testes.
pub trait KeySource: fmt::Debug + Send + Sync {
    /// A chave guardada, ou `None` quando ainda não há chave.
    fn load(&self) -> Result<Option<CipherKey>, KeyError>;

    /// Guarda a chave, no lugar da que houver.
    fn store(&self, key: &CipherKey) -> Result<(), KeyError>;
}

/// O keychain do sistema, com a chave num item de senha genérica.
///
/// No macOS, o keychain do sistema; no Windows, o Credential Manager; no Linux e nos BSD, o Secret
/// Service (GNOME Keyring, `KWallet`, `KeePassXC`). Os dois últimos vão pelo `keyring-core`. Sem
/// store, como num Linux sem sessão de desktop, ler e guardar a chave falham com o motivo, e as
/// credenciais ficam indisponíveis (as variáveis de ambiente continuam valendo).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Keychain {
    service: String,
    account: String,
}

impl Keychain {
    /// O serviço do item do Trama no keychain.
    pub const SERVICE: &str = "Trama";
    /// A conta do item que guarda a chave das credenciais.
    pub const ACCOUNT: &str = "credentials-key-v1";

    /// O item com este serviço e esta conta.
    pub fn new(service: impl Into<String>, account: impl Into<String>) -> Self {
        Self {
            service: service.into(),
            account: account.into(),
        }
    }

    /// Apaga o item do keychain. Sem item, não faz nada.
    pub fn delete(&self) -> Result<(), KeyError> {
        platform::delete(&self.service, &self.account)
    }
}

impl Default for Keychain {
    /// O item do Trama.
    fn default() -> Self {
        Self::new(Self::SERVICE, Self::ACCOUNT)
    }
}

impl KeySource for Keychain {
    fn load(&self) -> Result<Option<CipherKey>, KeyError> {
        let Some(bytes) = platform::load(&self.service, &self.account)? else {
            return Ok(None);
        };
        let bytes = Zeroizing::new(bytes);
        let bytes: [u8; 32] = bytes.as_slice().try_into().map_err(|_| {
            KeyError::new(format!(
                "o item {}/{} do keychain não tem uma chave de 32 bytes",
                self.service, self.account
            ))
        })?;
        Ok(Some(CipherKey::from_bytes(bytes)))
    }

    fn store(&self, key: &CipherKey) -> Result<(), KeyError> {
        platform::store(&self.service, &self.account, key.as_bytes())
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use security_framework::base::Error;
    use security_framework::passwords;

    use super::KeyError;

    /// `errSecItemNotFound`.
    const ITEM_NOT_FOUND: i32 = -25300;

    pub(super) fn load(service: &str, account: &str) -> Result<Option<Vec<u8>>, KeyError> {
        match passwords::get_generic_password(service, account) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(error) if error.code() == ITEM_NOT_FOUND => Ok(None),
            Err(error) => Err(refused(error)),
        }
    }

    pub(super) fn store(service: &str, account: &str, bytes: &[u8]) -> Result<(), KeyError> {
        passwords::set_generic_password(service, account, bytes).map_err(refused)
    }

    pub(super) fn delete(service: &str, account: &str) -> Result<(), KeyError> {
        match passwords::delete_generic_password(service, account) {
            Err(error) if error.code() != ITEM_NOT_FOUND => Err(refused(error)),
            _ => Ok(()),
        }
    }

    fn refused(error: Error) -> KeyError {
        KeyError::new(format!("{error} (código {})", error.code()))
    }
}

#[cfg(not(target_os = "macos"))]
mod platform {
    use std::sync::Arc;

    use keyring_core::CredentialStore;

    use super::{KeyError, keyring};

    pub(super) fn load(service: &str, account: &str) -> Result<Option<Vec<u8>>, KeyError> {
        keyring::load(&*system()?, service, account)
    }

    pub(super) fn store(service: &str, account: &str, bytes: &[u8]) -> Result<(), KeyError> {
        keyring::store(&*system()?, service, account, bytes)
    }

    pub(super) fn delete(service: &str, account: &str) -> Result<(), KeyError> {
        keyring::delete(&*system()?, service, account)
    }

    #[cfg(windows)]
    fn system() -> Result<Arc<CredentialStore>, KeyError> {
        let store: Arc<CredentialStore> =
            windows_native_keyring_store::Store::new().map_err(keyring::refused)?;
        Ok(store)
    }

    #[cfg(any(
        target_os = "linux",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly"
    ))]
    fn system() -> Result<Arc<CredentialStore>, KeyError> {
        let store: Arc<CredentialStore> =
            zbus_secret_service_keyring_store::Store::new().map_err(keyring::refused)?;
        Ok(store)
    }

    #[cfg(not(any(
        windows,
        target_os = "linux",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly"
    )))]
    fn system() -> Result<Arc<CredentialStore>, KeyError> {
        Err(KeyError::new(
            "o keychain do sistema ainda não é suportado nesta plataforma",
        ))
    }
}

/// A chave num store do `keyring-core`, como item de bytes do serviço e da conta.
#[cfg(any(not(target_os = "macos"), test))]
mod keyring {
    use keyring_core::{CredentialStore, Entry, Error};

    use super::KeyError;

    pub(super) fn load(
        store: &CredentialStore,
        service: &str,
        account: &str,
    ) -> Result<Option<Vec<u8>>, KeyError> {
        match entry(store, service, account)?.get_secret() {
            Ok(bytes) => Ok(Some(bytes)),
            Err(Error::NoEntry) => Ok(None),
            Err(error) => Err(refused(error)),
        }
    }

    pub(super) fn store(
        store: &CredentialStore,
        service: &str,
        account: &str,
        bytes: &[u8],
    ) -> Result<(), KeyError> {
        entry(store, service, account)?
            .set_secret(bytes)
            .map_err(refused)
    }

    pub(super) fn delete(
        store: &CredentialStore,
        service: &str,
        account: &str,
    ) -> Result<(), KeyError> {
        match entry(store, service, account)?.delete_credential() {
            Ok(()) | Err(Error::NoEntry) => Ok(()),
            Err(error) => Err(refused(error)),
        }
    }

    fn entry(store: &CredentialStore, service: &str, account: &str) -> Result<Entry, KeyError> {
        store.build(service, account, None).map_err(refused)
    }

    pub(super) fn refused(error: Error) -> KeyError {
        KeyError::new(error.to_string())
    }
}

#[cfg(test)]
#[path = "key_tests.rs"]
mod tests;
