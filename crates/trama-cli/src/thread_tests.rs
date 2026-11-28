// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use serde_json::json;
use trama_core::external::{
    ExternalBlock, ExternalContent, ExternalMessage, MessageKind, Notice, NoticeSeverity,
};
use trama_core::{
    ChangedSetting, CheckoutId, Compaction, CompactionContent, CompactionId, ContentBlock,
    FailureCategory, Message, MessageId, ModelRef, MutationVersion, NativeCompaction, Reasoning,
    RemovedCall, Role, RunnerId, SettingsChange, SettingsChangeScope, Thread, ThreadId, Timestamp,
    TruncatedCall, Turn, TurnId, TurnState, WorkspaceId,
};
use trama_runtime::{Transcript, TurnRecord};

use super::{transcript_json, transcript_text};

fn thread() -> Thread {
    Thread {
        id: ThreadId::new(),
        workspace_id: WorkspaceId::new(),
        checkout_id: CheckoutId::new(),
        title: Some("Lê o código".to_owned()),
        archived: false,
        mutation_version: MutationVersion::INITIAL,
        created_at: Timestamp::from_millis(1),
        updated_at: Timestamp::from_millis(2),
        last_prompted_at: None,
    }
}

fn turn(thread: &Thread, state: TurnState) -> Turn {
    Turn {
        id: TurnId::new(),
        thread_id: thread.id,
        index: 0,
        runner_id: RunnerId::new(),
        model: ModelRef {
            provider_id: "openai".to_owned(),
            model_id: "gpt-6".to_owned(),
            effort: None,
        },
        state,
        usage: None,
        started_at: Timestamp::from_millis(3),
        finished_at: None,
    }
}

fn message(turn: &Turn, role: Role, content: Vec<ContentBlock>) -> Message {
    Message {
        id: MessageId::new(),
        thread_id: turn.thread_id,
        turn_id: turn.id,
        seq: 0,
        role,
        content,
        created_at: Timestamp::from_millis(4),
    }
}

fn transcript(state: TurnState, messages: Vec<(Role, Vec<ContentBlock>)>) -> Transcript {
    let thread = thread();
    let turn = turn(&thread, state);
    let messages = messages
        .into_iter()
        .map(|(role, content)| message(&turn, role, content))
        .collect();
    Transcript {
        thread,
        turns: vec![TurnRecord {
            turn,
            messages,
            compactions: Vec::new(),
            images_not_sent: 0,
            tool_durations: std::collections::BTreeMap::new(),
            summary: None,
            bookmarks: Vec::new(),
        }],
    }
}

fn thinking(reasoning: Reasoning) -> ContentBlock {
    ContentBlock::Thinking(reasoning)
}

#[test]
fn reasoning_and_tools_are_shown_in_short_labelled_lines() {
    let shown = transcript(
        TurnState::Streaming,
        vec![
            (
                Role::System,
                vec![ContentBlock::Text {
                    text: "Seja breve.\n".to_owned(),
                }],
            ),
            (
                Role::Assistant,
                vec![
                    thinking(Reasoning::Plain {
                        thinking: "Penso".to_owned(),
                    }),
                    thinking(Reasoning::AnthropicRedacted {
                        data: "cifrado".to_owned(),
                    }),
                    thinking(Reasoning::Responses {
                        id: "rs_1".to_owned(),
                        encrypted_content: "cifrado".to_owned(),
                        summary: vec!["Um".to_owned(), "Dois".to_owned()],
                    }),
                    ContentBlock::ToolUse {
                        id: "call_1".to_owned(),
                        name: "read_file".to_owned(),
                        input: json!({ "path": "a.rs" }),
                    },
                ],
            ),
            (
                Role::User,
                vec![
                    ContentBlock::ToolResult {
                        tool_use_id: "call_1".to_owned(),
                        content: "fn main() {}\n".to_owned(),
                        is_error: false,
                    },
                    ContentBlock::ToolResult {
                        tool_use_id: "call_2".to_owned(),
                        content: "sem permissão".to_owned(),
                        is_error: true,
                    },
                ],
            ),
        ],
    );

    let text = transcript_text(&shown, None);

    let body = text.split_once("\n\n").unwrap().1;
    assert_eq!(
        body,
        "── turno 1 · streaming · openai/gpt-6\n\
         \n\
         sistema:\nSeja breve.\n\
         \n\
         assistente:\n[raciocínio] Penso\n[raciocínio]\n[raciocínio] Um\nDois\n\
         [tool read_file] {\"path\":\"a.rs\"}\n\
         \n\
         pessoa:\n[resultado] fn main() {}\n[erro da tool] sem permissão\n"
    );
    assert!(
        text.starts_with(&format!(
            "thread {} · Lê o código · running\n",
            shown.thread.id
        )),
        "{text}"
    );
}

