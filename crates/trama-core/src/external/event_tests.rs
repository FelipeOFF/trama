use serde_json::json;

use super::*;
use crate::external::{
    BackgroundWork, Command, Compaction, CompactionStatus, ConfigCategory, ConfigChoice,
    ConfigChoices, ConfigOption, ConfigValue, ContextUsage, Cost, Diff, DiffChange,
    ExternalSession, ExternalTerminal, ExternalToolCall, Notice, NoticeSeverity, Plan, PlanEntry,
    PlanPriority, PlanStatus, SessionMessage, SessionState, Subagent, TerminalExit, TerminalSize,
    ToolCallLocation, ToolCallSection, ToolCallStatus, ToolKind,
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
            tool_call_id: "toolu_1".into(),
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
            tool_call_id: "toolu_2".into(),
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
            tool_call_id: "toolu_3".into(),
            section: ToolCallSection::Content(text_content("Editei o main.")),
        },
        ExternalEvent::ToolCall(ToolCallPatch {
            kind: Patch::Set(ToolKind::Edit),
            ..ToolCallPatch::new("toolu_3")
        }),
        ExternalEvent::ToolCallContent {
            tool_call_id: "toolu_3".into(),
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
        terminal_id: terminal_id.into(),
        data: data.to_vec(),
    }
}

#[test]
fn terminal_output_pieces_join_byte_by_byte_and_the_patch_changes_only_what_it_brings() {
    let blocks = applied([
        ExternalEvent::Terminal(TerminalPatch {
            command: Patch::Set("cargo test".to_owned()),
            cwd: Patch::Set("/repo".into()),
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
            terminal_id: "term_1".into(),
            command: Some("cargo test".to_owned()),
            cwd: Some("/repo".into()),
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
        content: crate::external::PlanContent::Items { entries },
    }
}

#[test]
fn a_plan_update_replaces_the_plan_with_the_same_id_and_a_removal_takes_it_out() {
    let mut blocks = applied([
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
    ]);

    assert_eq!(
        blocks,
        [
            ContentBlock::External(ExternalBlock::Plan(plan(
                "p1",
                vec![
                    entry("Ler o main", PlanStatus::Completed),
                    entry("Editar o main", PlanStatus::InProgress),
                ]
            ))),
            ContentBlock::External(ExternalBlock::Plan(plan(
                "p2",
                vec![entry("Rodar os testes", PlanStatus::Pending)]
            ))),
        ]
    );
    apply(
        &mut blocks,
        ExternalEvent::PlanRemoved {
            plan_id: "p2".to_owned(),
        },
    );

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
            cwd: Patch::Set("/repo".into()),
            ..SubagentPatch::new("sess_child")
        }),
        ExternalEvent::Subagent(SubagentPatch {
            state: Patch::Set(SessionState::Idle),
            description: Patch::Cleared,
            additional_directories: Patch::Set(vec!["/docs".into()]),
            ..SubagentPatch::new("sess_child")
        }),
    ]);

    assert_eq!(
        blocks,
        [ContentBlock::External(ExternalBlock::Subagent(Subagent {
            session_id: "sess_child".into(),
            title: Some("Revisor".to_owned()),
            description: None,
            state: Some(SessionState::Idle),
            cwd: Some("/repo".into()),
            additional_directories: vec!["/docs".into()],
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
            sender_session_id: Patch::Set("sess_parent".into()),
            recipient_session_id: Patch::Set("sess_child".into()),
            ..SessionMessagePatch::new("sm1")
        }),
        piece("diff do main."),
    ]);

    assert_eq!(
        blocks,
        [ContentBlock::External(ExternalBlock::SessionMessage(
            SessionMessage {
                message_id: "sm1".to_owned(),
                sender_session_id: Some("sess_parent".into()),
                recipient_session_id: Some("sess_child".into()),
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
            terminal_id: "term_1".into(),
        }]),
        chunk(MessageKind::Agent, "m1", "Li o main."),
        ExternalEvent::Title(Some("Ler o main".to_owned())),
        ExternalEvent::Commands(commands.clone()),
        ExternalEvent::ConfigOptions(vec![model.clone()]),
        ExternalEvent::Background(vec![BackgroundWork::Subagent {
            session_id: "sess_child".into(),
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
                session_id: "sess_child".into(),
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
