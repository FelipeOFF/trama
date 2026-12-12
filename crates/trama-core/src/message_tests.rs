// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use super::*;
use crate::evolution::{decode, encode};

/// Os blocos depois de gravados e lidos de volta, que não podem ter evoluído no caminho.
fn stored_and_read(blocks: &[ContentBlock]) -> Vec<ContentBlock> {
    let (version, json) = encode(&MessageContent {
        blocks: blocks.to_vec(),
    })
    .unwrap();
    let decoded = decode::<MessageContent>(version, &json).unwrap();
    assert_eq!(decoded.evolved_from, None);
    decoded.value.blocks
}

#[test]
fn an_anthropic_thinking_with_empty_text_keeps_its_signature_through_storage() {
    let blocks = [ContentBlock::Thinking(Reasoning::Anthropic {
        thinking: String::new(),
        signature: "EosnCkYICxIMMb3LzNrMu+/8w2hUQXcLnbVx3XJ0dGNoRZ==".to_owned(),
    })];

    assert_eq!(stored_and_read(&blocks), blocks);
}

#[test]
fn an_anthropic_redacted_thinking_keeps_its_opaque_data_through_storage() {
    let blocks = [ContentBlock::Thinking(Reasoning::AnthropicRedacted {
        data: "EmwKAhgBEgy3va3pzix/LafPsn4aDFIT2Xlxh0L5L8rLVyIwxtE3rAFBa8cr3qpPkNRj2YfWXGmKDxH4mPnZ5sQ7vB5URj2pY=".to_owned(),
    })];

    assert_eq!(stored_and_read(&blocks), blocks);
}

#[test]
fn a_responses_encrypted_reasoning_keeps_its_item_id_content_and_summary_through_storage() {
    let blocks = [ContentBlock::Thinking(Reasoning::Responses {
        id: "rs_6876cf02e0bc8192b74af0fb64b715ff06fa2fcced15a5ac".to_owned(),
        encrypted_content: "gAAAAABoaH_9vK3x1Wm/Lw+QzR8sT2pYc0dVn4uJ6eFgHiKaLbMcNdOe==".to_owned(),
        summary: vec![
            "**Lendo o main**\n\nVou abrir o arquivo.".to_owned(),
            "**Conferindo os testes**".to_owned(),
        ],
    })];

    assert_eq!(stored_and_read(&blocks), blocks);
}

#[test]
fn a_gemini_thought_keeps_its_signature_through_storage() {
    let blocks = [
        ContentBlock::Thinking(Reasoning::Gemini {
            thinking: "**Planejando a leitura**".to_owned(),
            signature: "CiQB0e2Kb3vX9mN+8pQ/rS7tU6wY5zA4bC3dE2fG1hI0jK==".to_owned(),
        }),
        ContentBlock::Thinking(Reasoning::Gemini {
            thinking: String::new(),
            signature: "CiUB0e2Kb7Zl/9xW+3qR6sT5uV4wX3yZ2aB1cD0eF9gH8i==".to_owned(),
        }),
    ];

    assert_eq!(stored_and_read(&blocks), blocks);
}

