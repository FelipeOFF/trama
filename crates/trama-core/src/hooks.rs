//! Os eventos de hook do Claude Code, reservados para plugins e skills.
//!
//! O M1 reservou os nomes, com conversão de e para texto, e o M3 acrescentou a regra de qual hook
//! o fim de um turno dispara, com o tipo de erro do `StopFailure`. O motor que dispara os hooks
//! fica para o M4b. A ordem segue a lista de eventos do Claude Code 2.1.325.

use std::fmt;
use std::str::FromStr;

use crate::{FailureCategory, StopReason, TurnState};

/// Um dos 33 momentos nomeados do Claude Code em que um hook pode rodar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum HookEvent {
    /// Antes de uma tool rodar.
    PreToolUse,
    /// Depois de uma tool rodar com sucesso.
    PostToolUse,
    /// Depois de uma tool falhar.
    PostToolUseFailure,
    /// Depois de um lote de tools.
    PostToolBatch,
    /// Quando o agente emite uma notificação.
    Notification,
    /// Quando a pessoa envia um prompt.
    UserPromptSubmit,
    /// Quando um prompt é expandido.
    UserPromptExpansion,
    /// No início da sessão.
    SessionStart,
    /// No fim da sessão.
    SessionEnd,
    /// Quando o agente para.
    Stop,
    /// Quando o agente para por falha.
    StopFailure,
    /// No início de um subagente.
    SubagentStart,
    /// No fim de um subagente.
    SubagentStop,
    /// Antes da compactação do contexto.
    PreCompact,
    /// Depois da compactação do contexto.
    PostCompact,
    /// Antes da troca de modelo.
    PreModelSwitch,
    /// Depois da troca de modelo.
    PostModelSwitch,
    /// Quando uma permissão é pedida.
    PermissionRequest,
    /// Quando uma permissão é negada.
    PermissionDenied,
    /// Na preparação do ambiente.
    Setup,
    /// Quando um colega de equipe fica ocioso.
    TeammateIdle,
    /// Quando uma tarefa é criada.
    TaskCreated,
    /// Quando uma tarefa é concluída.
    TaskCompleted,
    /// Quando o agente pede uma informação à pessoa.
    Elicitation,
    /// Quando a pessoa responde a um pedido de informação.
    ElicitationResult,
    /// Quando a configuração muda.
    ConfigChange,
    /// Quando um worktree é criado.
    WorktreeCreate,
    /// Quando um worktree é removido.
    WorktreeRemove,
    /// Quando instruções são carregadas.
    InstructionsLoaded,
    /// Quando o diretório de trabalho muda.
    CwdChanged,
    /// Quando um arquivo muda.
    FileChanged,
    /// Quando um diretório é adicionado à sessão.
    DirectoryAdded,
    /// Quando uma mensagem é exibida.
    MessageDisplay,
}

/// Um nome de texto que não é um evento de hook do Claude Code.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0:?} não é um evento de hook do Claude Code")]
pub struct UnknownHookEvent(pub String);

impl HookEvent {
    /// Todos os eventos, na ordem da lista do Claude Code.
    pub const ALL: [HookEvent; 33] = [
        HookEvent::PreToolUse,
        HookEvent::PostToolUse,
        HookEvent::PostToolUseFailure,
        HookEvent::PostToolBatch,
        HookEvent::Notification,
        HookEvent::UserPromptSubmit,
        HookEvent::UserPromptExpansion,
        HookEvent::SessionStart,
        HookEvent::SessionEnd,
        HookEvent::Stop,
        HookEvent::StopFailure,
        HookEvent::SubagentStart,
        HookEvent::SubagentStop,
        HookEvent::PreCompact,
        HookEvent::PostCompact,
        HookEvent::PreModelSwitch,
        HookEvent::PostModelSwitch,
        HookEvent::PermissionRequest,
        HookEvent::PermissionDenied,
        HookEvent::Setup,
        HookEvent::TeammateIdle,
        HookEvent::TaskCreated,
        HookEvent::TaskCompleted,
        HookEvent::Elicitation,
        HookEvent::ElicitationResult,
        HookEvent::ConfigChange,
        HookEvent::WorktreeCreate,
        HookEvent::WorktreeRemove,
        HookEvent::InstructionsLoaded,
        HookEvent::CwdChanged,
        HookEvent::FileChanged,
        HookEvent::DirectoryAdded,
        HookEvent::MessageDisplay,
    ];

