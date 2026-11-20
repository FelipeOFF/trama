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
    pub const ALL: [Self; 33] = [
        Self::PreToolUse,
        Self::PostToolUse,
        Self::PostToolUseFailure,
        Self::PostToolBatch,
        Self::Notification,
        Self::UserPromptSubmit,
        Self::UserPromptExpansion,
        Self::SessionStart,
        Self::SessionEnd,
        Self::Stop,
        Self::StopFailure,
        Self::SubagentStart,
        Self::SubagentStop,
        Self::PreCompact,
        Self::PostCompact,
        Self::PreModelSwitch,
        Self::PostModelSwitch,
        Self::PermissionRequest,
        Self::PermissionDenied,
        Self::Setup,
        Self::TeammateIdle,
        Self::TaskCreated,
        Self::TaskCompleted,
        Self::Elicitation,
        Self::ElicitationResult,
        Self::ConfigChange,
        Self::WorktreeCreate,
        Self::WorktreeRemove,
        Self::InstructionsLoaded,
        Self::CwdChanged,
        Self::FileChanged,
        Self::DirectoryAdded,
        Self::MessageDisplay,
    ];

    /// O nome do evento, igual ao que o Claude Code usa nas configurações de hook.
    pub const fn as_str(self) -> &'static str {
        const NAMES: [&str; 33] = [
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
        NAMES[self as usize]
    }

    /// O campo da entrada que o matcher do evento casa, como o `tool_name` do `PreToolUse`; `None`
    /// num evento sem matcher, em que o matcher de um grupo é ignorado e todo grupo casa.
    pub const fn matcher_field(self) -> Option<&'static str> {
        match self {
            Self::PreToolUse
            | Self::PostToolUse
            | Self::PostToolUseFailure
            | Self::PermissionRequest
            | Self::PermissionDenied => Some("tool_name"),
            Self::SessionStart | Self::ConfigChange | Self::DirectoryAdded => Some("source"),
            Self::Setup | Self::PreCompact | Self::PostCompact => Some("trigger"),
            Self::InstructionsLoaded => Some("load_reason"),
            Self::UserPromptExpansion => Some("command_name"),
            Self::Notification => Some("notification_type"),
            Self::SubagentStart | Self::SubagentStop => Some("agent_type"),
            Self::StopFailure => Some("error"),
            Self::FileChanged => Some("file_path"),
            Self::PreModelSwitch | Self::PostModelSwitch => Some("to_model"),
            Self::Elicitation | Self::ElicitationResult => Some("mcp_server_name"),
            Self::SessionEnd => Some("reason"),
            Self::UserPromptSubmit
            | Self::MessageDisplay
            | Self::PostToolBatch
            | Self::TaskCreated
            | Self::TaskCompleted
            | Self::Stop
            | Self::TeammateIdle
            | Self::CwdChanged
            | Self::WorktreeCreate
            | Self::WorktreeRemove => None,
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
        Self::ALL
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
            Category::RateLimited => Self::RateLimit,
            Category::Authentication | Category::PermissionDenied => Self::AuthenticationFailed,
            Category::BillingOrQuota => Self::BillingError,
            Category::NotFound => Self::ModelNotFound,
            Category::Overloaded | Category::Timeout | Category::ServerError => Self::ServerError,
            Category::PromptTooLong { .. }
            | Category::InvalidRequest
            | Category::InvalidEncryptedContent
            | Category::ContentPolicy
            | Category::Conflict => Self::InvalidRequest,
            Category::Unknown | Category::Network | Category::Internal => Self::Unknown,
        }
    }

    /// O nome do tipo, igual ao que o Claude Code põe em `error`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::RateLimit => "rate_limit",
            Self::AuthenticationFailed => "authentication_failed",
            Self::BillingError => "billing_error",
            Self::InvalidRequest => "invalid_request",
            Self::ModelNotFound => "model_not_found",
            Self::ServerError => "server_error",
            Self::MaxOutputTokens => "max_output_tokens",
            Self::Unknown => "unknown",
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
            } => Some(Self::StopFailure(StopFailureError::MaxOutputTokens)),
            TurnState::Completed { .. } => Some(Self::Stop),
            TurnState::Failed { category, .. } => {
                Some(Self::StopFailure(StopFailureError::for_failure(*category)))
            }
            TurnState::Cancelled
            | TurnState::Pending
            | TurnState::Streaming
            | TurnState::Waiting { .. } => None,
        }
    }

    /// O evento de hook do Claude Code que este fim dispara.
    pub const fn event(self) -> HookEvent {
        match self {
            Self::Stop => HookEvent::Stop,
            Self::StopFailure(_) => HookEvent::StopFailure,
        }
    }
}

#[cfg(test)]
#[path = "hooks_tests.rs"]
mod tests;