#[test]
fn every_block_round_trips_through_json() {
    let blocks = vec![
        ContentBlock::Text {
            text: "olá".to_owned(),
        },
        ContentBlock::Thinking(Reasoning::Anthropic {
            thinking: "pensando".to_owned(),
            signature: "assinatura".to_owned(),
        }),
        ContentBlock::ToolUse {
            id: "toolu_1".to_owned(),
            name: "read_file".to_owned(),
            input: serde_json::json!({ "path": "src/main.rs" }),
        },
        ContentBlock::ToolResult {
            tool_use_id: "toolu_1".to_owned(),
            content: "fn main() {}".to_owned(),
            is_error: false,
        },
    ];

    let json = serde_json::to_string(&blocks).unwrap();
    let back: Vec<ContentBlock> = serde_json::from_str(&json).unwrap();

    assert_eq!(back, blocks);
    assert!(json.contains(r#""type":"tool_use""#));
}

#[test]
fn content_stored_as_a_bare_v1_list_reads_as_the_current_version_with_the_same_blocks() {
    let v1 = r#"[{"type":"text","text":"olá"},{"type":"tool_result","tool_use_id":"toolu_1","content":"ok"}]"#;

    let decoded = decode::<MessageContent>(1, v1).unwrap();

    assert_eq!(decoded.evolved_from, Some(1));
    assert_eq!(
        decoded.value.blocks,
        [
            ContentBlock::Text {
                text: "olá".to_owned(),
            },
            ContentBlock::ToolResult {
                tool_use_id: "toolu_1".to_owned(),
                content: "ok".to_owned(),
                is_error: false,
            },
        ]
    );
    let (version, json) = encode(&decoded.value).unwrap();
    assert_eq!(version, 10);
    assert!(json.starts_with(r#"{"blocks":[{"type":"text""#));
}

#[test]
fn content_stored_at_v2_reads_its_signed_thinking_as_anthropic_and_the_rest_without_opaque_data() {
    let v2 = r#"{"blocks":[{"type":"thinking","thinking":"","signature":"EqQBCgIYAhIM1gbcDa9GJwZA2b=="},{"type":"thinking","thinking":"vou ler"},{"type":"text","text":"li o main"}]}"#;

    let decoded = decode::<MessageContent>(2, v2).unwrap();

    assert_eq!(decoded.evolved_from, Some(2));
    assert_eq!(
        decoded.value.blocks,
        [
            ContentBlock::Thinking(Reasoning::Anthropic {
                thinking: String::new(),
                signature: "EqQBCgIYAhIM1gbcDa9GJwZA2b==".to_owned(),
            }),
            ContentBlock::Thinking(Reasoning::Plain {
                thinking: "vou ler".to_owned(),
            }),
            ContentBlock::Text {
                text: "li o main".to_owned(),
            },
        ]
    );
}

/// Um bloco externo de cada tipo, com cada tipo de conteúdo e de seção de tool call.
fn every_external_block() -> Vec<ContentBlock> {
    use crate::external::*;
    let content = external_content_fixture();
    let card = external_card_fixture(&content);
    let session = external_session_fixture();

    [
        ExternalBlock::Message(ExternalMessage {
            kind: MessageKind::Thought,
            message_id: "m1".to_owned(),
            content: content.clone(),
        }),
        ExternalBlock::ToolCall(card),
        ExternalBlock::Terminal(ExternalTerminal {
            command: Some("cargo test".to_owned()),
            cwd: Some("/repo".into()),
            output: b"ok \xff\xfe\n".to_vec(),
            exit_status: Some(TerminalExit {
                exit_code: None,
                signal: Some("SIGTERM".to_owned()),
            }),
            size: Some(TerminalSize { cols: 80, rows: 24 }),
            ..ExternalTerminal::new("term_1")
        }),
        ExternalBlock::Plan(Plan {
            plan_id: "p1".to_owned(),
            content: crate::external::PlanContent::Items {
                entries: vec![PlanEntry {
                    content: "Ler o main".to_owned(),
                    priority: PlanPriority::High,
                    status: PlanStatus::Completed,
                }],
            },
        }),
        ExternalBlock::Notice(Notice {
            severity: NoticeSeverity::Info,
            title: "Sessão retomada".to_owned(),
            description: None,
        }),
        ExternalBlock::Compaction(Compaction {
            compaction_id: "c1".to_owned(),
            status: CompactionStatus::Completed,
            summary: vec![content[0].clone()],
            error: None,
        }),
        ExternalBlock::Subagent(Subagent {
            title: Some("Revisor".to_owned()),
            state: Some(SessionState::RequiresAction),
            ..Subagent::new("sess_child")
        }),
        ExternalBlock::SessionMessage(SessionMessage {
            sender_session_id: Some("sess_child".into()),
            content: vec![content[0].clone()],
            ..SessionMessage::new("sm1")
        }),
        ExternalBlock::Session(session),
    ]
    .into_iter()
    .map(ContentBlock::External)
    .collect()
}

#[test]
fn every_kind_of_external_block_comes_back_the_same_through_storage() {
    let mut blocks = vec![ContentBlock::Text {
        text: "leia o main".to_owned(),
    }];
    blocks.extend(every_external_block());

    assert_eq!(stored_and_read(&blocks), blocks);
}

#[test]
fn terminal_output_is_stored_as_base64_text_and_comes_back_byte_for_byte() {
    let blocks = [ContentBlock::External(ExternalBlock::Terminal(
        crate::external::ExternalTerminal {
            output: b"ok \xff\xfe\n".to_vec(),
            ..crate::external::ExternalTerminal::new("term_1")
        },
    ))];

    let (_, json) = encode(&MessageContent {
        blocks: blocks.to_vec(),
    })
    .unwrap();

    assert!(json.contains(r#""output":"b2sg//4K""#), "{json}");
    assert_eq!(stored_and_read(&blocks), blocks);
}

#[test]
fn content_stored_at_v3_reads_at_the_current_version_with_the_same_blocks() {
    let v3 = r#"{"blocks":[{"type":"thinking","format":"plain","thinking":"vou ler"},{"type":"text","text":"li o main"}]}"#;

    let decoded = decode::<MessageContent>(3, v3).unwrap();

    assert_eq!(decoded.evolved_from, Some(3));
    assert_eq!(
        decoded.value.blocks,
        [
            ContentBlock::Thinking(Reasoning::Plain {
                thinking: "vou ler".to_owned(),
            }),
            ContentBlock::Text {
                text: "li o main".to_owned(),
            },
        ]
    );
    assert_eq!(encode(&decoded.value).unwrap(), (10, v3.to_owned()));
}

#[test]
fn roles_have_their_stored_names_and_read_back_from_them() {
    let names: Vec<_> = Role::ALL.into_iter().map(Role::as_str).collect();
    assert_eq!(names, ["system", "user", "assistant"]);
    for role in Role::ALL {
        assert_eq!(role.as_str().parse::<Role>(), Ok(role));
    }
    assert_eq!(
        "tool".parse::<Role>(),
        Err(UnknownName {
            kind: "Role",
            value: "tool".to_owned()
        })
    );
}

fn external_content_fixture() -> Vec<crate::external::ExternalContent> {
    use crate::external::ExternalContent;
    vec![
        ExternalContent::Text {
            text: "Li o main.".to_owned(),
        },
        ExternalContent::Image {
            mime_type: "image/png".to_owned(),
            data: "iVBORw0KGgo=".to_owned(),
            uri: Some("file:///repo/tela.png".to_owned()),
        },
        ExternalContent::Audio {
            mime_type: "audio/wav".to_owned(),
            data: "UklGRg==".to_owned(),
        },
        ExternalContent::ResourceLink {
            uri: "file:///repo/src/main.rs".to_owned(),
            name: "main.rs".to_owned(),
            title: Some("O main".to_owned()),
            description: None,
            mime_type: Some("text/x-rust".to_owned()),
            size: Some(12),
        },
        ExternalContent::TextResource {
            uri: "file:///repo/src/lib.rs".to_owned(),
            mime_type: None,
            text: "pub mod a;".to_owned(),
        },
        ExternalContent::BlobResource {
            uri: "file:///repo/logo.bin".to_owned(),
            mime_type: Some("application/octet-stream".to_owned()),
            blob: "AAEC".to_owned(),
        },
    ]
}

fn external_session_fixture() -> crate::external::ExternalSession {
    use crate::external::*;
    ExternalSession {
        title: Some("Ler o main".to_owned()),
        usage: Some(ContextUsage {
            used: 1_000,
            size: 200_000,
            cost: Some(Cost {
                amount: serde_json::Number::from_f64(0.0125).unwrap(),
                currency: "USD".to_owned(),
            }),
        }),
        commands: vec![Command {
            name: "review".to_owned(),
            description: "Revisa".to_owned(),
            input_hint: None,
        }],
        config_options: vec![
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
            ConfigOption {
                config_id: "fast".to_owned(),
                name: "Rápido".to_owned(),
                description: Some("Responde antes".to_owned()),
                category: None,
                value: ConfigValue::Boolean {
                    current_value: true,
                },
            },
        ],
        background: vec![
            BackgroundWork::Terminal {
                terminal_id: "term_1".into(),
            },
            BackgroundWork::ToolCall {
                tool_call_id: "toolu_1".into(),
            },
            BackgroundWork::Subagent {
                session_id: "sess_child".into(),
            },
        ],
    }
}

fn external_card_fixture(
    content: &[crate::external::ExternalContent],
) -> crate::external::ExternalToolCall {
    use crate::external::*;
    ExternalToolCall {
        name: Some("Edit".to_owned()),
        title: Some("Editando o main".to_owned()),
        kind: ToolKind::Edit,
        status: ToolCallStatus::Completed,
        locations: vec![ToolCallLocation {
            path: "/repo/src/main.rs".to_owned(),
            line: None,
        }],
        raw_input: Some(serde_json::json!({ "file_path": "/repo/src/main.rs" })),
        raw_output: Some(serde_json::json!({ "ok": true })),
        sections: vec![
            ToolCallSection::Content(content[0].clone()),
            ToolCallSection::Diff(Diff {
                changes: vec![
                    DiffChange::Add {
                        path: "/repo/a.rs".to_owned(),
                    },
                    DiffChange::Delete {
                        path: "/repo/b.rs".to_owned(),
                    },
                    DiffChange::Modify {
                        path: "/repo/c.rs".to_owned(),
                    },
                    DiffChange::Move {
                        old_path: "/repo/d.rs".to_owned(),
                        path: "/repo/e.rs".to_owned(),
                    },
                    DiffChange::Copy {
                        old_path: "/repo/f.rs".to_owned(),
                        path: "/repo/g.rs".to_owned(),
                    },
                ],
                patch: None,
            }),
            ToolCallSection::Terminal {
                terminal_id: "term_1".into(),
            },
            ToolCallSection::Subagent {
                session_id: "sess_child".into(),
            },
        ],
        ..ExternalToolCall::new("toolu_1")
    }
}

#[test]
fn a_cache_event_comes_back_through_storage_and_v6_content_reads_at_the_current_version() {
    let blocks = [ContentBlock::Cache(crate::CacheEvent {
        kind: crate::CacheEventKind::ExpectedMiss,
        reasons: vec![crate::CacheReason::ModelSwitch {
            from: "anthropic/claude-opus-5-5".to_owned(),
        }],
        predecessor: None,
        baseline: None,
        cache_read: 0,
        cache_write: 40,
    })];
    assert_eq!(stored_and_read(&blocks), blocks);

    let v6 = r#"{"blocks":[{"type":"text","text":"li o main"}]}"#;
    let decoded = decode::<MessageContent>(6, v6).unwrap();
    assert_eq!(decoded.evolved_from, Some(6));
    assert_eq!(encode(&decoded.value).unwrap(), (10, v6.to_owned()));
}

#[test]
fn a_machine_load_comes_back_through_storage_and_v7_content_reads_at_the_current_version() {
    let blocks = [ContentBlock::Machine(crate::MachineLoad {
        resources: vec![crate::ResourceLoad {
            resource: crate::MachineResource::Disk,
            level: crate::LoadLevel::Near,
            value: 23,
            limit: 20,
        }],
        turns_open: 2,
        cores: 8,
    })];
    assert_eq!(stored_and_read(&blocks), blocks);
    assert!(!blocks[0].reaches_model());

    let v7 = r#"{"blocks":[{"type":"text","text":"li o main"}]}"#;
    let decoded = decode::<MessageContent>(7, v7).unwrap();
    assert_eq!(decoded.evolved_from, Some(7));
    assert_eq!(encode(&decoded.value).unwrap(), (10, v7.to_owned()));
}

#[test]
fn an_image_and_an_attachment_come_back_through_storage_without_the_image_bytes() {
    let image = ImageBlock {
        asset: "a1b2.png".to_owned(),
        media_type: "image/png".to_owned(),
        data: Some("iVBORw0KGgo=".to_owned()),
    };
    let attachment = Attachment {
        id: "4f1c".to_owned(),
        ..Attachment::new("pasted-text.txt", "line one\nline two")
    };
    let blocks = [
        ContentBlock::Image(image.clone()),
        ContentBlock::Attachment(attachment.clone()),
    ];

    let read = stored_and_read(&blocks);

    assert_eq!(
        read,
        [
            ContentBlock::Image(ImageBlock {
                data: None,
                ..image
            }),
            ContentBlock::Attachment(attachment),
        ]
    );
    assert!(read.iter().all(ContentBlock::reaches_model));

    let v8 = r#"{"blocks":[{"type":"text","text":"li o main"}]}"#;
    let decoded = decode::<MessageContent>(8, v8).unwrap();
    assert_eq!(decoded.evolved_from, Some(8));
    assert_eq!(encode(&decoded.value).unwrap(), (10, v8.to_owned()));
}

#[test]
fn comments_come_back_through_storage_and_v9_content_reads_at_the_current_version() {
    let blocks = [ContentBlock::Comments(crate::Comments {
        groups: vec![crate::CommentGroup {
            id: None,
            message: MessageId::new(),
            offset: 4,
            before: "Say ".to_owned(),
            quote: "Hello".to_owned(),
            after: String::new(),
            comments: vec![crate::CommentEntry::new("Felipe", "Why?")],
            file: None,
        }],
    })];

    let read = stored_and_read(&blocks);

    assert_eq!(read, blocks);
    assert!(read.iter().all(ContentBlock::reaches_model));
    let v9 = r#"{"blocks":[{"type":"text","text":"li o main"}]}"#;
    let decoded = decode::<MessageContent>(9, v9).unwrap();
    assert_eq!(decoded.evolved_from, Some(9));
    assert_eq!(encode(&decoded.value).unwrap(), (10, v9.to_owned()));
}
