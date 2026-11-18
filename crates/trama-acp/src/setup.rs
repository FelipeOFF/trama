//! O que a thread pede ao abrir a sessão dela e o que o runtime guarda para continuá-la (G07).

use std::path::PathBuf;

use trama_core::{ThreadId, TurnId};

use crate::ConfigSetting;

/// A sessão que uma thread pede ao agente: de quem é, em que checkout ela trabalha e a config que
/// a thread quer nela.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionSetup {
    pub(crate) thread: ThreadId,
    pub(crate) checkout: PathBuf,
    pub(crate) config: Vec<(String, ConfigSetting)>,
}

impl SessionSetup {
    /// A sessão da thread no checkout montado dela.
    pub fn new(thread: ThreadId, checkout: impl Into<PathBuf>) -> Self {
        SessionSetup {
            thread,
            checkout: checkout.into(),
            config: Vec::new(),
        }
    }

    /// Mais uma config option que a thread quer na sessão nova, aplicada na ordem (G10).
    pub fn config(mut self, config_id: impl Into<String>, setting: ConfigSetting) -> Self {
        self.config.push((config_id.into(), setting));
        self
    }
}

/// O que o runtime guarda da sessão de uma thread para continuá-la depois (G07).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionBinding {
    /// O id que o agente deu à sessão.
    pub session_id: String,
    /// O checkout em que a sessão trabalha.
    pub cwd: PathBuf,
    /// O último turno da thread que a sessão já viu, ou `None` quando ela ainda não viu nenhum.
    pub cursor: Option<TurnId>,
}
