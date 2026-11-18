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
/// Por enquanto só o keychain do macOS; nos outros sistemas, ler e guardar a chave falham com o
/// motivo, e as credenciais ficam indisponíveis (as variáveis de ambiente continuam valendo).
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
    use super::KeyError;

    fn unsupported() -> KeyError {
        KeyError::new("o keychain do sistema ainda não é suportado nesta plataforma")
    }

    pub(super) fn load(_service: &str, _account: &str) -> Result<Option<Vec<u8>>, KeyError> {
        Err(unsupported())
    }

    pub(super) fn store(_service: &str, _account: &str, _bytes: &[u8]) -> Result<(), KeyError> {
        Err(unsupported())
    }

    pub(super) fn delete(_service: &str, _account: &str) -> Result<(), KeyError> {
        Err(unsupported())
    }
}