    /// O nome do evento, igual ao que o Claude Code usa nas configurações de hook.
    pub const fn as_str(self) -> &'static str {
        match self {
            HookEvent::PreToolUse => "PreToolUse",
            HookEvent::PostToolUse => "PostToolUse",
            HookEvent::PostToolUseFailure => "PostToolUseFailure",
            HookEvent::PostToolBatch => "PostToolBatch",
            HookEvent::Notification => "Notification",
            HookEvent::UserPromptSubmit => "UserPromptSubmit",
            HookEvent::UserPromptExpansion => "UserPromptExpansion",
            HookEvent::SessionStart => "SessionStart",
            HookEvent::SessionEnd => "SessionEnd",
            HookEvent::Stop => "Stop",
            HookEvent::StopFailure => "StopFailure",
            HookEvent::SubagentStart => "SubagentStart",
            HookEvent::SubagentStop => "SubagentStop",
            HookEvent::PreCompact => "PreCompact",
            HookEvent::PostCompact => "PostCompact",
            HookEvent::PreModelSwitch => "PreModelSwitch",
            HookEvent::PostModelSwitch => "PostModelSwitch",
            HookEvent::PermissionRequest => "PermissionRequest",
            HookEvent::PermissionDenied => "PermissionDenied",
            HookEvent::Setup => "Setup",
            HookEvent::TeammateIdle => "TeammateIdle",
            HookEvent::TaskCreated => "TaskCreated",
            HookEvent::TaskCompleted => "TaskCompleted",
            HookEvent::Elicitation => "Elicitation",
            HookEvent::ElicitationResult => "ElicitationResult",
            HookEvent::ConfigChange => "ConfigChange",
            HookEvent::WorktreeCreate => "WorktreeCreate",
            HookEvent::WorktreeRemove => "WorktreeRemove",
            HookEvent::InstructionsLoaded => "InstructionsLoaded",
            HookEvent::CwdChanged => "CwdChanged",
            HookEvent::FileChanged => "FileChanged",
            HookEvent::DirectoryAdded => "DirectoryAdded",
            HookEvent::MessageDisplay => "MessageDisplay",
        }
    }
}

impl fmt::Display for HookEvent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for HookEvent {
    type Err = UnknownHookEvent;

    fn from_str(name: &str) -> Result<Self, Self::Err> {
        HookEvent::ALL
            .into_iter()
            .find(|event| event.as_str() == name)
            .ok_or_else(|| UnknownHookEvent(name.to_owned()))
    }
}

/// O tipo de erro que o hook `StopFailure` recebe em `error`, com o nome do Claude Code.
///
/// São só os tipos que o Trama produz; o Claude Code tem outros, ligados à conta dele.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StopFailureError {
    /// O provider limitou o uso.
    RateLimit,
    /// A credencial foi recusada ou não tem permissão.
    AuthenticationFailed,
    /// Saldo ou cota esgotados.
    BillingError,
    /// O provider recusou o pedido como ele foi feito.
    InvalidRequest,
    /// O provider não achou o modelo.
    ModelNotFound,
    /// O provider falhou, demorou ou estava sobrecarregado.
    ServerError,
    /// A resposta bateu no limite de tokens de saída.
    MaxOutputTokens,
    /// Qualquer outra falha.
    Unknown,
}

impl StopFailureError {
    /// O tipo de erro de um turno que falhou com `category` (F09).
    pub const fn for_failure(category: FailureCategory) -> Self {
        use FailureCategory as Category;
        match category {
            Category::RateLimited => StopFailureError::RateLimit,
            Category::Authentication | Category::PermissionDenied => {
                StopFailureError::AuthenticationFailed
            }
            Category::BillingOrQuota => StopFailureError::BillingError,
            Category::NotFound => StopFailureError::ModelNotFound,
            Category::Overloaded | Category::Timeout | Category::ServerError => {
                StopFailureError::ServerError
            }
            Category::PromptTooLong { .. }
            | Category::InvalidRequest
            | Category::InvalidEncryptedContent
            | Category::ContentPolicy
            | Category::Conflict => StopFailureError::InvalidRequest,
            Category::Unknown | Category::Network | Category::Internal => StopFailureError::Unknown,
        }
    }

