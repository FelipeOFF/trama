//! O agente do Trama que continua uma thread de um agente ACP do Delta (#194, L127).
//!
//! O `claude-acp` do Delta é o mesmo agente do registry do ACP que o Trama instala como o Claude
//! Agent (`trama_acp::install::AGENT_ID`), e a thread dele continua no Claude Agent. Outro agente
//! continua no agente declarado nas settings com o mesmo id (`agents.<id>`). Sem nenhum dos dois,
//! a thread entra somente leitura, com o motivo no aviso da thread e na recusa do prompt.
//!
//! A thread importada não guarda a sessão do agente no Delta: o primeiro prompt abre uma sessão
//! nova, e o aviso no fim do transcript diz que o agente não viu a conversa antiga.

use std::collections::BTreeSet;

use serde_json::{Value, json};
use trama_core::external::{ExternalEvent, Notice, NoticeSeverity};
use trama_core::{ModelRef, Role, StopReason, Timestamp, TurnState};
use trama_db::{ImportedSegment, ImportedTurn};

use crate::Instance;
use crate::agents::{self, CONFIGURED_MODEL};
use crate::claude_agent;
use crate::settings::{Scope, Settings};

pub use trama_db::ACP_SESSION_NOTICE_KEY as NOTICE_KEY;

/// O nome do Claude Agent nos avisos, como a interface o mostra.
const CLAUDE_AGENT_NAME: &str = "Claude Agent";

/// O provider dos turnos de um agente ACP que o Delta não identificou.
const UNKNOWN_AGENT: &str = "acp";

pub(super) fn provider_id(agent_id: &str) -> &str {
    match agent_id {
        trama_acp::install::AGENT_ID => claude_agent::PROVIDER,
        id => id,
    }
}

/// Os agentes ACP que o Trama roda: o Claude Agent e os declarados nas settings.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AgentMap {
    declared: BTreeSet<String>,
}

impl AgentMap {
    /// Os agentes declarados nas settings da instância, para a prévia, que não abre workspace.
    pub fn load(instance: &Instance) -> Result<Self, super::DeltaImportError> {
        let settings = Settings::load([(Scope::Instance, instance.settings())])?;
        Ok(Self::from_settings(&settings))
    }

    /// Os agentes declarados nas `settings` que valem; uma declaração inválida fica de fora.
    pub fn from_settings(settings: &Settings) -> Self {
        Self::with_declared(
            settings
                .keys(agents::SECTION)
                .into_iter()
                .filter(|id| matches!(agents::declared(settings, id), Ok(Some(_)))),
        )
    }

    /// O Claude Agent e os agentes declarados com estes ids.
    pub fn with_declared(ids: impl IntoIterator<Item = String>) -> Self {
        Self {
            declared: ids.into_iter().collect(),
        }
    }

    /// Como entra a thread do agente `agent_id` do Delta.
    pub fn resolve(&self, agent_id: Option<&str>) -> AcpAgent {
        let trama = match agent_id {
            Some(trama_acp::install::AGENT_ID) => Some(TramaAgent {
                provider: claude_agent::PROVIDER.to_owned(),
                name: CLAUDE_AGENT_NAME.to_owned(),
            }),
            Some(id) if self.declared.contains(id) => Some(TramaAgent {
                provider: id.to_owned(),
                name: id.to_owned(),
            }),
            _ => None,
        };
        let mut agent = AcpAgent {
            agent_id: agent_id.map(str::to_owned),
            trama,
            read_only: None,
        };
        if agent.trama.is_none() {
            agent.read_only = Some(format!(
                "It ran on {} in Delta, and Trama has no equivalent agent, so it can't be \
                 continued here.",
                agent.delta_name()
            ));
        }
        agent
    }
}

