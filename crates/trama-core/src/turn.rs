//! Turnos: um ciclo de prompt e resposta dentro de uma thread.
//!
//! Um turno tem seis estados. `pending`, `streaming` e `waiting` são abertos; `completed`,
//! `cancelled` e `failed` são finais e não mudam mais.

use std::str::FromStr;

use crate::names::{self, UnknownName};
use crate::{RunnerId, ThreadId, Timestamp, TurnId};

/// Por que o modelo parou num turno concluído.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StopReason {
    /// O modelo terminou a resposta.
    EndTurn,
    /// A resposta bateu no limite de tokens.
    MaxTokens,
    /// O modelo parou para chamar uma tool.
    ToolUse,
    /// A resposta encontrou uma sequência de parada.
    StopSequence,
    /// O modelo recusou responder.
    Refusal,
}

/// A categoria da falha de um turno.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FailureCategory {
    /// O provider limitou o uso.
    RateLimited,
    /// O provider estava sobrecarregado.
    Overloaded,
    /// A autenticação com o provider falhou.
    Auth,
    /// O provider recusou a requisição.
    InvalidRequest,
    /// O prompt passou da janela de contexto.
    PromptTooLong,
    /// A rede falhou.
    Network,
    /// Erro interno do Trama.
    Internal,
}

impl StopReason {
    /// Todos os motivos de parada.
    pub const ALL: [StopReason; 5] = [
        StopReason::EndTurn,
        StopReason::MaxTokens,
        StopReason::ToolUse,
        StopReason::StopSequence,
        StopReason::Refusal,
    ];

    /// O nome do motivo, como ele fica gravado.
    pub const fn as_str(self) -> &'static str {
        match self {
            StopReason::EndTurn => "end_turn",
            StopReason::MaxTokens => "max_tokens",
            StopReason::ToolUse => "tool_use",
            StopReason::StopSequence => "stop_sequence",
            StopReason::Refusal => "refusal",
        }
    }
}

impl FromStr for StopReason {
    type Err = UnknownName;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        names::parse(&Self::ALL, Self::as_str, "StopReason", text)
    }
}

impl FailureCategory {
    /// Todas as categorias de falha.
    pub const ALL: [FailureCategory; 7] = [
        FailureCategory::RateLimited,
        FailureCategory::Overloaded,
        FailureCategory::Auth,
        FailureCategory::InvalidRequest,
        FailureCategory::PromptTooLong,
        FailureCategory::Network,
        FailureCategory::Internal,
    ];

    /// O nome da categoria, como ela fica gravada.
    pub const fn as_str(self) -> &'static str {
        match self {
            FailureCategory::RateLimited => "rate_limited",
            FailureCategory::Overloaded => "overloaded",
            FailureCategory::Auth => "auth",
            FailureCategory::InvalidRequest => "invalid_request",
            FailureCategory::PromptTooLong => "prompt_too_long",
            FailureCategory::Network => "network",
            FailureCategory::Internal => "internal",
        }
    }
}

impl FromStr for FailureCategory {
    type Err = UnknownName;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        names::parse(&Self::ALL, Self::as_str, "FailureCategory", text)
    }
}

/// O estado de um turno.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TurnState {
    /// Criado, esperando o runner começar.
    Pending,
    /// O modelo está respondendo.
    Streaming,
    /// Parado por limite de uso, até o horário de volta.
    Waiting {
        /// Quando o limite volta.
        resume_at: Timestamp,
    },
    /// Concluído, com o motivo de parada.
    Completed {
        /// Por que o modelo parou.
        stop: StopReason,
    },
    /// Cancelado.
    Cancelled,
    /// Falhou, com a categoria, a mensagem e, num limite de uso, o horário de volta.
    Failed {
        /// A categoria da falha.
        category: FailureCategory,
        /// A mensagem da falha.
        message: String,
        /// Quando o limite volta, se a falha foi um limite de uso com horário.
        resume_at: Option<Timestamp>,
    },
}

/// Uma transição de estado que o turno não permite.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("um turno em {from} não pode passar para {to}")]
pub struct InvalidTransition {
    /// O estado atual.
    pub from: &'static str,
    /// O estado pedido.
    pub to: &'static str,
}