    /// O nome do tipo, igual ao que o Claude Code põe em `error`.
    pub const fn as_str(self) -> &'static str {
        match self {
            StopFailureError::RateLimit => "rate_limit",
            StopFailureError::AuthenticationFailed => "authentication_failed",
            StopFailureError::BillingError => "billing_error",
            StopFailureError::InvalidRequest => "invalid_request",
            StopFailureError::ModelNotFound => "model_not_found",
            StopFailureError::ServerError => "server_error",
            StopFailureError::MaxOutputTokens => "max_output_tokens",
            StopFailureError::Unknown => "unknown",
        }
    }
}

impl fmt::Display for StopFailureError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// O hook que o fim de um turno dispara (F10).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TurnEndHook {
    /// O turno terminou bem: dispara `Stop`.
    Stop,
    /// O turno falhou, ou bateu no limite de saída: dispara `StopFailure` com o tipo de erro.
    StopFailure(StopFailureError),
}

impl TurnEndHook {
    /// O hook que um turno em `state` dispara.
    ///
    /// Um turno `completed` com `max_tokens` continua `completed`, mas dispara `StopFailure` com
    /// `max_output_tokens`, como no Claude Code. Um turno `failed` dispara `StopFailure` com o
    /// tipo da categoria e os outros `completed` disparam `Stop`. Um turno `cancelled` ou ainda
    /// aberto não dispara nenhum.
    pub const fn for_state(state: &TurnState) -> Option<Self> {
        match state {
            TurnState::Completed {
                stop: StopReason::MaxTokens,
            } => Some(TurnEndHook::StopFailure(StopFailureError::MaxOutputTokens)),
            TurnState::Completed { .. } => Some(TurnEndHook::Stop),
            TurnState::Failed { category, .. } => Some(TurnEndHook::StopFailure(
                StopFailureError::for_failure(*category),
            )),
            TurnState::Cancelled
            | TurnState::Pending
            | TurnState::Streaming
            | TurnState::Waiting { .. } => None,
        }
    }

