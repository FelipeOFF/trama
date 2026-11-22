#![cfg(test)]

//! Cada `session/update` do agente vira o evento externo correspondente (G03).

use crate::common;

use common::{FakeAgent, Script, collect, session};
use serde_json::{Value, json};
use trama_acp::{CancellationToken, Outcome, TurnEnd, TurnEvent};
use trama_core::external::{
    BackgroundWork, Command, Compaction, CompactionPatch, CompactionStatus, ConfigCategory,
    ConfigChoice, ConfigChoices, ConfigGroup, ConfigOption, ConfigValue, ContextUsage, Cost, Diff,
    DiffChange, ExternalBlock, ExternalContent, ExternalEvent, ExternalSession, ExternalTerminal,
    ExternalToolCall, MessageKind, Notice, NoticeSeverity, Patch, Plan, PlanEntry, PlanPriority,
    PlanStatus, SessionMessage, SessionMessagePatch, SessionState, Subagent, SubagentPatch,
    TerminalExit, TerminalPatch, TerminalSize, ToolCallLocation, ToolCallPatch, ToolCallSection,
    ToolCallStatus, ToolKind,
};
use trama_core::{ContentBlock, StopReason};

/// Roda um turno em que o agente manda `updates` e para com `end_turn`.
async fn turn_with(updates: Vec<Value>) -> Vec<TurnEvent> {
    let mut script = Script::new()
        .handshake()
        .new_session("sess-1")
        .accept_prompt("user-1")
        .running("sess-1");
    for update in updates {
        script = script.update("sess-1", update);
    }
    let fake = FakeAgent::new(script.idle("sess-1", Some("end_turn")));
    let (_agent, session) = session(&fake).await;
    collect(session.prompt("Oi", CancellationToken::new()).unwrap()).await
}

/// Os eventos externos do turno, sem o fim.
fn external(events: &[TurnEvent]) -> Vec<ExternalEvent> {
    events
        .iter()
        .filter_map(|event| match event {
            TurnEvent::External(event) => Some(event.clone()),
            _ => None,
        })
        .collect()
}

/// Os blocos do fim do turno, que precisa ter concluído com `end_turn`.
fn content(events: &[TurnEvent]) -> Vec<ContentBlock> {
    match events.last() {
        Some(TurnEvent::End(TurnEnd {
            outcome: Outcome::Completed {
                stop: StopReason::EndTurn,
            },
            content,
        })) => content.clone(),
        other => panic!("o turno não concluiu com end_turn: {other:?}"),
    }
}

fn text(text: &str) -> ExternalContent {
    ExternalContent::Text {
        text: text.to_owned(),
    }
}

#[tokio::test]
async fn tool_cards_use_portuguese_labels_when_a_provider_reads_them() {
    let events = turn_with(vec![json!({
        "sessionUpdate": "tool_call_update",
        "toolCallId": "call-1",
        "title": "Editar main.rs",
        "status": "completed",
        "content": [{
            "type": "diff",
            "changes": [{"operation": "modify", "path": "/repo/src/main.rs"}],
        }],
    })])
    .await;
    assert_eq!(
        trama_core::external::as_text(&content(&events)).as_ref(),
        [ContentBlock::Text {
            text: "Chamada de ferramenta: Editar main.rs (concluída)\nAlterações:\n```\nmodificado /repo/src/main.rs\n```".into(),
        }],
    );
}

#[tokio::test]
async fn tool_cards_preserve_the_protocol_kind_and_unknown_kinds_fall_back_to_other() {
    let cases = [
        ("read", ToolKind::Read),
        ("edit", ToolKind::Edit),
        ("delete", ToolKind::Delete),
        ("move", ToolKind::Move),
        ("search", ToolKind::Search),
        ("execute", ToolKind::Execute),
        ("think", ToolKind::Think),
        ("fetch", ToolKind::Fetch),
        ("switch_mode", ToolKind::SwitchMode),
        ("future_kind", ToolKind::Other),
    ];
    let events = turn_with(
        cases
            .iter()
            .map(|(wire, _)| {
                json!({"sessionUpdate": "tool_call_update", "toolCallId": wire, "kind": wire})
            })
            .collect(),
    )
    .await;
    let expected_events: Vec<_> = cases
        .iter()
        .map(|(wire, kind)| {
            ExternalEvent::ToolCall(ToolCallPatch {
                kind: Patch::Set(*kind),
                ..ToolCallPatch::new(*wire)
            })
        })
        .collect();
    let expected_content: Vec<_> = cases
        .iter()
        .map(|(wire, kind)| {
            ContentBlock::External(ExternalBlock::ToolCall(ExternalToolCall {
                kind: *kind,
                ..ExternalToolCall::new(*wire)
            }))
        })
        .collect();
    assert_eq!(external(&events), expected_events);
    assert_eq!(content(&events), expected_content);
}

