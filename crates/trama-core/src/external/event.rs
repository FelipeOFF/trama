//! Os eventos externos e como cada um muda os blocos do turno.

use super::{SessionId, TerminalId, ToolCallId};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::PathBuf;

use super::{
    BackgroundWork, Command, Compaction, CompactionStatus, ConfigOption, ContextUsage, Cost,
    ExternalBlock, ExternalContent, ExternalMessage, ExternalSession, ExternalTerminal,
    ExternalToolCall, MessageKind, Notice, Plan, SessionMessage, SessionState, Subagent,
    TerminalExit, TerminalSize, ToolCallLocation, ToolCallSection, ToolCallStatus, ToolKind,
};
use crate::ContentBlock;

/// Uma atualização de um agente externo, já no formato do Trama.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ExternalEvent {
    /// Um pedaço de mensagem, que se junta à mensagem do mesmo id.
    MessageChunk {
        kind: MessageKind,
        message_id: String,
        content: ExternalContent,
    },
    /// Uma mensagem inteira, que substitui o conteúdo da mensagem do mesmo id.
    Message {
        kind: MessageKind,
        message_id: String,
        content: Vec<ExternalContent>,
    },
    /// Cria ou atualiza o card de uma tool call.
    ToolCall(ToolCallPatch),
    /// Uma seção a mais no card da tool call.
    ToolCallContent {
        tool_call_id: ToolCallId,
        section: ToolCallSection,
    },
    /// Cria ou atualiza um terminal do agente.
    Terminal(TerminalPatch),
    /// Bytes a mais na saída do terminal.
    TerminalOutput {
        terminal_id: TerminalId,
        data: Vec<u8>,
    },
    /// Um plano, que substitui o plano do mesmo id.
    Plan(Plan),
    /// O plano saiu.
    PlanRemoved { plan_id: String },
    /// Um aviso, que fica junto dos anteriores.
    Notice(Notice),
    /// Cria ou atualiza uma compactação.
    Compaction(CompactionPatch),
    /// Um pedaço a mais no resumo da compactação.
    CompactionSummary {
        compaction_id: String,
        content: ExternalContent,
    },
    /// Cria ou atualiza um subagente.
    Subagent(SubagentPatch),
    /// Cria ou atualiza uma mensagem entre sessões.
    SessionMessage(SessionMessagePatch),
    /// Um pedaço a mais numa mensagem entre sessões.
    SessionMessageChunk {
        message_id: String,
        content: ExternalContent,
    },
    /// O título da sessão; `None` o limpa.
    Title(Option<String>),
    /// O uso do contexto: as contagens substituem as anteriores, e o custo segue o patch.
    Usage {
        used: u64,
        size: u64,
        cost: Patch<Cost>,
    },
    /// Os comandos que o agente aceita, no lugar dos anteriores.
    Commands(Vec<Command>),
    /// As opções de configuração da sessão, no lugar das anteriores.
    ConfigOptions(Vec<ConfigOption>),
    /// O trabalho em background, no lugar do anterior.
    Background(Vec<BackgroundWork>),
}

/// A mudança de um campo num patch do agente.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Patch<T> {
    /// O campo não veio: fica como está.
    #[default]
    Unchanged,
    /// O campo veio `null`: volta ao valor padrão.
    Cleared,
    /// O campo veio com valor, que substitui o anterior.
    Set(T),
}

impl<T> Patch<T> {
    fn apply_to<S: Default + From<T>>(self, slot: &mut S) {
        match self {
            Self::Unchanged => {}
            Self::Cleared => *slot = S::default(),
            Self::Set(value) => *slot = value.into(),
        }
    }
}

/// O patch de um card de tool call. Card novo começa nos valores padrão do protocolo.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolCallPatch {
    pub tool_call_id: ToolCallId,
    pub name: Patch<String>,
    pub title: Patch<String>,
    pub kind: Patch<ToolKind>,
    pub status: Patch<ToolCallStatus>,
    pub locations: Patch<Vec<ToolCallLocation>>,
    pub raw_input: Patch<Value>,
    pub raw_output: Patch<Value>,
    /// Substitui as seções inteiras.
    pub sections: Patch<Vec<ToolCallSection>>,
}