    /// O evento de hook do Claude Code que este fim dispara.
    pub const fn event(self) -> HookEvent {
        match self {
            TurnEndHook::Stop => HookEvent::Stop,
            TurnEndHook::StopFailure(_) => HookEvent::StopFailure,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;
    use crate::Timestamp;

    /// A lista de eventos do Claude Code 2.1.325, na ordem em que ele a declara.
    const CLAUDE_CODE_EVENTS: [&str; 33] = [
        "PreToolUse",
        "PostToolUse",
        "PostToolUseFailure",
        "PostToolBatch",
        "Notification",
        "UserPromptSubmit",
        "UserPromptExpansion",
        "SessionStart",
        "SessionEnd",
        "Stop",
        "StopFailure",
        "SubagentStart",
        "SubagentStop",
        "PreCompact",
        "PostCompact",
        "PreModelSwitch",
        "PostModelSwitch",
        "PermissionRequest",
        "PermissionDenied",
        "Setup",
        "TeammateIdle",
        "TaskCreated",
        "TaskCompleted",
        "Elicitation",
        "ElicitationResult",
        "ConfigChange",
        "WorktreeCreate",
        "WorktreeRemove",
        "InstructionsLoaded",
        "CwdChanged",
        "FileChanged",
        "DirectoryAdded",
        "MessageDisplay",
    ];

    #[test]
    fn the_names_are_the_claude_code_events_in_order() {
        let names: Vec<&str> = HookEvent::ALL.iter().map(|event| event.as_str()).collect();
        assert_eq!(names, CLAUDE_CODE_EVENTS);
    }

    #[test]
    fn every_event_round_trips_through_its_name() {
        for event in HookEvent::ALL {
            assert_eq!(event.as_str().parse::<HookEvent>(), Ok(event));
            assert_eq!(event.to_string(), event.as_str());
        }
    }

    #[test]
    fn the_thirty_three_events_are_distinct() {
        let names: HashSet<&str> = HookEvent::ALL.iter().map(|event| event.as_str()).collect();
        assert_eq!(names.len(), 33);
    }

    #[test]
    fn each_failure_category_becomes_the_stop_failure_error_of_the_spec_table() {
        use FailureCategory::*;
        // A tabela da spec do M3a (F09).
        let table = [
            (RateLimited, "rate_limit"),
            (Authentication, "authentication_failed"),
            (PermissionDenied, "authentication_failed"),
            (BillingOrQuota, "billing_error"),
            (NotFound, "model_not_found"),
            (Overloaded, "server_error"),
            (Timeout, "server_error"),
            (ServerError, "server_error"),
            (PromptTooLong { tokens: None }, "invalid_request"),
            (InvalidRequest, "invalid_request"),
            (InvalidEncryptedContent, "invalid_request"),
            (ContentPolicy, "invalid_request"),
            (Conflict, "invalid_request"),
            (Unknown, "unknown"),
            (Network, "unknown"),
            (Internal, "unknown"),
        ];
        let covered: HashSet<_> = table.iter().map(|(category, _)| *category).collect();
        assert_eq!(covered, HashSet::from(FailureCategory::ALL));

        for (category, error) in table {
            assert_eq!(
                StopFailureError::for_failure(category).as_str(),
                error,
                "{}",
                category.as_str()
            );
        }
        assert_eq!(
            StopFailureError::for_failure(PromptTooLong {
                tokens: Some(250_000)
            }),
            StopFailureError::InvalidRequest
        );
    }

    fn failed(category: FailureCategory) -> TurnState {
        TurnState::Failed {
            category,
            message: "falhou".to_owned(),
            resume_at: None,
        }
    }

    #[test]
    fn a_turn_that_hit_the_output_limit_stays_completed_but_fires_stop_failure() {
        let state = TurnState::Completed {
            stop: StopReason::MaxTokens,
        };
        assert_eq!(
            TurnEndHook::for_state(&state),
            Some(TurnEndHook::StopFailure(StopFailureError::MaxOutputTokens))
        );
        assert_eq!(
            StopFailureError::MaxOutputTokens.to_string(),
            "max_output_tokens"
        );
    }

    #[test]
    fn the_other_completed_turns_fire_stop() {
        for stop in [
            StopReason::EndTurn,
            StopReason::ToolUse,
            StopReason::StopSequence,
            StopReason::Refusal,
        ] {
            assert_eq!(
                TurnEndHook::for_state(&TurnState::Completed { stop }),
                Some(TurnEndHook::Stop),
                "{}",
                stop.as_str()
            );
        }
    }

    #[test]
    fn a_failed_turn_fires_stop_failure_with_the_error_of_its_category() {
        assert_eq!(
            TurnEndHook::for_state(&failed(FailureCategory::BillingOrQuota)),
            Some(TurnEndHook::StopFailure(StopFailureError::BillingError))
        );
        assert_eq!(
            TurnEndHook::for_state(&failed(FailureCategory::Network)),
            Some(TurnEndHook::StopFailure(StopFailureError::Unknown))
        );
        let limited = TurnState::Failed {
            category: FailureCategory::RateLimited,
            message: "limite".to_owned(),
            resume_at: Some(Timestamp::from_millis(9_000)),
        };
        assert_eq!(
            TurnEndHook::for_state(&limited),
            Some(TurnEndHook::StopFailure(StopFailureError::RateLimit))
        );
    }

    #[test]
    fn a_cancelled_or_open_turn_fires_no_stop_hook() {
        for state in [
            TurnState::Cancelled,
            TurnState::Pending,
            TurnState::Streaming,
            TurnState::Waiting {
                resume_at: Timestamp::from_millis(9_000),
            },
        ] {
            assert_eq!(TurnEndHook::for_state(&state), None, "{}", state.as_str());
        }
    }

    #[test]
    fn each_turn_end_hook_is_its_claude_code_event() {
        assert_eq!(TurnEndHook::Stop.event(), HookEvent::Stop);
        assert_eq!(
            TurnEndHook::StopFailure(StopFailureError::Unknown).event(),
            HookEvent::StopFailure
        );
    }

    #[test]
    fn an_unknown_name_is_refused_with_a_typed_error() {
        assert_eq!(
            "pretooluse".parse::<HookEvent>(),
            Err(UnknownHookEvent("pretooluse".to_owned()))
        );
        assert!("".parse::<HookEvent>().is_err());
    }
}