#[tokio::test]
async fn tool_cards_preserve_every_known_status() {
    let cases = [
        ("pending", ToolCallStatus::Pending),
        ("in_progress", ToolCallStatus::InProgress),
        ("paused", ToolCallStatus::Paused),
        ("completed", ToolCallStatus::Completed),
        ("failed", ToolCallStatus::Failed),
        ("cancelled", ToolCallStatus::Cancelled),
    ];
    let events = turn_with(
        cases
            .iter()
            .map(|(wire, _)| {
                json!({"sessionUpdate": "tool_call_update", "toolCallId": wire, "status": wire})
            })
            .collect(),
    )
    .await;
    let expected_events: Vec<_> = cases
        .iter()
        .map(|(wire, status)| {
            ExternalEvent::ToolCall(ToolCallPatch {
                status: Patch::Set(*status),
                ..ToolCallPatch::new(*wire)
            })
        })
        .collect();
    let expected_content: Vec<_> = cases
        .iter()
        .map(|(wire, status)| {
            ContentBlock::External(ExternalBlock::ToolCall(ExternalToolCall {
                status: *status,
                ..ExternalToolCall::new(*wire)
            }))
        })
        .collect();
    assert_eq!(external(&events), expected_events);
    assert_eq!(content(&events), expected_content);
}

#[tokio::test]
async fn a_tool_call_keeps_the_session_reference_to_its_subagent() {
    let events = turn_with(vec![json!({
        "sessionUpdate": "tool_call_content_chunk",
        "toolCallId": "parent-call",
        "content": {"type": "session", "sessionId": "child-1"},
    })])
    .await;
    let section = ToolCallSection::Subagent {
        session_id: "child-1".into(),
    };

    assert_eq!(
        external(&events),
        [ExternalEvent::ToolCallContent {
            tool_call_id: "parent-call".into(),
            section: section.clone(),
        }]
    );
    assert_eq!(
        content(&events),
        [ContentBlock::External(ExternalBlock::ToolCall(
            ExternalToolCall {
                sections: vec![section],
                ..ExternalToolCall::new("parent-call")
            }
        ))]
    );
}

#[tokio::test]
async fn added_deleted_and_copied_files_reach_the_tool_card() {
    let events = turn_with(vec![json!({
        "sessionUpdate": "tool_call_content_chunk",
        "toolCallId": "files",
        "content": {
            "type": "diff",
            "changes": [
                {"operation": "add", "path": "/repo/new.rs"},
                {"operation": "delete", "path": "/repo/old.rs"},
                {"operation": "copy", "oldPath": "/repo/template.rs", "path": "/repo/copy.rs"},
            ],
        },
    })])
    .await;
    let section = ToolCallSection::Diff(Diff {
        changes: vec![
            DiffChange::Add {
                path: "/repo/new.rs".to_owned(),
            },
            DiffChange::Delete {
                path: "/repo/old.rs".to_owned(),
            },
            DiffChange::Copy {
                old_path: "/repo/template.rs".to_owned(),
                path: "/repo/copy.rs".to_owned(),
            },
        ],
        patch: None,
    });
    assert_eq!(
        external(&events),
        [ExternalEvent::ToolCallContent {
            tool_call_id: "files".into(),
            section: section.clone(),
        }]
    );
    assert_eq!(
        content(&events),
        [ContentBlock::External(ExternalBlock::ToolCall(
            ExternalToolCall {
                sections: vec![section],
                ..ExternalToolCall::new("files")
            }
        ))]
    );
}

