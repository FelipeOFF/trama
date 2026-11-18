//! O que a thread pede ao abrir a sessão dela e o que o runtime guarda para continuá-la (G07).

use crate::SessionId;
use std::path::PathBuf;

use trama_core::{ThreadId, TurnId};

use crate::ConfigSetting;

/// A sessão que uma thread pede ao agente: de quem é, em que checkout ela trabalha e a config que
/// a thread quer nela.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionSetup {
    pub(crate) thread: ThreadId,
    pub(crate) checkout: PathBuf,
    pub(crate) workspace: PathBuf,
    pub(crate) home: Option<PathBuf>,
    pub(crate) config: Vec<(String, ConfigSetting)>,
}

impl SessionSetup {
    /// A sessão da thread no checkout montado dela.
    pub fn new(thread: ThreadId, checkout: impl Into<PathBuf>) -> Self {
        let checkout = checkout.into();
        Self {
            thread,
            workspace: checkout.clone(),
            home: std::env::var_os("HOME").map(PathBuf::from),
            checkout,
            config: Vec::new(),
        }
    }

    /// O workspace cujas instruções continuam disponíveis ao agente (G16).
    #[must_use]
    pub fn workspace(mut self, workspace: impl Into<PathBuf>) -> Self {
        self.workspace = workspace.into();
        self
    }

    /// O home da pessoa, injetável para executar sem depender do ambiente do Trama.
    #[must_use]
    pub fn home(mut self, home: impl Into<PathBuf>) -> Self {
        self.home = Some(home.into());
        self
    }

    pub(crate) fn canonicalized(&self) -> Self {
        let mut setup = self.clone();
        setup.checkout = crate::meta::canonical(&setup.checkout);
        setup.workspace = crate::meta::canonical(&setup.workspace);
        setup.home = setup.home.as_deref().map(crate::meta::canonical);
        setup
    }

    /// Mais uma config option que a thread quer na sessão nova, aplicada na ordem (G10).
    #[must_use]
    pub fn config(mut self, config_id: impl Into<String>, setting: ConfigSetting) -> Self {
        self.config.push((config_id.into(), setting));
        self
    }
}

/// O que o runtime guarda da sessão de uma thread para continuá-la depois (G07).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionBinding {
    /// O id que o agente deu à sessão.
    pub session_id: SessionId,
    /// O checkout em que a sessão trabalha.
    pub cwd: PathBuf,
    /// O último turno da thread que a sessão já viu, ou `None` quando ela ainda não viu nenhum.
    pub cursor: Option<TurnId>,
}