impl ToolCallPatch {
    /// Um patch que não muda nada no card `tool_call_id`.
    pub fn new(tool_call_id: impl Into<ToolCallId>) -> Self {
        Self {
            tool_call_id: tool_call_id.into(),
            name: Patch::Unchanged,
            title: Patch::Unchanged,
            kind: Patch::Unchanged,
            status: Patch::Unchanged,
            locations: Patch::Unchanged,
            raw_input: Patch::Unchanged,
            raw_output: Patch::Unchanged,
            sections: Patch::Unchanged,
        }
    }
}

/// O patch de um terminal do agente.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalPatch {
    pub terminal_id: TerminalId,
    pub command: Patch<String>,
    pub cwd: Patch<PathBuf>,
    /// Substitui a saída inteira.
    pub output: Patch<Vec<u8>>,
    pub exit_status: Patch<TerminalExit>,
    pub size: Patch<TerminalSize>,
}

impl TerminalPatch {
    /// Um patch que não muda nada no terminal `terminal_id`.
    pub fn new(terminal_id: impl Into<TerminalId>) -> Self {
        Self {
            terminal_id: terminal_id.into(),
            command: Patch::Unchanged,
            cwd: Patch::Unchanged,
            output: Patch::Unchanged,
            exit_status: Patch::Unchanged,
            size: Patch::Unchanged,
        }
    }
}

/// O patch de uma compactação. O status vem sempre.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompactionPatch {
    pub compaction_id: String,
    pub status: CompactionStatus,
    /// Substitui o resumo inteiro.
    pub summary: Patch<Vec<ExternalContent>>,
    pub error: Patch<String>,
}

/// O patch de um subagente.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubagentPatch {
    pub session_id: SessionId,
    pub title: Patch<String>,
    pub description: Patch<String>,
    pub state: Patch<SessionState>,
    pub cwd: Patch<PathBuf>,
    pub additional_directories: Patch<Vec<PathBuf>>,
}

impl SubagentPatch {
    /// Um patch que não muda nada no subagente `session_id`.
    pub fn new(session_id: impl Into<SessionId>) -> Self {
        Self {
            session_id: session_id.into(),
            title: Patch::Unchanged,
            description: Patch::Unchanged,
            state: Patch::Unchanged,
            cwd: Patch::Unchanged,
            additional_directories: Patch::Unchanged,
        }
    }
}

/// O patch de uma mensagem entre sessões.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionMessagePatch {
    pub message_id: String,
    pub sender_session_id: Patch<SessionId>,
    pub recipient_session_id: Patch<SessionId>,
    /// Substitui o conteúdo inteiro.
    pub content: Patch<Vec<ExternalContent>>,
}

impl SessionMessagePatch {
    /// Um patch que não muda nada na mensagem `message_id`.
    pub fn new(message_id: impl Into<String>) -> Self {
        Self {
            message_id: message_id.into(),
            sender_session_id: Patch::Unchanged,
            recipient_session_id: Patch::Unchanged,
            content: Patch::Unchanged,
        }
    }
}