#[tokio::test]
async fn a_tool_call_becomes_a_card_patched_by_its_id_with_content_diff_and_terminal_sections() {
    let events = turn_with(tool_card_updates()).await;

    let diff = ToolCallSection::Diff(Diff {
        changes: vec![
            DiffChange::Modify {
                path: "/repo/src/main.rs".to_owned(),
            },
            DiffChange::Move {
                old_path: "/repo/a.rs".to_owned(),
                path: "/repo/b.rs".to_owned(),
            },
        ],
        patch: Some("diff --git a/x b/x\n".to_owned()),
    });
    let terminal = ToolCallSection::Terminal {
        terminal_id: "term-1".into(),
    };
    let location = ToolCallLocation {
        path: "/repo/src/main.rs".to_owned(),
        line: Some(3),
    };
    assert_eq!(
        external(&events),
        [
            ExternalEvent::ToolCall(ToolCallPatch {
                name: Patch::Set("Edit".to_owned()),
                title: Patch::Set("Editar main.rs".to_owned()),
                kind: Patch::Set(ToolKind::Edit),
                status: Patch::Set(ToolCallStatus::InProgress),
                locations: Patch::Set(vec![location.clone()]),
                raw_input: Patch::Set(json!({"file": "src/main.rs"})),
                ..ToolCallPatch::new("call-1")
            }),
            ExternalEvent::ToolCallContent {
                tool_call_id: "call-1".into(),
                section: ToolCallSection::Content(text("editado")),
            },
            ExternalEvent::ToolCallContent {
                tool_call_id: "call-1".into(),
                section: diff.clone(),
            },
            ExternalEvent::ToolCallContent {
                tool_call_id: "call-1".into(),
                section: terminal.clone(),
            },
            ExternalEvent::ToolCall(ToolCallPatch {
                status: Patch::Set(ToolCallStatus::Completed),
                raw_input: Patch::Cleared,
                raw_output: Patch::Set(json!({"ok": true})),
                ..ToolCallPatch::new("call-1")
            }),
        ]
    );
    assert_eq!(
        content(&events),
        [ContentBlock::External(ExternalBlock::ToolCall(
            ExternalToolCall {
                name: Some("Edit".to_owned()),
                title: Some("Editar main.rs".to_owned()),
                kind: ToolKind::Edit,
                status: ToolCallStatus::Completed,
                locations: vec![location],
                raw_input: None,
                raw_output: Some(json!({"ok": true})),
                sections: vec![ToolCallSection::Content(text("editado")), diff, terminal],
                ..ExternalToolCall::new("call-1")
            }
        ))]
    );
}

#[tokio::test]
async fn a_terminal_of_the_agent_carries_its_output_decoded_from_base64() {
    let events = turn_with(vec![
        json!({
            "sessionUpdate": "terminal_update",
            "terminalId": "term-1",
            "command": "cargo test",
            "cwd": "/repo",
            "size": {"cols": 80, "rows": 24},
            "output": {"data": "b2sK"},
        }),
        json!({"sessionUpdate": "terminal_output_chunk", "terminalId": "term-1", "data": "//4K"}),
        // Base64 inválido: o pedaço fica de fora, e o turno segue.
        json!({"sessionUpdate": "terminal_output_chunk", "terminalId": "term-1", "data": "@@"}),
        json!({
            "sessionUpdate": "terminal_update",
            "terminalId": "term-1",
            "exitStatus": {"exitCode": 0},
        }),
    ])
    .await;

    let exit = TerminalExit {
        exit_code: Some(0),
        signal: None,
    };
    let size = TerminalSize { cols: 80, rows: 24 };
    assert_eq!(
        external(&events),
        [
            ExternalEvent::Terminal(TerminalPatch {
                command: Patch::Set("cargo test".to_owned()),
                cwd: Patch::Set("/repo".into()),
                output: Patch::Set(b"ok\n".to_vec()),
                size: Patch::Set(size),
                ..TerminalPatch::new("term-1")
            }),
            ExternalEvent::TerminalOutput {
                terminal_id: "term-1".into(),
                data: vec![0xff, 0xfe, b'\n'],
            },
            ExternalEvent::Terminal(TerminalPatch {
                exit_status: Patch::Set(exit.clone()),
                ..TerminalPatch::new("term-1")
            }),
        ]
    );
    assert_eq!(
        content(&events),
        [ContentBlock::External(ExternalBlock::Terminal(
            ExternalTerminal {
                command: Some("cargo test".to_owned()),
                cwd: Some("/repo".into()),
                output: vec![b'o', b'k', b'\n', 0xff, 0xfe, b'\n'],
                exit_status: Some(exit),
                size: Some(size),
                ..ExternalTerminal::new("term-1")
            }
        ))]
    );
}

