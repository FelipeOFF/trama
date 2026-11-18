//! Os eventos externos e como cada um muda os blocos do turno.

use serde_json::Value;

use super::{
    BackgroundWork, Command, Compaction, CompactionStatus, ConfigOption, ContextUsage, Cost,
    ExternalBlock, ExternalContent, ExternalMessage, ExternalSession, ExternalTerminal,
    ExternalToolCall, MessageKind, Notice, Plan, SessionMessage, SessionState, Subagent,
    TerminalExit, TerminalSize, ToolCallLocation, ToolCallSection, ToolCallStatus, ToolKind,
};
use crate::ContentBlock;

/// Uma atualização de um agente externo, já no formato do Trama.
#[derive(Debug, Clone, PartialEq, Eq)]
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
        tool_call_id: String,
        section: ToolCallSection,
    },
    /// Cria ou atualiza um terminal do agente.
    Terminal(TerminalPatch),
    /// Bytes a mais na saída do terminal.
    TerminalOutput { terminal_id: String, data: Vec<u8> },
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
#[derive(Debug, Clone, PartialEq, Eq, Default)]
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
            Patch::Unchanged => {}
            Patch::Cleared => *slot = S::default(),
            Patch::Set(value) => *slot = value.into(),
        }
    }
}

/// O patch de um card de tool call. Card novo começa nos valores padrão do protocolo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolCallPatch {
    pub tool_call_id: String,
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
    pub fn new(tool_call_id: impl Into<String>) -> Self {
        ToolCallPatch {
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
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalPatch {
    pub terminal_id: String,
    pub command: Patch<String>,
    pub cwd: Patch<String>,
    /// Substitui a saída inteira.
    pub output: Patch<Vec<u8>>,
    pub exit_status: Patch<TerminalExit>,
    pub size: Patch<TerminalSize>,
}

impl TerminalPatch {
    /// Um patch que não muda nada no terminal `terminal_id`.
    pub fn new(terminal_id: impl Into<String>) -> Self {
        TerminalPatch {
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
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompactionPatch {
    pub compaction_id: String,
    pub status: CompactionStatus,
    /// Substitui o resumo inteiro.
    pub summary: Patch<Vec<ExternalContent>>,
    pub error: Patch<String>,
}

/// O patch de um subagente.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubagentPatch {
    pub session_id: String,
    pub title: Patch<String>,
    pub description: Patch<String>,
    pub state: Patch<SessionState>,
    pub cwd: Patch<String>,
    pub additional_directories: Patch<Vec<String>>,
}

impl SubagentPatch {
    /// Um patch que não muda nada no subagente `session_id`.
    pub fn new(session_id: impl Into<String>) -> Self {
        SubagentPatch {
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
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionMessagePatch {
    pub message_id: String,
    pub sender_session_id: Patch<String>,
    pub recipient_session_id: Patch<String>,
    /// Substitui o conteúdo inteiro.
    pub content: Patch<Vec<ExternalContent>>,
}

impl SessionMessagePatch {
    /// Um patch que não muda nada na mensagem `message_id`.
    pub fn new(message_id: impl Into<String>) -> Self {
        SessionMessagePatch {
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
                || {
                    ExternalBlock::Plan(Plan {
                        plan_id: plan_id.clone(),
                        entries: Vec::new(),
                    })
                },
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
            patch.sender_session_id.apply_to(&mut message.sender_session_id);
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
    match &mut blocks[index] {
        ContentBlock::External(external) => as_item(external),
        _ => None,
    }
    .expect("o índice aponta o item reconhecido ou o recém-criado")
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
fn tool_call(blocks: &mut Vec<ContentBlock>, tool_call_id: String) -> &mut ExternalToolCall {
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
fn terminal(blocks: &mut Vec<ContentBlock>, terminal_id: String) -> &mut ExternalTerminal {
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
fn subagent(blocks: &mut Vec<ContentBlock>, session_id: String) -> &mut Subagent {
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
mod tests {
    use serde_json::json;

    use super::*;
    use crate::external::{
        BackgroundWork, Command, Compaction, CompactionStatus, ConfigCategory, ConfigChoice,
        ConfigChoices, ConfigOption, ConfigValue, ContextUsage, Cost, Diff, DiffChange,
        ExternalSession, ExternalTerminal, ExternalToolCall, Notice, NoticeSeverity, Plan,
        PlanEntry, PlanPriority, PlanStatus, SessionMessage, SessionState, Subagent, TerminalExit,
        TerminalSize, ToolCallLocation, ToolCallSection, ToolCallStatus, ToolKind,
    };

    fn chunk(kind: MessageKind, message_id: &str, text: &str) -> ExternalEvent {
        ExternalEvent::MessageChunk {
            kind,
            message_id: message_id.to_owned(),
            content: text_content(text),
        }
    }

    fn text_content(text: &str) -> ExternalContent {
        ExternalContent::Text {
            text: text.to_owned(),
        }
    }

    fn message(kind: MessageKind, message_id: &str, content: Vec<ExternalContent>) -> ContentBlock {
        ContentBlock::External(ExternalBlock::Message(ExternalMessage {
            kind,
            message_id: message_id.to_owned(),
            content,
        }))
    }

    fn applied(events: impl IntoIterator<Item = ExternalEvent>) -> Vec<ContentBlock> {
        let mut blocks = Vec::new();
        for event in events {
            apply(&mut blocks, event);
        }
        blocks
    }

    #[test]
    fn a_piece_of_a_message_joins_the_message_with_the_same_id_even_after_another_one() {
        let blocks = applied([
            chunk(MessageKind::Agent, "m1", "Li o "),
            chunk(MessageKind::Agent, "m2", "Pronto."),
            chunk(MessageKind::Agent, "m1", "main."),
        ]);

        assert_eq!(
            blocks,
            [
                message(MessageKind::Agent, "m1", vec![text_content("Li o main.")]),
                message(MessageKind::Agent, "m2", vec![text_content("Pronto.")]),
            ]
        );
    }

    #[test]
    fn a_whole_message_replaces_the_previous_one_with_the_same_id_where_it_was() {
        let blocks = applied([
            chunk(MessageKind::Agent, "m1", "Li o mai"),
            chunk(MessageKind::Agent, "m2", "Pronto."),
            ExternalEvent::Message {
                kind: MessageKind::Agent,
                message_id: "m1".to_owned(),
                content: vec![text_content("Li o main.rs inteiro.")],
            },
            ExternalEvent::Message {
                kind: MessageKind::User,
                message_id: "u1".to_owned(),
                content: vec![text_content("leia o main")],
            },
        ]);

        assert_eq!(
            blocks,
            [
                message(
                    MessageKind::Agent,
                    "m1",
                    vec![text_content("Li o main.rs inteiro.")]
                ),
                message(MessageKind::Agent, "m2", vec![text_content("Pronto.")]),
                message(MessageKind::User, "u1", vec![text_content("leia o main")]),
            ]
        );
    }

    #[test]
    fn a_thought_and_an_answer_with_the_same_id_are_separate_messages() {
        let blocks = applied([
            chunk(MessageKind::Thought, "msg_1", "Vou ler o main."),
            chunk(MessageKind::Agent, "msg_1", "Li o main."),
            chunk(MessageKind::Thought, "msg_1", " Depois os testes."),
        ]);

        assert_eq!(
            blocks,
            [
                message(
                    MessageKind::Thought,
                    "msg_1",
                    vec![text_content("Vou ler o main. Depois os testes.")]
                ),
                message(
                    MessageKind::Agent,
                    "msg_1",
                    vec![text_content("Li o main.")]
                ),
            ]
        );
    }

    fn tool_call(blocks: &[ContentBlock]) -> &ExternalToolCall {
        match blocks {
            [ContentBlock::External(ExternalBlock::ToolCall(card))] => card,
            other => panic!("esperava um card de tool call, veio {other:?}"),
        }
    }

    #[test]
    fn a_tool_call_patch_changes_only_the_fields_it_brings() {
        let blocks = applied([
            ExternalEvent::ToolCall(ToolCallPatch {
                name: Patch::Set("Read".to_owned()),
                title: Patch::Set("Lendo src/main.rs".to_owned()),
                kind: Patch::Set(ToolKind::Read),
                locations: Patch::Set(vec![ToolCallLocation {
                    path: "/repo/src/main.rs".to_owned(),
                    line: Some(1),
                }]),
                raw_input: Patch::Set(json!({ "file_path": "/repo/src/main.rs" })),
                ..ToolCallPatch::new("toolu_1")
            }),
            ExternalEvent::ToolCall(ToolCallPatch {
                status: Patch::Set(ToolCallStatus::Completed),
                raw_output: Patch::Set(json!("fn main() {}")),
                ..ToolCallPatch::new("toolu_1")
            }),
        ]);

        assert_eq!(
            tool_call(&blocks),
            &ExternalToolCall {
                tool_call_id: "toolu_1".to_owned(),
                name: Some("Read".to_owned()),
                title: Some("Lendo src/main.rs".to_owned()),
                kind: ToolKind::Read,
                status: ToolCallStatus::Completed,
                locations: vec![ToolCallLocation {
                    path: "/repo/src/main.rs".to_owned(),
                    line: Some(1),
                }],
                raw_input: Some(json!({ "file_path": "/repo/src/main.rs" })),
                raw_output: Some(json!("fn main() {}")),
                sections: Vec::new(),
            }
        );
    }

    #[test]
    fn a_new_card_starts_at_the_protocol_defaults_and_a_cleared_field_goes_back_to_its_default() {
        let created = applied([ExternalEvent::ToolCall(ToolCallPatch {
            title: Patch::Set("Rodando os testes".to_owned()),
            ..ToolCallPatch::new("toolu_2")
        })]);
        assert_eq!(tool_call(&created).kind, ToolKind::Other);
        assert_eq!(tool_call(&created).status, ToolCallStatus::Pending);

        let mut blocks = created;
        apply(
            &mut blocks,
            ExternalEvent::ToolCall(ToolCallPatch {
                kind: Patch::Set(ToolKind::Execute),
                status: Patch::Set(ToolCallStatus::InProgress),
                raw_input: Patch::Set(json!({ "command": "cargo test" })),
                ..ToolCallPatch::new("toolu_2")
            }),
        );
        apply(
            &mut blocks,
            ExternalEvent::ToolCall(ToolCallPatch {
                title: Patch::Cleared,
                kind: Patch::Cleared,
                status: Patch::Cleared,
                raw_input: Patch::Cleared,
                ..ToolCallPatch::new("toolu_2")
            }),
        );

        assert_eq!(
            tool_call(&blocks),
            &ExternalToolCall {
                tool_call_id: "toolu_2".to_owned(),
                name: None,
                title: None,
                kind: ToolKind::Other,
                status: ToolCallStatus::Pending,
                locations: Vec::new(),
                raw_input: None,
                raw_output: None,
                sections: Vec::new(),
            }
        );
    }

    #[test]
    fn a_piece_of_tool_call_content_adds_a_section_to_the_card_and_opens_it_if_new() {
        let diff = ToolCallSection::Diff(Diff {
            changes: vec![DiffChange::Modify {
                path: "/repo/src/main.rs".to_owned(),
            }],
            patch: Some("diff --git a/repo/src/main.rs b/repo/src/main.rs\n".to_owned()),
        });
        let blocks = applied([
            ExternalEvent::ToolCallContent {
                tool_call_id: "toolu_3".to_owned(),
                section: ToolCallSection::Content(text_content("Editei o main.")),
            },
            ExternalEvent::ToolCall(ToolCallPatch {
                kind: Patch::Set(ToolKind::Edit),
                ..ToolCallPatch::new("toolu_3")
            }),
            ExternalEvent::ToolCallContent {
                tool_call_id: "toolu_3".to_owned(),
                section: diff.clone(),
            },
        ]);

        let card = tool_call(&blocks);
        assert_eq!(card.kind, ToolKind::Edit);
        assert_eq!(
            card.sections,
            [
                ToolCallSection::Content(text_content("Editei o main.")),
                diff
            ]
        );
    }

    fn terminal(blocks: &[ContentBlock]) -> &ExternalTerminal {
        match blocks {
            [ContentBlock::External(ExternalBlock::Terminal(terminal))] => terminal,
            other => panic!("esperava um terminal, veio {other:?}"),
        }
    }

    fn output(terminal_id: &str, data: &[u8]) -> ExternalEvent {
        ExternalEvent::TerminalOutput {
            terminal_id: terminal_id.to_owned(),
            data: data.to_vec(),
        }
    }

    #[test]
    fn terminal_output_pieces_join_byte_by_byte_and_the_patch_changes_only_what_it_brings() {
        let blocks = applied([
            ExternalEvent::Terminal(TerminalPatch {
                command: Patch::Set("cargo test".to_owned()),
                cwd: Patch::Set("/repo".to_owned()),
                size: Patch::Set(TerminalSize { cols: 80, rows: 24 }),
                ..TerminalPatch::new("term_1")
            }),
            output("term_1", b"test result: ok \xe2\x9c"),
            output("term_1", b"\x93\n"),
            ExternalEvent::Terminal(TerminalPatch {
                exit_status: Patch::Set(TerminalExit {
                    exit_code: Some(0),
                    signal: None,
                }),
                ..TerminalPatch::new("term_1")
            }),
        ]);

        assert_eq!(
            terminal(&blocks),
            &ExternalTerminal {
                terminal_id: "term_1".to_owned(),
                command: Some("cargo test".to_owned()),
                cwd: Some("/repo".to_owned()),
                output: "test result: ok \u{2713}\n".as_bytes().to_vec(),
                exit_status: Some(TerminalExit {
                    exit_code: Some(0),
                    signal: None,
                }),
                size: Some(TerminalSize { cols: 80, rows: 24 }),
            }
        );
    }

    #[test]
    fn a_terminal_output_snapshot_replaces_what_came_before() {
        let blocks = applied([
            output("term_2", b"Compiling trama\r"),
            ExternalEvent::Terminal(TerminalPatch {
                output: Patch::Set(b"Finished\n".to_vec()),
                ..TerminalPatch::new("term_2")
            }),
        ]);

        assert_eq!(terminal(&blocks).output, b"Finished\n");
        assert_eq!(terminal(&blocks).command, None);
    }

    fn entry(content: &str, status: PlanStatus) -> PlanEntry {
        PlanEntry {
            content: content.to_owned(),
            priority: PlanPriority::Medium,
            status,
        }
    }

    fn plan(plan_id: &str, entries: Vec<PlanEntry>) -> Plan {
        Plan {
            plan_id: plan_id.to_owned(),
            entries,
        }
    }

    #[test]
    fn a_plan_update_replaces_the_plan_with_the_same_id_and_a_removal_takes_it_out() {
        let blocks = applied([
            ExternalEvent::Plan(plan("p1", vec![entry("Ler o main", PlanStatus::Pending)])),
            ExternalEvent::Plan(plan(
                "p2",
                vec![entry("Rodar os testes", PlanStatus::Pending)],
            )),
            ExternalEvent::Plan(plan(
                "p1",
                vec![
                    entry("Ler o main", PlanStatus::Completed),
                    entry("Editar o main", PlanStatus::InProgress),
                ],
            )),
            ExternalEvent::PlanRemoved {
                plan_id: "p2".to_owned(),
            },
        ]);

        assert_eq!(
            blocks,
            [ContentBlock::External(ExternalBlock::Plan(plan(
                "p1",
                vec![
                    entry("Ler o main", PlanStatus::Completed),
                    entry("Editar o main", PlanStatus::InProgress),
                ]
            )))]
        );
    }

    #[test]
    fn every_notice_stays_in_the_order_it_came() {
        let notice = |severity, title: &str| Notice {
            severity,
            title: title.to_owned(),
            description: None,
        };
        let blocks = applied([
            ExternalEvent::Notice(notice(NoticeSeverity::Warning, "Contexto quase cheio")),
            ExternalEvent::Notice(notice(NoticeSeverity::Warning, "Contexto quase cheio")),
            ExternalEvent::Notice(Notice {
                description: Some("Rode `claude login`.".to_owned()),
                ..notice(NoticeSeverity::Error, "Sessão expirada")
            }),
        ]);

        assert_eq!(
            blocks,
            [
                ContentBlock::External(ExternalBlock::Notice(notice(
                    NoticeSeverity::Warning,
                    "Contexto quase cheio"
                ))),
                ContentBlock::External(ExternalBlock::Notice(notice(
                    NoticeSeverity::Warning,
                    "Contexto quase cheio"
                ))),
                ContentBlock::External(ExternalBlock::Notice(Notice {
                    description: Some("Rode `claude login`.".to_owned()),
                    ..notice(NoticeSeverity::Error, "Sessão expirada")
                })),
            ]
        );
    }

    #[test]
    fn a_compaction_summary_arrives_in_pieces_and_the_update_changes_its_status() {
        let update = |status, error| {
            ExternalEvent::Compaction(CompactionPatch {
                compaction_id: "c1".to_owned(),
                status,
                summary: Patch::Unchanged,
                error,
            })
        };
        let summary = |text: &str| ExternalEvent::CompactionSummary {
            compaction_id: "c1".to_owned(),
            content: text_content(text),
        };
        let blocks = applied([
            update(CompactionStatus::InProgress, Patch::Unchanged),
            summary("Lemos o main "),
            summary("e rodamos os testes."),
            update(
                CompactionStatus::Failed,
                Patch::Set("contexto cheio".to_owned()),
            ),
        ]);

        assert_eq!(
            blocks,
            [ContentBlock::External(ExternalBlock::Compaction(
                Compaction {
                    compaction_id: "c1".to_owned(),
                    status: CompactionStatus::Failed,
                    summary: vec![text_content("Lemos o main e rodamos os testes.")],
                    error: Some("contexto cheio".to_owned()),
                }
            ))]
        );
    }

    #[test]
    fn a_subagent_patch_changes_only_the_fields_it_brings() {
        let blocks = applied([
            ExternalEvent::Subagent(SubagentPatch {
                title: Patch::Set("Revisor".to_owned()),
                description: Patch::Set("Revisa o diff".to_owned()),
                state: Patch::Set(SessionState::Running),
                cwd: Patch::Set("/repo".to_owned()),
                ..SubagentPatch::new("sess_child")
            }),
            ExternalEvent::Subagent(SubagentPatch {
                state: Patch::Set(SessionState::Idle),
                description: Patch::Cleared,
                additional_directories: Patch::Set(vec!["/docs".to_owned()]),
                ..SubagentPatch::new("sess_child")
            }),
        ]);

        assert_eq!(
            blocks,
            [ContentBlock::External(ExternalBlock::Subagent(Subagent {
                session_id: "sess_child".to_owned(),
                title: Some("Revisor".to_owned()),
                description: None,
                state: Some(SessionState::Idle),
                cwd: Some("/repo".to_owned()),
                additional_directories: vec!["/docs".to_owned()],
            }))]
        );
    }

    #[test]
    fn a_message_between_sessions_joins_its_pieces_whether_they_come_before_or_after_the_upsert() {
        let piece = |text: &str| ExternalEvent::SessionMessageChunk {
            message_id: "sm1".to_owned(),
            content: text_content(text),
        };
        let blocks = applied([
            piece("Revise o "),
            ExternalEvent::SessionMessage(SessionMessagePatch {
                sender_session_id: Patch::Set("sess_parent".to_owned()),
                recipient_session_id: Patch::Set("sess_child".to_owned()),
                ..SessionMessagePatch::new("sm1")
            }),
            piece("diff do main."),
        ]);

        assert_eq!(
            blocks,
            [ContentBlock::External(ExternalBlock::SessionMessage(
                SessionMessage {
                    message_id: "sm1".to_owned(),
                    sender_session_id: Some("sess_parent".to_owned()),
                    recipient_session_id: Some("sess_child".to_owned()),
                    content: vec![text_content("Revise o diff do main.")],
                }
            ))]
        );
    }

    fn cost(amount: f64) -> Cost {
        Cost {
            amount: serde_json::Number::from_f64(amount).unwrap(),
            currency: "USD".to_owned(),
        }
    }

    fn usage(used: u64, cost: Patch<Cost>) -> ExternalEvent {
        ExternalEvent::Usage {
            used,
            size: 200_000,
            cost,
        }
    }

    fn session(blocks: &[ContentBlock]) -> &ExternalSession {
        let mut sessions = blocks.iter().filter_map(|block| match block {
            ContentBlock::External(ExternalBlock::Session(session)) => Some(session),
            _ => None,
        });
        let session = sessions.next().expect("esperava o bloco da sessão");
        assert!(sessions.next().is_none(), "a sessão tem um bloco só");
        session
    }

    #[test]
    fn the_session_keeps_the_latest_title_commands_options_and_background_in_one_block() {
        let model = ConfigOption {
            config_id: "model".to_owned(),
            name: "Modelo".to_owned(),
            description: None,
            category: Some(ConfigCategory::Model),
            value: ConfigValue::Select {
                current_value: "opus".to_owned(),
                choices: ConfigChoices::Ungrouped(vec![
                    ConfigChoice {
                        value: "opus".to_owned(),
                        name: "Opus".to_owned(),
                        description: None,
                    },
                    ConfigChoice {
                        value: "sonnet".to_owned(),
                        name: "Sonnet".to_owned(),
                        description: Some("Mais rápido".to_owned()),
                    },
                ]),
            },
        };
        let commands = vec![Command {
            name: "review".to_owned(),
            description: "Revisa o diff".to_owned(),
            input_hint: Some("o que revisar".to_owned()),
        }];
        let blocks = applied([
            ExternalEvent::Title(Some("Primeiro título".to_owned())),
            ExternalEvent::Background(vec![BackgroundWork::Terminal {
                terminal_id: "term_1".to_owned(),
            }]),
            chunk(MessageKind::Agent, "m1", "Li o main."),
            ExternalEvent::Title(Some("Ler o main".to_owned())),
            ExternalEvent::Commands(commands.clone()),
            ExternalEvent::ConfigOptions(vec![model.clone()]),
            ExternalEvent::Background(vec![BackgroundWork::Subagent {
                session_id: "sess_child".to_owned(),
            }]),
        ]);

        assert!(matches!(
            blocks[0],
            ContentBlock::External(ExternalBlock::Session(_))
        ));
        assert_eq!(
            session(&blocks),
            &ExternalSession {
                title: Some("Ler o main".to_owned()),
                usage: None,
                commands,
                config_options: vec![model],
                background: vec![BackgroundWork::Subagent {
                    session_id: "sess_child".to_owned(),
                }],
            }
        );
    }

    #[test]
    fn a_usage_update_replaces_the_counts_and_keeps_the_cost_unless_it_brings_one() {
        let mut blocks = applied([
            usage(1_000, Patch::Set(cost(0.25))),
            usage(5_000, Patch::Unchanged),
        ]);
        assert_eq!(
            session(&blocks).usage,
            Some(ContextUsage {
                used: 5_000,
                size: 200_000,
                cost: Some(cost(0.25)),
            })
        );

        apply(&mut blocks, usage(6_000, Patch::Cleared));
        apply(&mut blocks, ExternalEvent::Title(None));

        assert_eq!(
            session(&blocks).usage,
            Some(ContextUsage {
                used: 6_000,
                size: 200_000,
                cost: None,
            })
        );
        assert_eq!(session(&blocks).title, None);
    }
}