/// Aplica o evento aos blocos da mensagem do turno.
pub fn apply(blocks: &mut Vec<ContentBlock>, event: ExternalEvent) {
    match event {
        ExternalEvent::MessageChunk {
            kind,
            message_id,
            content,
        } => {
            let message = message(blocks, kind, message_id);
            push_joined(&mut message.content, content);
        }
        ExternalEvent::Message {
            kind,
            message_id,
            content,
        } => message(blocks, kind, message_id).content = content,
        ExternalEvent::ToolCall(patch) => {
            let card = tool_call(blocks, patch.tool_call_id);
            patch.name.apply_to(&mut card.name);
            patch.title.apply_to(&mut card.title);
            patch.kind.apply_to(&mut card.kind);
            patch.status.apply_to(&mut card.status);
            patch.locations.apply_to(&mut card.locations);
            patch.raw_input.apply_to(&mut card.raw_input);
            patch.raw_output.apply_to(&mut card.raw_output);
            patch.sections.apply_to(&mut card.sections);
        }
        ExternalEvent::ToolCallContent {
            tool_call_id,
            section,
        } => tool_call(blocks, tool_call_id).sections.push(section),
        ExternalEvent::Terminal(patch) => {
            let terminal = terminal(blocks, patch.terminal_id);
            patch.command.apply_to(&mut terminal.command);
            patch.cwd.apply_to(&mut terminal.cwd);
            patch.output.apply_to(&mut terminal.output);
            patch.exit_status.apply_to(&mut terminal.exit_status);
            patch.size.apply_to(&mut terminal.size);
        }
        ExternalEvent::TerminalOutput { terminal_id, data } => {
            terminal(blocks, terminal_id).output.extend_from_slice(&data);
        }
        ExternalEvent::Plan(plan) => {
            let plan_id = plan.plan_id.clone();
            let stored = entry(
                blocks,
                |block| match block {
                    ExternalBlock::Plan(plan) => Some(plan),
                    _ => None,
                },
                |stored| stored.plan_id == plan_id,
                || ExternalBlock::Plan(plan.clone()),
            );
            *stored = plan;
        }
        ExternalEvent::PlanRemoved { plan_id } => blocks.retain(|block| {
            !matches!(block, ContentBlock::External(ExternalBlock::Plan(plan)) if plan.plan_id == plan_id)
        }),
        ExternalEvent::Notice(notice) => {
            blocks.push(ContentBlock::External(ExternalBlock::Notice(notice)));
        }
        ExternalEvent::Compaction(patch) => {
            let compaction = compaction(blocks, patch.compaction_id);
            compaction.status = patch.status;
            patch.summary.apply_to(&mut compaction.summary);
            patch.error.apply_to(&mut compaction.error);
        }
        ExternalEvent::CompactionSummary {
            compaction_id,
            content,
        } => push_joined(&mut compaction(blocks, compaction_id).summary, content),
        event => apply_session_event(blocks, event),
    }
}

fn apply_session_event(blocks: &mut Vec<ContentBlock>, event: ExternalEvent) {
    match event {
        ExternalEvent::Subagent(patch) => {
            let subagent = subagent(blocks, patch.session_id);
            patch.title.apply_to(&mut subagent.title);
            patch.description.apply_to(&mut subagent.description);
            patch.state.apply_to(&mut subagent.state);
            patch.cwd.apply_to(&mut subagent.cwd);
            patch
                .additional_directories
                .apply_to(&mut subagent.additional_directories);
        }
        ExternalEvent::SessionMessage(patch) => {
            let message = session_message(blocks, patch.message_id);
            patch
                .sender_session_id
                .apply_to(&mut message.sender_session_id);
            patch
                .recipient_session_id
                .apply_to(&mut message.recipient_session_id);
            patch.content.apply_to(&mut message.content);
        }
        ExternalEvent::SessionMessageChunk {
            message_id,
            content,
        } => push_joined(&mut session_message(blocks, message_id).content, content),
        ExternalEvent::Title(title) => session(blocks).title = title,
        ExternalEvent::Usage { used, size, cost } => {
            let usage = &mut session(blocks).usage;
            let mut previous_cost = usage.take().and_then(|usage| usage.cost);
            cost.apply_to(&mut previous_cost);
            *usage = Some(ContextUsage {
                used,
                size,
                cost: previous_cost,
            });
        }
        ExternalEvent::Commands(commands) => session(blocks).commands = commands,
        ExternalEvent::ConfigOptions(options) => session(blocks).config_options = options,
        ExternalEvent::Background(work) => session(blocks).background = work,
        _ => unreachable!("content events are handled before session events"),
    }
}

/// O item de `blocks` que `is` reconhece, criado por `create` no fim se ainda não existe.
fn entry<T>(
    blocks: &mut Vec<ContentBlock>,
    as_item: fn(&mut ExternalBlock) -> Option<&mut T>,
    is: impl Fn(&T) -> bool,
    create: impl FnOnce() -> ExternalBlock,
) -> &mut T {
    let found = blocks.iter_mut().position(|block| match block {
        ContentBlock::External(external) => as_item(external).is_some_and(|item| is(item)),
        _ => false,
    });
    let index = found.unwrap_or_else(|| {
        blocks.push(ContentBlock::External(create()));
        blocks.len() - 1
    });
    // O projetor e o construtor internos reconhecem a mesma variante.
    #[expect(clippy::expect_used)]
    let item = match &mut blocks[index] {
        ContentBlock::External(external) => as_item(external),
        _ => None,
    }
    .expect("o índice aponta o item reconhecido ou o recém-criado");
    item
}