#[tokio::test]
async fn plans_notices_and_compactions_become_their_events() {
    let events = turn_with(activity_updates()).await;

    let plan = Plan {
        plan_id: "plan-1".to_owned(),
        content: trama_core::external::PlanContent::Items {
            entries: vec![
                PlanEntry {
                    content: "Ler o código".to_owned(),
                    priority: PlanPriority::High,
                    status: PlanStatus::Completed,
                },
                PlanEntry {
                    content: "Escrever o teste".to_owned(),
                    priority: PlanPriority::Medium,
                    status: PlanStatus::InProgress,
                },
            ],
        },
    };
    let warning = Notice {
        severity: NoticeSeverity::Warning,
        title: "Limite perto".to_owned(),
        description: Some("Faltam 10% do uso".to_owned()),
    };
    // Severidade desconhecida vira informação.
    let unknown = Notice {
        severity: NoticeSeverity::Info,
        title: "Oi".to_owned(),
        description: None,
    };
    assert_eq!(
        external(&events),
        [
            ExternalEvent::Plan(plan.clone()),
            ExternalEvent::Plan(Plan {
                plan_id: "plan-2".to_owned(),
                content: trama_core::external::PlanContent::Items {
                    entries: vec![PlanEntry {
                        content: "Rascunho".to_owned(),
                        priority: PlanPriority::Low,
                        status: PlanStatus::Pending,
                    }]
                },
            }),
            ExternalEvent::PlanRemoved {
                plan_id: "plan-2".to_owned(),
            },
            ExternalEvent::Notice(warning.clone()),
            ExternalEvent::Notice(unknown.clone()),
            ExternalEvent::Compaction(CompactionPatch {
                compaction_id: "comp-1".to_owned(),
                status: CompactionStatus::InProgress,
                summary: Patch::Unchanged,
                error: Patch::Unchanged,
            }),
            ExternalEvent::CompactionSummary {
                compaction_id: "comp-1".to_owned(),
                content: text("Resumo"),
            },
            ExternalEvent::Compaction(CompactionPatch {
                compaction_id: "comp-1".to_owned(),
                status: CompactionStatus::Failed,
                summary: Patch::Unchanged,
                error: Patch::Set("sem espaço".to_owned()),
            }),
        ]
    );
    assert_eq!(
        content(&events),
        [
            ContentBlock::External(ExternalBlock::Plan(plan)),
            ContentBlock::External(ExternalBlock::Notice(warning)),
            ContentBlock::External(ExternalBlock::Notice(unknown)),
            ContentBlock::External(ExternalBlock::Compaction(Compaction {
                compaction_id: "comp-1".to_owned(),
                status: CompactionStatus::Failed,
                summary: vec![text("Resumo")],
                error: Some("sem espaço".to_owned()),
            })),
        ]
    );
}

#[tokio::test]
async fn completed_and_cancelled_compactions_keep_their_status_and_summary() {
    for (wire, status) in [
        ("completed", CompactionStatus::Completed),
        ("cancelled", CompactionStatus::Cancelled),
    ] {
        let events = turn_with(vec![json!({
            "sessionUpdate": "compaction_update",
            "compactionId": "finished",
            "status": wire,
            "summary": [{"type": "text", "text": "Resumo final"}],
            "error": null,
        })])
        .await;
        assert_eq!(
            external(&events),
            [ExternalEvent::Compaction(CompactionPatch {
                compaction_id: "finished".to_owned(),
                status,
                summary: Patch::Set(vec![text("Resumo final")]),
                error: Patch::Cleared,
            })]
        );
        assert_eq!(
            content(&events),
            [ContentBlock::External(ExternalBlock::Compaction(
                Compaction {
                    compaction_id: "finished".to_owned(),
                    status,
                    summary: vec![text("Resumo final")],
                    error: None,
                }
            ))]
        );
    }
}

