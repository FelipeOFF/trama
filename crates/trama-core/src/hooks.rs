//! Os eventos de hook do Claude Code, reservados para plugins e skills.
//!
//! O M1 só reserva os nomes, com conversão de e para texto. O motor que dispara os hooks fica
//! para o M4b. A ordem segue a lista de eventos do Claude Code 2.1.325.

use std::fmt;
use std::str::FromStr;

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

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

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
    fn an_unknown_name_is_refused_with_a_typed_error() {
        assert_eq!(
            "pretooluse".parse::<HookEvent>(),
            Err(UnknownHookEvent("pretooluse".to_owned()))
        );
        assert!("".parse::<HookEvent>().is_err());
    }
}