/// A mensagem `message_id` de `kind`, criada vazia se ainda não existe.
fn message(
    blocks: &mut Vec<ContentBlock>,
    kind: MessageKind,
    message_id: String,
) -> &mut ExternalMessage {
    entry(
        blocks,
        |block| match block {
            ExternalBlock::Message(message) => Some(message),
            _ => None,
        },
        |message| message.kind == kind && message.message_id == message_id,
        || {
            ExternalBlock::Message(ExternalMessage {
                kind,
                message_id: message_id.clone(),
                content: Vec::new(),
            })
        },
    )
}

/// O card `tool_call_id`, criado nos valores padrão se ainda não existe.
fn tool_call(blocks: &mut Vec<ContentBlock>, tool_call_id: ToolCallId) -> &mut ExternalToolCall {
    entry(
        blocks,
        |block| match block {
            ExternalBlock::ToolCall(card) => Some(card),
            _ => None,
        },
        |card| card.tool_call_id == tool_call_id,
        || ExternalBlock::ToolCall(ExternalToolCall::new(tool_call_id.clone())),
    )
}

/// O terminal `terminal_id`, criado sem nada conhecido se ainda não existe.
fn terminal(blocks: &mut Vec<ContentBlock>, terminal_id: TerminalId) -> &mut ExternalTerminal {
    entry(
        blocks,
        |block| match block {
            ExternalBlock::Terminal(terminal) => Some(terminal),
            _ => None,
        },
        |terminal| terminal.terminal_id == terminal_id,
        || ExternalBlock::Terminal(ExternalTerminal::new(terminal_id.clone())),
    )
}

/// A compactação `compaction_id`, criada em andamento se ainda não existe.
fn compaction(blocks: &mut Vec<ContentBlock>, compaction_id: String) -> &mut Compaction {
    entry(
        blocks,
        |block| match block {
            ExternalBlock::Compaction(compaction) => Some(compaction),
            _ => None,
        },
        |compaction| compaction.compaction_id == compaction_id,
        || {
            ExternalBlock::Compaction(Compaction {
                compaction_id: compaction_id.clone(),
                status: CompactionStatus::default(),
                summary: Vec::new(),
                error: None,
            })
        },
    )
}

/// O subagente `session_id`, criado sem nada conhecido se ainda não existe.
fn subagent(blocks: &mut Vec<ContentBlock>, session_id: SessionId) -> &mut Subagent {
    entry(
        blocks,
        |block| match block {
            ExternalBlock::Subagent(subagent) => Some(subagent),
            _ => None,
        },
        |subagent| subagent.session_id == session_id,
        || ExternalBlock::Subagent(Subagent::new(session_id.clone())),
    )
}

/// A mensagem entre sessões `message_id`, criada vazia se ainda não existe.
fn session_message(blocks: &mut Vec<ContentBlock>, message_id: String) -> &mut SessionMessage {
    entry(
        blocks,
        |block| match block {
            ExternalBlock::SessionMessage(message) => Some(message),
            _ => None,
        },
        |message| message.message_id == message_id,
        || ExternalBlock::SessionMessage(SessionMessage::new(message_id.clone())),
    )
}

/// O bloco da sessão, criado vazio se ainda não existe.
fn session(blocks: &mut Vec<ContentBlock>) -> &mut ExternalSession {
    entry(
        blocks,
        |block| match block {
            ExternalBlock::Session(session) => Some(session),
            _ => None,
        },
        |_| true,
        || ExternalBlock::Session(ExternalSession::default()),
    )
}

/// Junta o pedaço ao conteúdo: texto depois de texto continua o mesmo texto.
fn push_joined(content: &mut Vec<ExternalContent>, piece: ExternalContent) {
    match (content.last_mut(), piece) {
        (Some(ExternalContent::Text { text }), ExternalContent::Text { text: more }) => {
            text.push_str(&more);
        }
        (_, piece) => content.push(piece),
    }
}

#[cfg(test)]
#[path = "event_tests.rs"]
mod tests;