#[tokio::test]
async fn the_state_of_the_session_and_the_background_work_become_their_events() {
    let events = turn_with(session_updates()).await;

    let usage = ContextUsage {
        used: 1500,
        size: 200_000,
        cost: Some(Cost {
            amount: serde_json::Number::from_f64(0.25).unwrap(),
            currency: "USD".to_owned(),
        }),
    };
    let commands = vec![
        Command {
            name: "review".to_owned(),
            description: "Revisa o diff".to_owned(),
            input_hint: None,
        },
        Command {
            name: "plan".to_owned(),
            description: "Planeja".to_owned(),
            input_hint: Some("o que planejar".to_owned()),
        },
    ];
    let options = session_options();
    let background = vec![
        BackgroundWork::Terminal {
            terminal_id: "term-1".into(),
        },
        BackgroundWork::ToolCall {
            tool_call_id: "call-1".into(),
        },
        BackgroundWork::Subagent {
            session_id: "child-1".into(),
        },
    ];
    assert_eq!(
        external(&events),
        [
            ExternalEvent::Title(Some("Corrigir o login".to_owned())),
            ExternalEvent::Usage {
                used: 1200,
                size: 200_000,
                cost: Patch::Set(Cost {
                    amount: serde_json::Number::from_f64(0.25).unwrap(),
                    currency: "USD".to_owned(),
                }),
            },
            ExternalEvent::Usage {
                used: 1500,
                size: 200_000,
                cost: Patch::Unchanged,
            },
            ExternalEvent::Commands(commands.clone()),
            ExternalEvent::ConfigOptions(options.clone()),
            ExternalEvent::Background(background.clone()),
        ]
    );
    assert_eq!(
        content(&events),
        [ContentBlock::External(ExternalBlock::Session(
            ExternalSession {
                title: Some("Corrigir o login".to_owned()),
                usage: Some(usage),
                commands,
                config_options: options,
                background,
            }
        ))]
    );
}

#[tokio::test]
async fn the_work_that_goes_on_after_the_turn_arrives_before_the_end() {
    let fake = FakeAgent::new(
        Script::new()
            .handshake()
            .new_session("sess-1")
            .accept_prompt("user-1")
            .running("sess-1")
            .update(
                "sess-1",
                json!({
                    "sessionUpdate": "state_update",
                    "state": "idle",
                    "stopReason": "end_turn",
                    "background": [{"type": "terminal", "terminalId": "term-1"}],
                }),
            ),
    );
    let (_agent, session) = session(&fake).await;

    let events = collect(session.prompt("Oi", CancellationToken::new()).unwrap()).await;

    let background = vec![BackgroundWork::Terminal {
        terminal_id: "term-1".into(),
    }];
    assert_eq!(
        events,
        [
            TurnEvent::External(ExternalEvent::Background(background.clone())),
            TurnEvent::End(TurnEnd {
                outcome: Outcome::Completed {
                    stop: StopReason::EndTurn
                },
                content: vec![ContentBlock::External(ExternalBlock::Session(
                    ExternalSession {
                        background,
                        ..ExternalSession::default()
                    }
                ))],
            }),
        ]
    );
}

#[tokio::test]
async fn subagents_and_the_messages_between_sessions_become_their_events() {
    let events = turn_with(vec![
        json!({
            "sessionUpdate": "subagent_update",
            "sessionId": "child-1",
            "title": "Revisor",
            "description": "Revisa o diff",
            "state": {"state": "running"},
            "cwd": "/repo/child",
            "additionalDirectories": ["/repo/docs"],
        }),
        json!({
            "sessionUpdate": "session_message",
            "messageId": "msg-1",
            "senderSessionId": "sess-1",
            "recipientSessionId": "child-1",
            "content": [{"type": "text", "text": "Revise"}],
        }),
        json!({
            "sessionUpdate": "session_message_chunk",
            "messageId": "msg-1",
            "content": {"type": "text", "text": " o diff"},
        }),
        json!({
            "sessionUpdate": "subagent_update",
            "sessionId": "child-1",
            "description": null,
            "state": {"state": "idle", "stopReason": "end_turn"},
        }),
    ])
    .await;

    assert_eq!(
        external(&events),
        [
            ExternalEvent::Subagent(SubagentPatch {
                title: Patch::Set("Revisor".to_owned()),
                description: Patch::Set("Revisa o diff".to_owned()),
                state: Patch::Set(SessionState::Running),
                cwd: Patch::Set("/repo/child".into()),
                additional_directories: Patch::Set(vec!["/repo/docs".into()]),
                ..SubagentPatch::new("child-1")
            }),
            ExternalEvent::SessionMessage(SessionMessagePatch {
                sender_session_id: Patch::Set("sess-1".into()),
                recipient_session_id: Patch::Set("child-1".into()),
                content: Patch::Set(vec![text("Revise")]),
                ..SessionMessagePatch::new("msg-1")
            }),
            ExternalEvent::SessionMessageChunk {
                message_id: "msg-1".to_owned(),
                content: text(" o diff"),
            },
            ExternalEvent::Subagent(SubagentPatch {
                description: Patch::Cleared,
                state: Patch::Set(SessionState::Idle),
                ..SubagentPatch::new("child-1")
            }),
        ]
    );
    assert_eq!(
        content(&events),
        [
            ContentBlock::External(ExternalBlock::Subagent(Subagent {
                title: Some("Revisor".to_owned()),
                state: Some(SessionState::Idle),
                cwd: Some("/repo/child".into()),
                additional_directories: vec!["/repo/docs".into()],
                ..Subagent::new("child-1")
            })),
            ContentBlock::External(ExternalBlock::SessionMessage(SessionMessage {
                sender_session_id: Some("sess-1".into()),
                recipient_session_id: Some("child-1".into()),
                content: vec![text("Revise o diff")],
                ..SessionMessage::new("msg-1")
            })),
        ]
    );
}