impl TurnState {
    /// O nome do estado, como ele fica gravado.
    ///
    /// Não há `FromStr`: os dados de `waiting`, `completed` e `failed` vêm de outras colunas.
    pub const fn as_str(&self) -> &'static str {
        match self {
            TurnState::Pending => "pending",
            TurnState::Streaming => "streaming",
            TurnState::Waiting { .. } => "waiting",
            TurnState::Completed { .. } => "completed",
            TurnState::Cancelled => "cancelled",
            TurnState::Failed { .. } => "failed",
        }
    }

    /// Se o turno ainda está aberto: `pending`, `streaming` ou `waiting`.
    pub const fn is_open(&self) -> bool {
        matches!(
            self,
            TurnState::Pending | TurnState::Streaming | TurnState::Waiting { .. }
        )
    }

    /// Se o estado é final: `completed`, `cancelled` ou `failed`.
    pub const fn is_final(&self) -> bool {
        !self.is_open()
    }

    /// O estado de um turno depois que o provider avisa que um limite de uso acabou.
    ///
    /// Com horário de volta e retomada automática ligada, o turno espera em `waiting` até esse
    /// horário. Sem horário de volta, falha com `rate_limited`. Com a retomada desligada, falha
    /// com `rate_limited` e guarda o horário de volta.
    pub fn after_usage_limit(
        resume_at: Option<Timestamp>,
        auto_resume: bool,
        message: String,
    ) -> TurnState {
        match resume_at {
            Some(resume_at) if auto_resume => TurnState::Waiting { resume_at },
            resume_at => TurnState::Failed {
                category: FailureCategory::RateLimited,
                message,
                resume_at,
            },
        }
    }

    /// Confere se o turno pode passar deste estado para `next`.
    ///
    /// De `pending`: `streaming`, `waiting`, `cancelled` ou `failed`. De `streaming`: `waiting`,
    /// `completed`, `cancelled` ou `failed`. De `waiting`: `streaming`, `cancelled` ou `failed`.
    /// Um estado final não muda.
    pub fn check_transition(&self, next: &TurnState) -> Result<(), InvalidTransition> {
        use TurnState::{Cancelled, Completed, Failed, Pending, Streaming, Waiting};
        let allowed = matches!(
            (self, next),
            (
                Pending,
                Streaming | Waiting { .. } | Cancelled | Failed { .. }
            ) | (
                Streaming,
                Waiting { .. } | Completed { .. } | Cancelled | Failed { .. }
            ) | (Waiting { .. }, Streaming | Cancelled | Failed { .. })
        );
        if allowed {
            Ok(())
        } else {
            Err(InvalidTransition {
                from: self.as_str(),
                to: next.as_str(),
            })
        }
    }
}

/// O modelo que executa um turno.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ModelRef {
    /// Id do provider, como `anthropic`.
    pub provider_id: String,
    /// Id do modelo no provider.
    pub model_id: String,
}

/// O uso de tokens de um turno.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TokenUsage {
    /// Tokens de entrada.
    pub input: u64,
    /// Tokens de saída.
    pub output: u64,
    /// Tokens lidos do prompt cache.
    pub cache_read: u64,
    /// Tokens gravados no prompt cache.
    pub cache_write: u64,
}

