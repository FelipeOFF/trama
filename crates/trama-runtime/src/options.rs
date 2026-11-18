//! O que muda de um runtime para outro: o relógio, o ambiente, a pasta home, a chave das
//! credenciais e o ritmo das gravações.

use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use trama_core::{Clock, SystemClock};
use trama_llm::credentials::{CipherKey, KeyError, KeySource};

use crate::credentials;

/// Lê uma variável de ambiente.
pub type EnvLookup = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

/// Quanto o parcial da resposta espera entre uma gravação e outra (H20).
const FLUSH_INTERVAL: Duration = Duration::from_millis(250);

/// As opções de um [`crate::Runtime`].
///
/// O padrão usa o relógio do sistema, as variáveis de ambiente e a pasta home do processo, a chave
/// das credenciais no keychain (ou no arquivo de [`crate::KEY_FILE_VAR`]) e grava o parcial a
/// cada 250 ms.
#[derive(Clone)]
pub struct Options {
    pub(crate) clock: Arc<dyn Clock>,
    pub(crate) env: EnvLookup,
    pub(crate) home: Option<PathBuf>,
    pub(crate) keys: SharedKeys,
    pub(crate) flush_interval: Duration,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            clock: Arc::new(SystemClock),
            env: Arc::new(|name| std::env::var(name).ok()),
            home: std::env::home_dir(),
            keys: credentials::process_keys(),
            flush_interval: FLUSH_INTERVAL,
        }
    }
}

impl fmt::Debug for Options {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Options")
            .field("clock", &self.clock)
            .field("home", &self.home)
            .field("keys", &self.keys)
            .field("flush_interval", &self.flush_interval)
            .finish_non_exhaustive()
    }
}

impl Options {
    /// Troca o relógio do banco.
    #[must_use]
    pub fn with_clock(mut self, clock: impl Clock + 'static) -> Self {
        self.clock = Arc::new(clock);
        self
    }

    /// Lê as variáveis de ambiente com `lookup`, no lugar das do processo: as chaves dos
    /// providers e o endereço da Anthropic (`ANTHROPIC_BASE_URL`).
    #[must_use]
    pub fn with_env(
        mut self,
        lookup: impl Fn(&str) -> Option<String> + Send + Sync + 'static,
    ) -> Self {
        self.env = Arc::new(lookup);
        self
    }

    /// Troca a pasta home de onde vêm as instruções pessoais de `~` e de `~/.claude` (H16) e as
    /// chaves que o CLI do `OpenCode` guarda nela. As do diretório da instância vêm da
    /// [`crate::Instance`].
    #[must_use]
    pub fn with_home(mut self, home: impl Into<PathBuf>) -> Self {
        self.home = Some(home.into());
        self
    }

    /// Guarda a chave que cifra as credenciais da instância em `keys`, no lugar do keychain.
    #[must_use]
    pub fn with_key_source(mut self, keys: impl KeySource + 'static) -> Self {
        self.keys = SharedKeys::new(keys);
        self
    }

    /// Troca quanto o parcial da resposta espera entre uma gravação e outra; o fim de cada bloco
    /// grava na hora.
    #[must_use]
    pub const fn with_flush_interval(mut self, interval: Duration) -> Self {
        self.flush_interval = interval;
        self
    }
}

/// A fonte da chave das credenciais, dividida entre os clones das opções.
#[derive(Debug, Clone)]
pub struct SharedKeys(Arc<dyn KeySource>);

impl SharedKeys {
    pub fn new(keys: impl KeySource + 'static) -> Self {
        Self(Arc::new(keys))
    }
}

impl KeySource for SharedKeys {
    fn load(&self) -> Result<Option<CipherKey>, KeyError> {
        self.0.load()
    }

    fn store(&self, key: &CipherKey) -> Result<(), KeyError> {
        self.0.store(key)
    }
}