#[tokio::test]
async fn a_subagent_reports_when_it_requires_action_or_its_state_is_unknown() {
    for (wire, state) in [
        ("requires_action", SessionState::RequiresAction),
        ("unknown", SessionState::Unknown),
    ] {
        let events = turn_with(vec![json!({
            "sessionUpdate": "subagent_update",
            "sessionId": "waiting-child",
            "state": {"state": wire},
        })])
        .await;
        assert_eq!(
            external(&events),
            [ExternalEvent::Subagent(SubagentPatch {
                state: Patch::Set(state),
                ..SubagentPatch::new("waiting-child")
            })]
        );
        assert_eq!(
            content(&events),
            [ContentBlock::External(ExternalBlock::Subagent(Subagent {
                state: Some(state),
                ..Subagent::new("waiting-child")
            }))]
        );
    }
}

#[tokio::test]
async fn what_happens_in_a_subagent_session_arrives_as_an_event_of_that_child() {
    let fake = FakeAgent::new(
        Script::new()
            .handshake()
            .new_session("sess-1")
            .accept_prompt("user-1")
            .running("sess-1")
            .update(
                "sess-1",
                json!({"sessionUpdate": "subagent_update", "sessionId": "child-1"}),
            )
            .update(
                "child-1",
                json!({
                    "sessionUpdate": "agent_message_chunk",
                    "messageId": "agent-9",
                    "content": {"type": "text", "text": "Revisando"},
                }),
            )
            // Um subagente do subagente é anunciado na sessão dele, e o que acontece nele
            // também chega ao turno.
            .update(
                "child-1",
                json!({"sessionUpdate": "subagent_update", "sessionId": "child-2"}),
            )
            .update(
                "child-2",
                json!({"sessionUpdate": "notice", "severity": "info", "title": "Neto"}),
            )
            // Sessão que ninguém anunciou: fica de fora.
            .update(
                "stranger",
                json!({"sessionUpdate": "notice", "severity": "info", "title": "Estranho"}),
            )
            .idle("sess-1", Some("end_turn")),
    );
    let (_agent, session) = session(&fake).await;

    let events = collect(session.prompt("Oi", CancellationToken::new()).unwrap()).await;

    assert_eq!(
        events,
        [
            TurnEvent::External(ExternalEvent::Subagent(SubagentPatch::new("child-1"))),
            TurnEvent::Child {
                session_id: "child-1".into(),
                event: ExternalEvent::MessageChunk {
                    kind: MessageKind::Agent,
                    message_id: "agent-9".to_owned(),
                    content: text("Revisando"),
                },
            },
            TurnEvent::Child {
                session_id: "child-1".into(),
                event: ExternalEvent::Subagent(SubagentPatch::new("child-2")),
            },
            TurnEvent::Child {
                session_id: "child-2".into(),
                event: ExternalEvent::Notice(Notice {
                    severity: NoticeSeverity::Info,
                    title: "Neto".to_owned(),
                    description: None,
                }),
            },
            TurnEvent::End(TurnEnd {
                outcome: Outcome::Completed {
                    stop: StopReason::EndTurn
                },
                content: vec![ContentBlock::External(ExternalBlock::Subagent(
                    Subagent::new("child-1")
                ))],
            }),
        ]
    );
}