#[test]
fn a_failed_turn_shows_the_category_and_the_message_in_the_heading() {
    let shown = transcript(
        TurnState::Failed {
            category: FailureCategory::Authentication,
            message: "API Error: 401 invalid x-api-key".to_owned(),
            resume_at: None,
        },
        Vec::new(),
    );

    let text = transcript_text(&shown, None);
    let json = transcript_json(&shown);

    assert!(
        text.ends_with(
            "── turno 1 · failed · authentication: API Error: 401 invalid x-api-key · \
             openai/gpt-6\n"
        ),
        "{text}"
    );
    assert!(text.contains(" · failed\n"), "{text}");
    assert_eq!(json["thread"]["status"], "failed");
    assert_eq!(json["thread"]["title"], "Lê o código");
    assert_eq!(
        json["turns"][0]["failure"],
        json!({
            "category": "authentication",
            "message": "API Error: 401 invalid x-api-key",
            "resume_at": null,
        })
    );
    assert_eq!(json["turns"][0]["stop_reason"], json!(null));
    assert_eq!(json["turns"][0]["finished_at"], json!(null));
}

#[test]
fn external_content_is_shown_as_the_text_a_provider_would_read() {
    let agent = ContentBlock::External(ExternalBlock::Message(ExternalMessage {
        kind: MessageKind::Agent,
        message_id: "msg_1".to_owned(),
        content: vec![ExternalContent::Text {
            text: "Feito.".to_owned(),
        }],
    }));
    let notice = ContentBlock::External(ExternalBlock::Notice(Notice {
        severity: NoticeSeverity::Info,
        title: "Aviso".to_owned(),
        description: None,
    }));
    let shown = transcript(
        TurnState::Cancelled,
        vec![(Role::Assistant, vec![agent, notice])],
    );

    let text = transcript_text(&shown, None);

    assert!(
        text.ends_with("── turno 1 · cancelled · openai/gpt-6\n\nassistente:\nFeito.\n"),
        "{text}"
    );
}

#[test]
fn the_transcript_shows_the_effort_selected_for_each_turn() {
    let mut shown = transcript(TurnState::Cancelled, Vec::new());
    shown.turns[0].turn.model.effort = Some(trama_core::Effort::Low);

    assert!(transcript_text(&shown, None).contains("openai/gpt-6[effort=low]"));
    assert_eq!(
        transcript_json(&shown)["turns"][0]["model"]["effort"],
        "low"
    );
}

fn marker(turn: &Turn, through: MessageId, content: CompactionContent) -> Compaction {
    Compaction {
        id: CompactionId::new(),
        thread_id: turn.thread_id,
        turn_id: turn.id,
        through,
        content,
        created_at: Timestamp::from_millis(5),
    }
}

