//! As falhas de subir o agente e de falar com ele fora de um turno.

use std::path::PathBuf;

use agent_client_protocol as acp;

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
    /// O agente negociou uma versão do ACP abaixo da v2 (G01).
    #[error(
        "o agente não fala o ACP v2, a versão que o Trama usa: ele escolheu a versão {selected}"
    )]
    UnsupportedProtocol { selected: u16 },
    /// O agente respondeu ao pedido com um erro JSON-RPC.
    #[error("o agente recusou o `{method}`: ACP error {code}: {message}")]
    Rejected {
        method: &'static str,
        code: i32,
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
}

impl Error {
    /// A falha de um pedido `method` que voltou com `error`.
    pub(crate) fn from_acp(method: &'static str, error: acp::Error) -> Self {
        if acp::is_connection_terminated(&error) || acp::is_incoming_transport_closed(&error) {
            return Error::Disconnected { method };
        }
        Error::Rejected {
            method,
            code: error.code.value(),
            message: error.message,
        }
    }
}
