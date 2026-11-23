//! O que as settings decidem da compactação da thread: o método (H25), o pedido de resumo (J35) e
//! o gatilho antes do limiar de contexto longo (J42).

use std::sync::Arc;

use serde::Deserialize;
use trama_llm::credentials::Credentials;

use super::jev::{self, Jev, JevSettings};
use crate::{Settings, SettingsError};

/// A setting do método da compactação da thread: `reference`, o padrão, ou `jev`.
pub const METHOD_SETTING: &str = "compaction.method";

/// A setting do pedido de resumo nos providers sem compactação nativa (J35): `conversation`, o
/// padrão, ou `transcript`.
pub const SUMMARY_REQUEST_SETTING: &str = "compaction.summary_request";

/// A setting que compacta a thread antes de um request passar do limiar de contexto longo do
/// preço do modelo (J42), desligada por padrão.
pub const AVOID_LONG_CONTEXT_SETTING: &str = "compaction.avoid_long_context";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum MethodName {
    #[default]
    Reference,
    Jev,
}

/// Como o resumo pede ao modelo, nos providers sem compactação nativa (J35).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SummaryRequest {
    /// Continua a conversa da rodada, com o mesmo prefixo e o marcador de cache, quando o cache
    /// está quente; senão, o transcript.
    #[default]
    Conversation,
    /// Sempre o transcript em texto numa mensagem só.
    Transcript,
}

/// O que as settings decidem da compactação da thread.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CompactionSettings {
    /// Os parâmetros do Jev, quando ele é o método.
    jev: Option<Box<JevSettings>>,
    /// A [`SUMMARY_REQUEST_SETTING`].
    pub summary_request: SummaryRequest,
    /// A [`AVOID_LONG_CONTEXT_SETTING`].
    pub avoid_long_context: bool,
}

impl CompactionSettings {
    /// O método e os parâmetros do Jev; um valor que não serve é recusado com a chave dele.
    pub fn read(settings: &Settings) -> Result<Self, SettingsError> {
        let method: MethodName = settings.get(METHOD_SETTING)?.unwrap_or_default();
        let jev = jev::read_settings(settings)?;
        Ok(Self {
            jev: (method == MethodName::Jev).then(|| Box::new(jev)),
            summary_request: settings.get(SUMMARY_REQUEST_SETTING)?.unwrap_or_default(),
            avoid_long_context: settings.get(AVOID_LONG_CONTEXT_SETTING)?.unwrap_or(false),
        })
    }

    /// O Jev, quando as settings o escolhem, com a chave das credenciais.
    pub fn jev(&self, credentials: Arc<Credentials>) -> Option<Jev> {
        self.jev
            .as_deref()
            .map(|settings| Jev::new(settings.clone(), credentials))
    }
}