#[tokio::test]
async fn a_malformed_update_is_ignored_and_the_turn_goes_on() {
    let fake = FakeAgent::new(
        Script::new()
            .handshake()
            .new_session("sess-1")
            .accept_prompt("user-1")
            .running("sess-1")
            .update("sess-1", json!("garbage"))
            // Tipo conhecido fora do schema: sem `toolCallId`.
            .update(
                "sess-1",
                json!({"sessionUpdate": "tool_call_update", "status": "completed"}),
            )
            .update("sess-1", json!({"sessionUpdate": "plan_removed"}))
            .notify(
                "session/update",
                json!({"update": {"sessionUpdate": "notice"}}),
            )
            // Tipo que o Trama não conhece: fica de fora sem barulho.
            .update(
                "sess-1",
                json!({"sessionUpdate": "weather_update", "sky": "blue"}),
            )
            // Valores desconhecidos: o tipo vira `other`, e o status fica como estava.
            .update(
                "sess-1",
                json!({
                    "sessionUpdate": "tool_call_update",
                    "toolCallId": "call-1",
                    "kind": "teleport",
                    "status": "dreaming",
                }),
            )
            .idle("sess-1", Some("end_turn")),
    );
    let (_agent, session) = session(&fake).await;

    let events = collect(session.prompt("Oi", CancellationToken::new()).unwrap()).await;

    assert_eq!(
        external(&events),
        [ExternalEvent::ToolCall(ToolCallPatch {
            kind: Patch::Set(ToolKind::Other),
            ..ToolCallPatch::new("call-1")
        })]
    );
    assert!(
        matches!(
            events.last(),
            Some(TurnEvent::End(TurnEnd {
                outcome: Outcome::Completed { .. },
                ..
            }))
        ),
        "{events:?}"
    );
}

#[tokio::test]
async fn plano_markdown_vira_evento_conteudo_e_texto_para_o_provider() {
    let events = turn_with(vec![json!({
        "sessionUpdate": "plan_update",
        "plan": {"type": "markdown", "planId": "plan-md", "content": "# Plano\n\n- Conferir o ACP", "path": "/repo/PLAN.md"},
    })]).await;
    assert!(matches!(
        external(&events).as_slice(),
        [ExternalEvent::Plan(_)]
    ));
    let blocks = content(&events);
    assert_eq!(
        serde_json::to_value(&blocks[0]).unwrap()["markdown"],
        json!("# Plano\n\n- Conferir o ACP")
    );
    assert_eq!(
        trama_core::external::as_text(&blocks).as_ref(),
        [ContentBlock::Text {
            text: "Plano:\n# Plano\n\n- Conferir o ACP".into()
        }]
    );
}

fn tool_card_updates() -> Vec<Value> {
    vec![
        json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "call-1",
            "name": "Edit",
            "title": "Editar main.rs",
            "kind": "edit",
            "status": "in_progress",
            "locations": [{"path": "/repo/src/main.rs", "line": 3}],
            "rawInput": {"file": "src/main.rs"},
        }),
        json!({
            "sessionUpdate": "tool_call_content_chunk",
            "toolCallId": "call-1",
            "content": {"type": "content", "content": {"type": "text", "text": "editado"}},
        }),
        json!({
            "sessionUpdate": "tool_call_content_chunk",
            "toolCallId": "call-1",
            "content": {
                "type": "diff",
                "changes": [
                    {"operation": "modify", "path": "/repo/src/main.rs"},
                    {"operation": "move", "oldPath": "/repo/a.rs", "path": "/repo/b.rs"},
                ],
                "patch": {"format": "git_patch", "text": "diff --git a/x b/x\n"},
            },
        }),
        json!({
            "sessionUpdate": "tool_call_content_chunk",
            "toolCallId": "call-1",
            "content": {"type": "terminal", "terminalId": "term-1"},
        }),
        json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "call-1",
            "status": "completed",
            "rawInput": null,
            "rawOutput": {"ok": true},
        }),
    ]
}

fn activity_updates() -> Vec<Value> {
    vec![
        json!({
            "sessionUpdate": "plan_update",
            "plan": {
                "type": "items",
                "planId": "plan-1",
                "entries": [
                    {"content": "Ler o código", "priority": "high", "status": "completed"},
                    {"content": "Escrever o teste", "priority": "medium", "status": "in_progress"},
                ],
            },
        }),
        json!({
            "sessionUpdate": "plan_update",
            "plan": {
                "type": "items",
                "planId": "plan-2",
                "entries": [{"content": "Rascunho", "priority": "low", "status": "pending"}],
            },
        }),
        json!({"sessionUpdate": "plan_removed", "planId": "plan-2"}),
        json!({
            "sessionUpdate": "notice",
            "severity": "warning",
            "title": "Limite perto",
            "description": "Faltam 10% do uso",
        }),
        json!({"sessionUpdate": "notice", "severity": "shout", "title": "Oi"}),
        json!({"sessionUpdate": "compaction_update", "compactionId": "comp-1", "status": "in_progress"}),
        json!({
            "sessionUpdate": "compaction_summary_chunk",
            "compactionId": "comp-1",
            "content": {"type": "text", "text": "Resumo"},
        }),
        json!({
            "sessionUpdate": "compaction_update",
            "compactionId": "comp-1",
            "status": "failed",
            "error": "sem espaço",
        }),
    ]
}