/// Um ciclo de prompt e resposta de uma thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Turn {
    /// Id do turno.
    pub id: TurnId,
    /// A thread do turno.
    pub thread_id: ThreadId,
    /// A posição do turno na thread, a partir de 0.
    pub index: u32,
    /// O runner que executa o turno.
    pub runner_id: RunnerId,
    /// O modelo do turno.
    pub model: ModelRef,
    /// O estado atual.
    pub state: TurnState,
    /// O uso de tokens, quando o provider informou.
    pub usage: Option<TokenUsage>,
    /// Quando o turno começou.
    pub started_at: Timestamp,
    /// Quando o turno chegou a um estado final.
    pub finished_at: Option<Timestamp>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all() -> [TurnState; 6] {
        [
            TurnState::Pending,
            TurnState::Streaming,
            TurnState::Waiting {
                resume_at: Timestamp::from_millis(5),
            },
            TurnState::Completed {
                stop: StopReason::EndTurn,
            },
            TurnState::Cancelled,
            TurnState::Failed {
                category: FailureCategory::Network,
                message: "falhou".to_owned(),
                resume_at: None,
            },
        ]
    }

    #[test]
    fn the_transitions_are_exactly_the_decided_ones() {
        let allowed = [
            ("pending", "streaming"),
            ("pending", "waiting"),
            ("pending", "cancelled"),
            ("pending", "failed"),
            ("streaming", "waiting"),
            ("streaming", "completed"),
            ("streaming", "cancelled"),
            ("streaming", "failed"),
            ("waiting", "streaming"),
            ("waiting", "cancelled"),
            ("waiting", "failed"),
        ];
        for from in all() {
            for to in all() {
                let expected = allowed.contains(&(from.as_str(), to.as_str()));
                assert_eq!(
                    from.check_transition(&to).is_ok(),
                    expected,
                    "{} -> {}",
                    from.as_str(),
                    to.as_str()
                );
            }
        }
    }

    #[test]
    fn a_final_state_never_changes() {
        for from in all().into_iter().filter(TurnState::is_final) {
            for to in all() {
                assert_eq!(
                    from.check_transition(&to),
                    Err(InvalidTransition {
                        from: from.as_str(),
                        to: to.as_str()
                    })
                );
            }
        }
    }

    #[test]
    fn a_usage_limit_with_a_return_time_waits_until_it_when_auto_resume_is_on() {
        let resume_at = Timestamp::from_millis(9_000);
        assert_eq!(
            TurnState::after_usage_limit(Some(resume_at), true, "limite".to_owned()),
            TurnState::Waiting { resume_at }
        );
    }

    #[test]
    fn a_usage_limit_without_a_return_time_fails_as_rate_limited() {
        for auto_resume in [true, false] {
            assert_eq!(
                TurnState::after_usage_limit(None, auto_resume, "limite".to_owned()),
                TurnState::Failed {
                    category: FailureCategory::RateLimited,
                    message: "limite".to_owned(),
                    resume_at: None,
                }
            );
        }
    }

    #[test]
    fn with_auto_resume_off_a_usage_limit_fails_and_keeps_the_return_time() {
        let resume_at = Timestamp::from_millis(9_000);
        assert_eq!(
            TurnState::after_usage_limit(Some(resume_at), false, "limite".to_owned()),
            TurnState::Failed {
                category: FailureCategory::RateLimited,
                message: "limite".to_owned(),
                resume_at: Some(resume_at),
            }
        );
    }

    #[test]
    fn waiting_resumes_to_streaming_and_can_be_cancelled_or_fail() {
        let waiting = TurnState::Waiting {
            resume_at: Timestamp::from_millis(1),
        };
        assert!(waiting.check_transition(&TurnState::Streaming).is_ok());
        assert!(waiting.check_transition(&TurnState::Cancelled).is_ok());
        assert!(waiting.is_open());
    }

    #[test]
    fn stop_reasons_and_failure_categories_read_back_from_their_stored_names() {
        let stops: Vec<_> = StopReason::ALL
            .into_iter()
            .map(StopReason::as_str)
            .collect();
        assert_eq!(
            stops,
            [
                "end_turn",
                "max_tokens",
                "tool_use",
                "stop_sequence",
                "refusal"
            ]
        );
        let categories: Vec<_> = FailureCategory::ALL
            .into_iter()
            .map(FailureCategory::as_str)
            .collect();
        assert_eq!(
            categories,
            [
                "rate_limited",
                "overloaded",
                "auth",
                "invalid_request",
                "prompt_too_long",
                "network",
                "internal"
            ]
        );
        for stop in StopReason::ALL {
            assert_eq!(stop.as_str().parse::<StopReason>(), Ok(stop));
        }
        for category in FailureCategory::ALL {
            assert_eq!(category.as_str().parse::<FailureCategory>(), Ok(category));
        }
        assert!("timeout".parse::<StopReason>().is_err());
        assert_eq!(
            "cosmic_ray".parse::<FailureCategory>(),
            Err(UnknownName {
                kind: "FailureCategory",
                value: "cosmic_ray".to_owned()
            })
        );
    }

    #[test]
    fn pending_streaming_and_waiting_are_the_open_states() {
        let open: Vec<_> = all()
            .iter()
            .filter(|state| state.is_open())
            .map(TurnState::as_str)
            .collect();
        assert_eq!(open, ["pending", "streaming", "waiting"]);
    }
}
