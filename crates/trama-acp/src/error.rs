//! As falhas de subir o agente e de falar com ele fora de um turno.

use std::path::PathBuf;

use agent_client_protocol as acp;

use crate::Failure;
use crate::install::{InstallError, MINIMUM_VERSION};
use trama_core::FailureCategory;

/// Por que o agente não subiu ou não atendeu um pedido.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// O processo do agente não subiu.
    #[error("não deu para subir o agente `{}`: {source}", .program.display())]
    Spawn {
        program: PathBuf,
        #[source]
        source: std::io::Error,
    },
    /// O agente negociou uma versão do ACP que não é a v2 nem a v1 (H35).
    #[error(
        "o agente não fala o ACP v2 nem o v1, as versões que o Trama usa: ele escolheu a versão {selected}"
    )]
    UnsupportedProtocol { selected: u16 },
    /// O agente fala o ACP v1, que não tem este método do v2 (H35).
    #[error("o agente fala o ACP v1, que não tem o `{method}`")]
    NotInV1 { method: &'static str },
    /// O agente respondeu ao pedido com um erro JSON-RPC.
    #[error("o agente recusou o `{method}`: ACP error {code}: {message}")]
    Rejected {
        method: &'static str,
        code: i32,
        message: String,
    },
    /// O agente exige login para atender este pedido (G08).
    #[error("o agente precisa de login para `{method}`: ACP error -32000: {message}")]
    Authentication {
        method: &'static str,
        message: String,
    },
    /// A sessão não tem a config option pedida (G10).
    #[error("a sessão não tem a opção `{config_id}`; ela ficou com a config atual")]
    UnknownConfigOption { config_id: String },
    /// O valor não está entre os que a config option aceita (G10).
    #[error("a opção `{config_id}` não tem o valor `{value}`; a sessão ficou com a config atual")]
    UnlistedConfigValue { config_id: String, value: String },
    /// A conexão com o agente acabou antes da resposta.
    #[error("a conexão com o agente caiu antes de ele responder ao `{method}`")]
    Disconnected { method: &'static str },
    /// The agent did not answer before the deadline of who asked, which ended its process.
    #[error("o agente não respondeu ao `{method}` no prazo")]
    NoAnswer { method: &'static str },
    /// O login shell da pessoa não montou o ambiente do agente (G06).
    #[error(
        "não deu para ler o ambiente do login shell `{}`: {reason}. Conserte a inicialização do \
         shell e abra o Trama de novo.",
        .shell.display()
    )]
    LoginShell { shell: PathBuf, reason: String },
    /// O executável de `TRAMA_CLAUDE_ACP_EXECUTABLE` informou uma versão abaixo da mínima (G05).
    #[error(
        "o adaptador ACP informa a versão {reported}, e o Trama precisa da {MINIMUM_VERSION} ou mais: instale o claude-agent-acp {MINIMUM_VERSION} ou mais pelo seu gerenciador de pacotes"
    )]
    AdapterTooOld { reported: String },
    /// A instalação do agente falhou.
    #[error(transparent)]
    Install(#[from] InstallError),
    /// O agente não anunciou o método de login pedido (G11).
    #[error("o agente não oferece o método de login `{method}`")]
    UnknownAuthMethod { method: String },
    /// O método de login roda num terminal, e não pelo `auth/login`.
    #[error("o login `{method}` roda num terminal, com o comando que o Trama entrega")]
    TerminalLogin { method: String },
    /// O método de login é conduzido pelo agente, e não num terminal.
    #[error("o login `{method}` é conduzido pelo agente, sem terminal")]
    AgentLogin { method: String },
    /// O canal da sessão já foi entregue a um consumidor.
    #[error("o canal de eventos desta sessão já foi entregue")]
    SessionEventsTaken,
    /// O arquivo de settings da sessão do Gemini CLI não foi gravado.
    #[error(
        "não deu para gravar as settings da sessão do Gemini CLI em {}: {source}",
        .path.display()
    )]
    SessionSettings {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    /// O agente não permite sair da conta.
    #[error("o agente não permite sair da conta")]
    SignOutUnavailable,
}

impl Error {
    /// A falha de um pedido `method` que voltou com `error`.
    pub(crate) fn from_acp(method: &'static str, error: acp::Error) -> Self {
        if is_disconnection(&error) {
            return Self::Disconnected { method };
        }
        if error.code == acp::ErrorCode::AUTH_REQUIRED {
            return Self::Authentication {
                method,
                message: error.message,
            };
        }
        Self::Rejected {
            method,
            code: error.code.value(),
            message: error.message,
        }
    }
}

/// Se o pedido falhou porque a conexão com o agente acabou.
pub fn is_disconnection(error: &acp::Error) -> bool {
    acp::is_connection_terminated(error) || acp::is_incoming_transport_closed(error)
}

/// Um erro que o agente informou no turno. O `-32000` é falta de login (G08).
pub fn agent_error(code: i32, message: &str) -> Failure {
    let category = if code == acp::ErrorCode::AUTH_REQUIRED.value() {
        FailureCategory::Authentication
    } else {
        FailureCategory::Unknown
    };
    Failure::new(category, format!("ACP error {code}: {message}"))
}
