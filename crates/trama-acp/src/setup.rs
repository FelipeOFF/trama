//! O que a thread pede ao abrir a sessão dela e o que o runtime guarda para continuá-la (G07).

use std::path::PathBuf;

use trama_core::ThreadId;
pub use trama_core::external::SessionBinding;

use crate::{ClaudeOverlay, ConfigSetting, GeminiOverlay, McpServer};

/// A sessão que uma thread pede ao agente: de quem é, em que checkout ela trabalha e a config que
/// a thread quer nela.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionSetup {
    pub(crate) thread: ThreadId,
    pub(crate) checkout: PathBuf,
    pub(crate) workspace: PathBuf,
    /// As outras pastas da sessão, além do checkout: os outros membros de um workspace virtual
    /// (K34).
    pub(crate) additional: Vec<PathBuf>,
    pub(crate) home: Option<PathBuf>,
    pub(crate) config: Vec<(String, ConfigSetting)>,
    pub(crate) mcp_servers: Vec<McpServer>,
    pub(crate) claude: ClaudeOverlay,
    pub(crate) gemini: GeminiOverlay,
}

impl SessionSetup {
    /// A sessão da thread no checkout montado dela.
    pub fn new(thread: ThreadId, checkout: impl Into<PathBuf>) -> Self {
        let checkout = checkout.into();
        Self {
            thread,
            workspace: checkout.clone(),
            additional: Vec::new(),
            home: std::env::var_os("HOME").map(PathBuf::from),
            checkout,
            config: Vec::new(),
            mcp_servers: Vec::new(),
            claude: ClaudeOverlay::default(),
            gemini: GeminiOverlay::default(),
        }
    }

    /// O workspace cujas instruções continuam disponíveis ao agente (G16).
    #[must_use]
    pub fn workspace(mut self, workspace: impl Into<PathBuf>) -> Self {
        self.workspace = workspace.into();
        self
    }

    /// As outras pastas da sessão, que vão ao agente em `additional_directories` (K34).
    #[must_use]
    pub fn additional_directories(mut self, directories: Vec<PathBuf>) -> Self {
        self.additional = directories;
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
        setup.additional = setup
            .additional
            .iter()
            .map(|dir| crate::meta::canonical(dir))
            .collect();
        setup.home = setup.home.as_deref().map(crate::meta::canonical);
        setup
    }

    /// Os servidores MCP que a sessão manda ao agente, na ordem (I48, I60). Os de um transporte
    /// que o agente não anuncia, e no ACP v2 os stdio cujo comando não tem caminho absoluto,
    /// ficam de fora, em [`Session::mcp_left_out`](crate::Session::mcp_left_out).
    #[must_use]
    pub fn mcp_servers(mut self, servers: Vec<McpServer>) -> Self {
        self.mcp_servers = servers;
        self
    }

    /// O que o Trama sobrepõe ao Claude Agent na sessão (I49, I58, I60). Os outros agentes não
    /// recebem nada fora do protocolo.
    #[must_use]
    pub fn claude(mut self, overlay: ClaudeOverlay) -> Self {
        self.claude = overlay;
        self
    }

    /// O arquivo de settings de sistema que a sessão grava para o Gemini CLI antes de abrir (I49,
    /// I61). Só o agente marcado com [`AgentCommand::gemini_cli`](crate::AgentCommand::gemini_cli)
    /// o recebe.
    #[must_use]
    pub fn gemini(mut self, overlay: GeminiOverlay) -> Self {
        self.gemini = overlay;
        self
    }

    /// Mais uma config option que a thread quer na sessão nova, aplicada na ordem (G10).
    #[must_use]
    pub fn config(mut self, config_id: impl Into<String>, setting: ConfigSetting) -> Self {
        self.config.push((config_id.into(), setting));
        self
    }
}