#[test]
fn a_jev_marker_shows_the_calls_it_removed_and_truncated() {
    let mut shown = transcript(
        TurnState::Completed {
            stop: trama_core::StopReason::EndTurn,
        },
        vec![(
            Role::User,
            vec![ContentBlock::Text {
                text: "Oi".to_owned(),
            }],
        )],
    );
    let record = &mut shown.turns[0];
    let prompt = record.messages[0].id;
    let call = |id: &str, tool: &str| RemovedCall {
        tool_use_id: id.to_owned(),
        tool: tool.to_owned(),
    };
    let only_removed = CompactionContent::Jev {
        removed: vec![call("toolu_2", "grep")],
        truncated: Vec::new(),
    };
    let jev = CompactionContent::Jev {
        removed: vec![call("toolu_1", "read_file"), call("toolu_2", "grep")],
        truncated: vec![TruncatedCall {
            tool_use_id: "toolu_3".to_owned(),
            tool: "terminal".to_owned(),
            content: "cabeça\n[fast-jev-compaction truncated 900 chars]".to_owned(),
        }],
    };
    record.compactions = vec![
        marker(&record.turn, prompt, only_removed),
        marker(&record.turn, prompt, jev),
    ];

    let text = transcript_text(&shown, None);
    let json = transcript_json(&shown);

    assert!(
        text.ends_with(
            "pessoa:\nOi\n\
             \n\
             ── compactação · Jev · os requests seguintes partem daqui\n\
             removidas: grep (toolu_2)\n\
             \n\
             ── compactação · Jev · os requests seguintes partem daqui\n\
             removidas: read_file (toolu_1), grep (toolu_2)\n\
             truncadas: terminal (toolu_3)\n"
        ),
        "{text}"
    );
    let marker = &json["turns"][0]["compactions"][1];
    assert_eq!(marker["method"], "jev");
    assert_eq!(marker["summary"], json!(null));
    assert_eq!(
        marker["removed"],
        json!([
            { "tool_use_id": "toolu_1", "tool": "read_file" },
            { "tool_use_id": "toolu_2", "tool": "grep" },
        ])
    );
    assert_eq!(marker["truncated"][0]["tool_use_id"], "toolu_3");
    assert_eq!(
        marker["truncated"][0]["content"],
        "cabeça\n[fast-jev-compaction truncated 900 chars]"
    );
}

#[test]
fn a_soft_marker_shows_the_results_it_trimmed() {
    let mut shown = transcript(
        TurnState::Completed {
            stop: trama_core::StopReason::EndTurn,
        },
        vec![(
            Role::User,
            vec![ContentBlock::Text {
                text: "Oi".to_owned(),
            }],
        )],
    );
    let record = &mut shown.turns[0];
    let prompt = record.messages[0].id;
    let soft = CompactionContent::Soft {
        truncated: vec![TruncatedCall {
            tool_use_id: "toolu_3".to_owned(),
            tool: "terminal".to_owned(),
            content: "cabeça\n[Trimmed by soft compaction]".to_owned(),
        }],
    };
    record.compactions = vec![marker(&record.turn, prompt, soft)];

    let text = transcript_text(&shown, None);
    let json = transcript_json(&shown);

    assert!(
        text.ends_with(
            "── compactação · suave · os requests seguintes partem daqui\n\
             truncadas: terminal (toolu_3)\n"
        ),
        "{text}"
    );
    let marker = &json["turns"][0]["compactions"][0];
    assert_eq!(marker["method"], "soft");
    assert_eq!(marker["removed"], json!([]));
    assert_eq!(marker["truncated"][0]["tool"], "terminal");
}

