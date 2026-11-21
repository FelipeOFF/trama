//! O aviso de um hook que mudou o turno (I19 do grill do M4b).
//!
//! Um bloqueio, um contexto acrescentado, um `systemMessage`, uma reescrita ou uma falha do hook
//! viram um aviso, que fica no transcript, num bloco que o modelo não lê, e sai para quem
//! acompanha o turno. Uma execução calada não deixa aviso.

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::HookEvent;

/// O que um hook mudou no turno, como o transcript guarda e a pessoa vê.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HookNotice {
    /// O evento em que o hook rodou.
    #[serde(serialize_with = "event_name", deserialize_with = "named_event")]
    pub event: HookEvent,
    /// O valor que o matcher viu, como o nome da tool no hook; `None` num evento sem matcher.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
    /// O hook como foi declarado: o comando, com os argumentos.
    pub hook: String,
    /// O que o hook fez.
    pub kind: HookNoticeKind,
    /// O motivo, o contexto, a mensagem, o valor novo ou a falha, já redigido.
    pub text: String,
}

/// O que um hook fez no turno.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HookNoticeKind {
    /// Bloqueou a ação, como uma tool que não roda.
    Blocked,
    /// Acrescentou contexto ao que o modelo lê.
    Context,
    /// Mandou um aviso à pessoa (`systemMessage`).
    Message,
    /// Reescreveu o input ou o resultado de uma tool.
    Rewrote,
    /// Falhou ou passou do tempo, e a ação seguiu.
    Failed,
    /// Pediu para o agente parar (`continue: false`).
    Stopped,
    /// Pediu mais trabalho, e o Trama fechou o turno mesmo assim, como no `Stop` que chegou ao
    /// limite de continuações seguidas.
    Ignored,
    /// Não rodou, por ser de um tipo que o Trama aceita e ainda não roda.
    Skipped,
    /// Começou a rodar, com o `statusMessage` dele. Só sai para quem acompanha o turno, enquanto o
    /// hook roda; o transcript não o guarda.
    Running,
}

#[allow(
    clippy::trivially_copy_pass_by_ref,
    reason = "O `serialize_with` do serde recebe o campo por referência."
)]
fn event_name<S: Serializer>(event: &HookEvent, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(event.as_str())
}

fn named_event<'de, D: Deserializer<'de>>(deserializer: D) -> Result<HookEvent, D::Error> {
    let name = String::deserialize(deserializer)?;
    name.parse().map_err(serde::de::Error::custom)
}

#[cfg(test)]
#[path = "hook_notice_tests.rs"]
mod tests;
