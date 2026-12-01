//! O que cada evento faz com a resposta de um hook, como na tabela do Claude Code
//! (`docs/research/m4b-claude-code-hooks.md` §1.2 e §4).

use trama_core::HookEvent;

/// O que o exit 2 faz no evento.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExitTwo {
    /// Bloqueia a ação, com o stderr como motivo.
    Blocks,
    /// Mostra o stderr ao modelo, sem bloquear: a ação já aconteceu.
    Feedback,
    /// Mostra o stderr só à pessoa.
    Warns,
    /// Não muda nada.
    Ignored,
}

pub const fn exit_two(event: HookEvent) -> ExitTwo {
    use HookEvent as E;
    match event {
        E::PreToolUse
        | E::UserPromptSubmit
        | E::UserPromptExpansion
        | E::Stop
        | E::SubagentStop
        | E::TeammateIdle
        | E::TaskCreated
        | E::TaskCompleted
        | E::ConfigChange
        | E::PostToolBatch
        | E::PreCompact
        | E::PreModelSwitch
        | E::Elicitation
        | E::ElicitationResult
        | E::WorktreeCreate
        | E::WorktreeRemove => ExitTwo::Blocks,
        E::PostToolUse | E::PostToolUseFailure => ExitTwo::Feedback,
        E::SubagentStart
        | E::SessionStart
        | E::SessionEnd
        | E::CwdChanged
        | E::FileChanged
        | E::PostCompact
        | E::PostModelSwitch => ExitTwo::Warns,
        E::PermissionRequest
        | E::PermissionDenied
        | E::StopFailure
        | E::Notification
        | E::Setup
        | E::DirectoryAdded
        | E::InstructionsLoaded
        | E::MessageDisplay => ExitTwo::Ignored,
    }
}

/// Se qualquer código diferente de 0 falha a ação, como na criação e na remoção de worktree.
pub const fn any_failure_blocks(event: HookEvent) -> bool {
    matches!(event, HookEvent::WorktreeCreate | HookEvent::WorktreeRemove)
}

/// Se o evento lê o JSON da resposta. Os que só observam descartam tudo.
pub const fn reads_json(event: HookEvent) -> bool {
    !matches!(
        event,
        HookEvent::Setup
            | HookEvent::InstructionsLoaded
            | HookEvent::StopFailure
            | HookEvent::SessionEnd
            | HookEvent::WorktreeRemove
    )
}

/// Se o `continue: false` para o agente no evento.
pub const fn halts(event: HookEvent) -> bool {
    !matches!(
        event,
        HookEvent::Notification
            | HookEvent::SubagentStart
            | HookEvent::MessageDisplay
            | HookEvent::ConfigChange
            | HookEvent::PreCompact
            | HookEvent::PostCompact
            | HookEvent::Elicitation
            | HookEvent::ElicitationResult
            | HookEvent::TaskCreated
    ) && reads_json(event)
}

/// Se o `continue: false` vence o bloqueio de outro hook, em vez de somar com ele.
pub const fn halt_wins(event: HookEvent) -> bool {
    matches!(
        event,
        HookEvent::Stop
            | HookEvent::SubagentStop
            | HookEvent::TeammateIdle
            | HookEvent::TaskCompleted
    )
}

/// Se o `systemMessage` chega à pessoa no evento.
pub const fn shows_message(event: HookEvent) -> bool {
    !matches!(
        event,
        HookEvent::MessageDisplay
            | HookEvent::Notification
            | HookEvent::ConfigChange
            | HookEvent::PreCompact
            | HookEvent::PostCompact
            | HookEvent::Elicitation
            | HookEvent::ElicitationResult
    ) && reads_json(event)
}

/// Se o `additionalContext` do evento chega ao modelo.
pub const fn takes_context(event: HookEvent) -> bool {
    matches!(
        event,
        HookEvent::SessionStart
            | HookEvent::UserPromptSubmit
            | HookEvent::UserPromptExpansion
            | HookEvent::PreToolUse
            | HookEvent::PostToolUse
            | HookEvent::PostToolUseFailure
            | HookEvent::PostToolBatch
            | HookEvent::SubagentStart
            | HookEvent::SubagentStop
            | HookEvent::Stop
            | HookEvent::PostModelSwitch
    )
}

/// O que o texto puro do stdout com exit 0 vira no evento.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Plain {
    /// Contexto do modelo.
    Context,
    /// Instrução para o resumo da compactação.
    Instructions,
    /// Nada.
    Ignored,
}

pub const fn plain(event: HookEvent) -> Plain {
    match event {
        HookEvent::UserPromptSubmit
        | HookEvent::UserPromptExpansion
        | HookEvent::SessionStart
        | HookEvent::PostModelSwitch => Plain::Context,
        HookEvent::PreCompact => Plain::Instructions,
        _ => Plain::Ignored,
    }
}

/// Se o `decision: "block"` do topo do JSON bloqueia no evento.
pub const fn top_decision_blocks(event: HookEvent) -> bool {
    matches!(
        event,
        HookEvent::UserPromptSubmit
            | HookEvent::UserPromptExpansion
            | HookEvent::PostToolBatch
            | HookEvent::Stop
            | HookEvent::SubagentStop
            | HookEvent::ConfigChange
            | HookEvent::PreCompact
            | HookEvent::TeammateIdle
            | HookEvent::TaskCompleted
            | HookEvent::TaskCreated
            | HookEvent::PreModelSwitch
            | HookEvent::Elicitation
            | HookEvent::ElicitationResult
    )
}

/// Se o `hookSpecificOutput` só vale com exit 0.
pub const fn specific_only_on_success(event: HookEvent) -> bool {
    matches!(event, HookEvent::Elicitation | HookEvent::ElicitationResult)
}

/// Se o `onFailure: "block"` vale no evento: um hook que não roda não prende o agente.
pub const fn on_failure_applies(event: HookEvent) -> bool {
    !matches!(
        event,
        HookEvent::Stop
            | HookEvent::SubagentStop
            | HookEvent::TaskCompleted
            | HookEvent::TeammateIdle
    )
}

/// Se o evento confere o `if` dos hooks; nos outros, um hook com `if` nunca roda.
pub const fn checks_condition(event: HookEvent) -> bool {
    matches!(
        event,
        HookEvent::PreToolUse
            | HookEvent::PostToolUse
            | HookEvent::PostToolUseFailure
            | HookEvent::PermissionRequest
            | HookEvent::PermissionDenied
    )
}

/// Se o evento roda hooks `prompt`, como no Claude Code; nos outros, o hook não roda.
pub const fn runs_prompt(event: HookEvent) -> bool {
    matches!(
        event,
        HookEvent::PreToolUse
            | HookEvent::PostToolUse
            | HookEvent::PostToolUseFailure
            | HookEvent::PostToolBatch
            | HookEvent::PermissionRequest
            | HookEvent::PermissionDenied
            | HookEvent::UserPromptSubmit
            | HookEvent::UserPromptExpansion
            | HookEvent::Stop
            | HookEvent::SubagentStop
            | HookEvent::TaskCreated
            | HookEvent::TaskCompleted
            | HookEvent::TeammateIdle
    )
}