#[test]
fn a_marker_over_an_earlier_turn_opens_its_turn_and_a_cipher_is_not_shown() {
    let mut shown = transcript(
        TurnState::Completed {
            stop: trama_core::StopReason::EndTurn,
        },
        vec![(
            Role::User,
            vec![ContentBlock::Text {
                text: "Oi".to_owned(),
            }],
        )],
    );
    let earlier = shown.turns[0].messages[0].id;
    let mut second = shown.turns[0].clone();
    second.turn.id = TurnId::new();
    second.turn.index = 1;
    second.messages = vec![message(
        &second.turn,
        Role::User,
        vec![ContentBlock::Text {
            text: "De novo".to_owned(),
        }],
    )];
    let summary = CompactionContent::Summary {
        text: "Resumo.\n".to_owned(),
    };
    let cipher = CompactionContent::Native {
        response_prefix: 0,
        native: NativeCompaction::Responses {
            id: None,
            encrypted_content: "cifrado".to_owned(),
        },
    };
    let prompt = second.messages[0].id;
    second.compactions = vec![
        marker(&second.turn, earlier, summary),
        marker(&second.turn, prompt, cipher),
    ];
    shown.turns.push(second);

    let text = transcript_text(&shown, None);
    let json = transcript_json(&shown);

    let second_turn = text.split("── turno 2").nth(1).unwrap();
    assert_eq!(
        second_turn,
        " · completed · end_turn · openai/gpt-6\n\
         \n\
         ── compactação · resumo · os requests seguintes partem daqui\n\
         Resumo.\n\
         \n\
         pessoa:\nDe novo\n\
         \n\
         ── compactação · nativa da OpenAI · os requests seguintes partem daqui\n\
         (resumo cifrado pela OpenAI)\n"
    );
    let compactions = &json["turns"][1]["compactions"];
    assert_eq!(compactions[0]["method"], "summary");
    assert_eq!(compactions[0]["through"], earlier.to_string());
    assert_eq!(compactions[1]["method"], "responses");
    assert_eq!(compactions[1]["summary"], json!(null));
    assert_eq!(compactions[1]["response_prefix"], 0);
    assert_eq!(compactions[1]["removed"], json!([]));
    assert_eq!(compactions[1]["truncated"], json!([]));
    assert_eq!(json["turns"][0]["compactions"], json!([]));
}

#[test]
fn a_settings_change_shows_one_labelled_line_per_key() {
    let change = ContentBlock::Settings(SettingsChange {
        file: "/ws/.trama/settings.json".into(),
        scope: SettingsChangeScope::Workspace,
        keys: vec![
            ChangedSetting {
                key: "hooks.Stop".to_owned(),
                value: Some(json!([{ "hooks": [{ "type": "command", "command": "./x.sh" }] }])),
            },
            ChangedSetting {
                key: "disableAllHooks".to_owned(),
                value: None,
            },
        ],
        barred: false,
    });
    let shown = transcript(TurnState::Streaming, vec![(Role::User, vec![change])]);

    let text = transcript_text(&shown, None);

    assert!(
        text.ends_with(
            "pessoa:\n[settings: hooks.Stop mudou no arquivo do workspace \
             /ws/.trama/settings.json: [{\"hooks\":[{\"type\":\"command\",\"command\":\"./x.sh\"}]}]]\n\
             [settings: disableAllHooks saiu do arquivo do workspace /ws/.trama/settings.json]\n"
        ),
        "{text}"
    );
}

#[test]
fn a_cache_event_shows_in_one_labelled_line() {
    let event = ContentBlock::Cache(trama_core::CacheEvent {
        kind: trama_core::CacheEventKind::ExpectedMiss,
        reasons: vec![trama_core::CacheReason::Compaction],
        predecessor: None,
        baseline: None,
        cache_read: 0,
        cache_write: 30,
    });
    let shown = transcript(TurnState::Streaming, vec![(Role::User, vec![event])]);

    let text = transcript_text(&shown, None);

    assert!(
        text.ends_with(
            "pessoa:\n[falta esperada de cache: compactação da thread (lidos 0, gravados 30)]\n"
        ),
        "{text}"
    );
}

#[test]
fn a_machine_load_change_shows_in_one_labelled_line() {
    let load = ContentBlock::Machine(trama_core::MachineLoad {
        resources: vec![trama_core::ResourceLoad {
            resource: trama_core::MachineResource::Memory,
            level: trama_core::LoadLevel::Above,
            value: 91,
            limit: 90,
        }],
        turns_open: 3,
        cores: 8,
    });
    let shown = transcript(TurnState::Streaming, vec![(Role::User, vec![load])]);

    let text = transcript_text(&shown, None);

    assert!(
        text.ends_with("pessoa:\n[máquina: memória 91% (teto 90%), 3 turnos abertos]\n"),
        "{text}"
    );
}
