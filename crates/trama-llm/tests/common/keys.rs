//! Uma fonte da chave de cifra em memória, no lugar do keychain.

use std::sync::{Arc, Mutex};

use trama_llm::credentials::{CipherKey, KeyError, KeySource};

/// Guarda a chave de cifra na memória do teste. Os clones dividem a mesma chave, como duas
/// sessões do Trama dividem o mesmo keychain.
#[derive(Debug, Clone, Default)]
pub struct MemoryKey {
    state: Arc<Mutex<State>>,
}

#[derive(Debug, Default)]
struct State {
    key: Option<[u8; 32]>,
    failure: Option<String>,
    stores: usize,
}

impl MemoryKey {
    /// Um keychain sem a chave do Trama.
    pub fn empty() -> Self {
        Self::default()
    }

    /// Um keychain que já tem a chave dada.
    pub fn with(bytes: [u8; 32]) -> Self {
        let keys = Self::default();
        keys.state.lock().unwrap().key = Some(bytes);
        keys
    }

    /// Daqui em diante, ler e guardar a chave falham com `message`.
    pub fn fail_with(&self, message: &str) {
        self.state.lock().unwrap().failure = Some(message.to_owned());
    }

    /// Apaga a chave, como quem a remove do keychain.
    pub fn forget(&self) {
        self.state.lock().unwrap().key = None;
    }

    /// A chave guardada.
    pub fn key(&self) -> Option<[u8; 32]> {
        self.state.lock().unwrap().key
    }

    /// Quantas vezes uma chave foi guardada.
    pub fn stores(&self) -> usize {
        self.state.lock().unwrap().stores
    }
}

impl KeySource for MemoryKey {
    fn load(&self) -> Result<Option<CipherKey>, KeyError> {
        let state = self.state.lock().unwrap();
        if let Some(message) = &state.failure {
            return Err(KeyError::new(message.clone()));
        }
        Ok(state.key.map(CipherKey::from_bytes))
    }

    fn store(&self, key: &CipherKey) -> Result<(), KeyError> {
        let mut state = self.state.lock().unwrap();
        if let Some(message) = &state.failure {
            return Err(KeyError::new(message.clone()));
        }
        state.key = Some(*key.as_bytes());
        state.stores += 1;
        drop(state);
        Ok(())
    }
}