/// A thread de um agente ACP do Delta: o id do agente lá e o agente do Trama que a continua.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcpAgent {
    pub agent_id: Option<String>,
    /// O agente, se está declarado e a thread pode continuar.
    pub trama: Option<TramaAgent>,
    /// Motivo gravado na primeira importação, quando a thread entrou somente leitura.
    pub read_only: Option<String>,
}

/// O agente do Trama que continua a thread, numa sessão nova.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TramaAgent {
    /// O id do provider dos turnos, como `claude-agent`.
    pub provider: String,
    /// O nome que a interface mostra.
    pub name: String,
}

impl AcpAgent {
    /// O provider dos turnos importados: o agente do Trama ou, sem ele, o id do agente no Delta.
    pub fn provider(&self) -> &str {
        match (&self.trama, &self.agent_id) {
            (Some(trama), _) => &trama.provider,
            (None, Some(agent_id)) => agent_id,
            (None, None) => UNKNOWN_AGENT,
        }
    }

    fn delta_name(&self) -> &str {
        self.agent_id.as_deref().unwrap_or("an unknown ACP agent")
    }

    pub(super) fn use_stored_refusal(&mut self, read_only: Option<String>) {
        if read_only.is_some() {
            self.trama = None;
        }
        self.read_only = read_only;
    }

    /// O aviso no fim da thread importada: a sessão nova do agente, ou por que ela é somente
    /// leitura.
    pub fn notice(&self) -> Notice {
        match &self.trama {
            Some(TramaAgent { name, .. }) => Notice {
                severity: NoticeSeverity::Warning,
                title: format!("{name} hasn't seen this conversation"),
                description: Some(format!(
                    "This thread was imported from Delta. Your next message starts a new {name} \
                     session with the conversation so far."
                )),
            },
            None => Notice {
                severity: NoticeSeverity::Warning,
                title: "This thread is read-only".to_owned(),
                description: self.read_only.clone(),
            },
        }
    }

    /// O turno do aviso, depois dos turnos importados, no modelo `model` do agente.
    pub fn notice_turn(&self, model: ModelRef, at: Timestamp) -> ImportedTurn {
        let mut content = Vec::new();
        trama_core::external::apply(&mut content, ExternalEvent::Notice(self.notice()));
        ImportedTurn {
            model,
            state: TurnState::Completed {
                stop: StopReason::EndTurn,
            },
            started_at: at,
            finished_at: at,
            segments: vec![ImportedSegment {
                key: NOTICE_KEY.to_owned(),
                role: Role::Assistant,
                content,
                created_at: at,
            }],
        }
    }

    /// O agente em JSON, para o relatório: o id dele no Delta, o agente do Trama que continua a
    /// thread e, sem ele, por que ela entra somente leitura.
    pub fn json(&self) -> Value {
        json!({
            "delta_agent": self.agent_id,
            "trama_agent": self.trama.as_ref().map(|trama| &trama.provider),
            "read_only": self.read_only,
        })
    }

    /// O agente numa frase para a pessoa, no relatório em texto.
    pub fn describe(&self) -> String {
        let delta = self
            .agent_id
            .as_deref()
            .map_or_else(|| "ACP sem id".to_owned(), |id| format!("ACP {id}"));
        match &self.trama {
            Some(trama) => format!(
                "agente {delta} do Delta: continua no {}, numa sessão nova",
                trama.name
            ),
            None if self.read_only.is_some() => {
                format!("agente {delta} do Delta, sem equivalente no Trama: entra somente leitura")
            }
            None => format!("agente {delta} do Delta indisponível nas settings atuais"),
        }
    }
}

/// O modelo dos turnos de uma thread ACP: o agente e o modelo que o Delta guardou da sessão dele,
/// ou o modelo configurado do agente.
pub fn model(agent: &AcpAgent, model: Option<String>) -> ModelRef {
    ModelRef::new(
        agent.provider(),
        model
            .filter(|model| !model.trim().is_empty())
            .unwrap_or_else(|| CONFIGURED_MODEL.to_owned()),
    )
}