fn session_updates() -> Vec<Value> {
    vec![
        json!({"sessionUpdate": "session_info_update", "title": "Corrigir o login"}),
        // Sem título: nada muda.
        json!({"sessionUpdate": "session_info_update", "updatedAt": "2026-11-18T00:00:00Z"}),
        json!({
            "sessionUpdate": "usage_update",
            "used": 1200,
            "size": 200_000,
            "cost": {"amount": 0.25, "currency": "USD"},
        }),
        json!({"sessionUpdate": "usage_update", "used": 1500, "size": 200_000}),
        json!({
            "sessionUpdate": "available_commands_update",
            "availableCommands": [
                {"type": "command", "name": "review", "description": "Revisa o diff"},
                {
                    "type": "command",
                    "name": "plan",
                    "description": "Planeja",
                    "input": {"type": "text", "hint": "o que planejar"},
                },
                {"type": "macro", "name": "x"},
            ],
        }),
        json!({
            "sessionUpdate": "config_option_update",
            "configOptions": [
                {
                    "configId": "mode",
                    "name": "Modo",
                    "category": "mode",
                    "type": "select",
                    "currentValue": "default",
                    "options": [
                        {"value": "default", "name": "Manual"},
                        {"value": "plan", "name": "Plano", "description": "Só planeja"},
                    ],
                },
                {
                    "configId": "model",
                    "name": "Modelo",
                    "category": "model",
                    "type": "select",
                    "currentValue": "opus",
                    "options": [
                        {"groupId": "claude", "name": "Claude", "options": [{"value": "opus", "name": "Opus"}]},
                    ],
                },
                {
                    "configId": "fast",
                    "name": "Rápido",
                    "description": "Responde mais rápido",
                    "category": "speed",
                    "type": "boolean",
                    "currentValue": true,
                },
                {"configId": "dial", "name": "Botão", "type": "dial"},
            ],
        }),
        json!({
            "sessionUpdate": "state_update",
            "state": "running",
            "background": [
                {"type": "terminal", "terminalId": "term-1"},
                {"type": "tool_call", "toolCallId": "call-1"},
                {"type": "subagent", "sessionId": "child-1"},
                {"type": "daemon", "pid": 3},
            ],
        }),
    ]
}

fn session_options() -> Vec<ConfigOption> {
    vec![
        ConfigOption {
            config_id: "mode".to_owned(),
            name: "Modo".to_owned(),
            description: None,
            category: Some(ConfigCategory::Mode),
            value: ConfigValue::Select {
                current_value: "default".to_owned(),
                choices: ConfigChoices::Ungrouped(vec![
                    ConfigChoice {
                        value: "default".to_owned(),
                        name: "Manual".to_owned(),
                        description: None,
                    },
                    ConfigChoice {
                        value: "plan".to_owned(),
                        name: "Plano".to_owned(),
                        description: Some("Só planeja".to_owned()),
                    },
                ]),
            },
        },
        ConfigOption {
            config_id: "model".to_owned(),
            name: "Modelo".to_owned(),
            description: None,
            category: Some(ConfigCategory::Model),
            value: ConfigValue::Select {
                current_value: "opus".to_owned(),
                choices: ConfigChoices::Grouped(vec![ConfigGroup {
                    group_id: "claude".to_owned(),
                    name: "Claude".to_owned(),
                    choices: vec![ConfigChoice {
                        value: "opus".to_owned(),
                        name: "Opus".to_owned(),
                        description: None,
                    }],
                }]),
            },
        },
        // Categoria desconhecida fica sem categoria; o tipo desconhecido (`dial`) fica de fora.
        ConfigOption {
            config_id: "fast".to_owned(),
            name: "Rápido".to_owned(),
            description: Some("Responde mais rápido".to_owned()),
            category: None,
            value: ConfigValue::Boolean {
                current_value: true,
            },
        },
    ]
}
