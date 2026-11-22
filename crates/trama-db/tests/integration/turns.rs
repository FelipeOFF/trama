//! Turnos e transcript: prompt, estados, mensagens, um turno aberto por thread, status derivado,
//! prompt recusado, a `mutation_version` dos turnos e das mensagens e as categorias de falha
//! gravadas antes do M3.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::fs;
use std::path::Path;

use common::{START, env, model, text};
use rusqlite::{Connection, params};
use serde_json::json;
use trama_core::external::{
    self, ExternalContent, ExternalEvent, MessageKind, Patch, TerminalPatch, ToolCallPatch,
    ToolCallSection, ToolCallStatus, ToolKind,
};
use trama_core::{
    CheckoutId, ContentBlock, FailureCategory, FixedClock, MessageId, MutationVersion, Reasoning,
    Role, RunnerId, StopReason, ThreadId, ThreadStatus, Timestamp, TokenUsage, TurnId, TurnState,
    WorkspaceId,
};
use trama_db::{Db, DbError, MIGRATIONS};

fn failed() -> TurnState {
    TurnState::Failed {
        category: FailureCategory::Overloaded,
        message: "provider sobrecarregado".to_owned(),
        resume_at: None,
    }
}

#[test]
fn a_prompt_opens_a_pending_turn_with_the_user_message_on_the_single_local_runner() {
    let mut env = env();
    let first = env.thread();
    let second = env.thread();
    let runners_before: i64 = Connection::open(env.db_path())
        .unwrap()
        .query_row("SELECT count(*) FROM runners", [], |row| row.get(0))
        .unwrap();

    let (turn, message) = env
        .db
        .submit_prompt(first.id, text("oi"), model(), first.mutation_version)
        .unwrap()
        .turn()
        .unwrap();
    let (other, _) = env
        .db
        .submit_prompt(second.id, text("olá"), model(), second.mutation_version)
        .unwrap()
        .turn()
        .unwrap();

    assert_eq!(runners_before, 0, "o runner só nasce no primeiro pedido");
    assert_eq!(turn.state, TurnState::Pending);
    assert_eq!(turn.index, 0);
    assert_eq!(message.role, Role::User);
    assert_eq!(message.seq, 0);
    assert_eq!(message.turn_id, turn.id);
    assert_eq!(message.content, text("oi"));
    let runner = env.db.local_runner().unwrap();
    assert_eq!(turn.runner_id, runner.id);
    assert_eq!(other.runner_id, runner.id);
    assert_eq!(
        env.db.thread(first.id).unwrap().last_prompted_at,
        Some(START)
    );
}

#[test]
fn turns_move_only_through_the_decided_transitions_and_final_states_stay_final() {
    let mut env = env();
    let thread = env.thread();
    let (turn, _) = env
        .db
        .submit_prompt(thread.id, text("oi"), model(), thread.mutation_version)
        .unwrap()
        .turn()
        .unwrap();
    let resume_at = Timestamp::from_millis(START.as_millis() + 3_600_000);

    let path = [
        TurnState::Streaming,
        TurnState::Waiting { resume_at },
        TurnState::Streaming,
        TurnState::Completed {
            stop: StopReason::EndTurn,
        },
    ];
    for next in path {
        let version = env.version(&thread);
        let advanced = env
            .db
            .advance_turn(turn.id, next.clone(), None, version)
            .unwrap();
        assert_eq!(advanced.state, next);
    }

    let version = env.version(&thread);
    for next in [TurnState::Streaming, TurnState::Cancelled, failed()] {
        assert!(matches!(
            env.db.advance_turn(turn.id, next, None, version),
            Err(DbError::InvalidTransition(_))
        ));
    }
    let raw = Connection::open(env.db_path()).unwrap();
    let error = raw
        .execute(
            "UPDATE turns SET state = 'streaming', stop_reason = NULL, finished_at = NULL",
            [],
        )
        .unwrap_err();
    assert!(error.to_string().contains("estado final"));
}

#[test]
fn pending_cannot_complete_and_waiting_cannot_complete() {
    let mut env = env();
    let thread = env.thread();
    let (turn, _) = env
        .db
        .submit_prompt(thread.id, text("oi"), model(), thread.mutation_version)
        .unwrap()
        .turn()
        .unwrap();
    let completed = TurnState::Completed {
        stop: StopReason::EndTurn,
    };
    let version = env.version(&thread);
    assert!(matches!(
        env.db
            .advance_turn(turn.id, completed.clone(), None, version),
        Err(DbError::InvalidTransition(_))
    ));
    let resume_at = Timestamp::from_millis(START.as_millis() + 1);
    env.db
        .advance_turn(turn.id, TurnState::Waiting { resume_at }, None, version)
        .unwrap();
    let version = env.version(&thread);
    assert!(matches!(
        env.db.advance_turn(turn.id, completed, None, version),
        Err(DbError::InvalidTransition(_))
    ));
}

#[test]
fn a_completed_turn_keeps_its_stop_reason_and_a_failed_turn_its_message_and_category() {
    let mut env = env();
    let first = env.thread();
    let (done, _) = env
        .db
        .submit_prompt(first.id, text("um"), model(), first.mutation_version)
        .unwrap()
        .turn()
        .unwrap();
    for next in [
        TurnState::Streaming,
        TurnState::Completed {
            stop: StopReason::MaxTokens,
        },
    ] {
        let version = env.version(&first);
        env.db.advance_turn(done.id, next, None, version).unwrap();
    }
    let second = env.thread();
    let (broken, _) = env
        .db
        .submit_prompt(second.id, text("dois"), model(), second.mutation_version)
        .unwrap()
        .turn()
        .unwrap();
    let version = env.version(&second);
    env.db
        .advance_turn(broken.id, failed(), None, version)
        .unwrap();

    env.reopen();

    assert_eq!(
        env.db.turn(done.id).unwrap().state,
        TurnState::Completed {
            stop: StopReason::MaxTokens
        }
    );
    assert_eq!(env.db.turn(broken.id).unwrap().state, failed());
    for stop in [
        StopReason::EndTurn,
        StopReason::ToolUse,
        StopReason::StopSequence,
        StopReason::Refusal,
    ] {
        let thread = env.thread();
        let (turn, _) = env
            .db
            .submit_prompt(thread.id, text("x"), model(), thread.mutation_version)
            .unwrap()
            .turn()
            .unwrap();
        let version = env.version(&thread);
        env.db
            .advance_turn(turn.id, TurnState::Streaming, None, version)
            .unwrap();
        let version = env.version(&thread);
        let done = env
            .db
            .advance_turn(turn.id, TurnState::Completed { stop }, None, version)
            .unwrap();
        assert_eq!(done.state, TurnState::Completed { stop });
    }
    for category in FailureCategory::ALL {
        let thread = env.thread();
        let (turn, _) = env
            .db
            .submit_prompt(thread.id, text("x"), model(), thread.mutation_version)
            .unwrap()
            .turn()
            .unwrap();
        let state = TurnState::Failed {
            category,
            message: "falha".to_owned(),
            resume_at: None,
        };
        let version = env.version(&thread);
        let failed = env
            .db
            .advance_turn(turn.id, state.clone(), None, version)
            .unwrap();
        assert_eq!(failed.state, state);
    }
}

#[test]
fn a_turn_keeps_its_position_model_token_usage_and_start_and_finish_instants() {
    let mut env = env();
    let thread = env.thread();
    let usage = TokenUsage {
        input: 1_200,
        output: 340,
        cache_read: 900,
        cache_write: 300,
        cache_write_split: None,
    };
    for index in 0..2u32 {
        let version = env.version(&thread);
        let (turn, _) = env
            .db
            .submit_prompt(thread.id, text("oi"), model(), version)
            .unwrap()
            .turn()
            .unwrap();
        assert_eq!(turn.index, index);
        assert_eq!(turn.started_at, env.db.turn(turn.id).unwrap().started_at);
        env.clock.advance(1_000);
        let version = env.version(&thread);
        env.db
            .advance_turn(turn.id, TurnState::Streaming, None, version)
            .unwrap();
        env.clock.advance(2_000);
        let version = env.version(&thread);
        env.db
            .advance_turn(
                turn.id,
                TurnState::Completed {
                    stop: StopReason::EndTurn,
                },
                Some(usage),
                version,
            )
            .unwrap();
    }

    env.reopen();

    let transcript = env.db.load_transcript(thread.id).unwrap();
    let turns: Vec<_> = transcript.turns.iter().map(|record| &record.turn).collect();
    assert_eq!(turns.len(), 2);
    assert_eq!(turns[0].index, 0);
    assert_eq!(turns[1].index, 1);
    assert_eq!(turns[0].model, model());
    assert_eq!(turns[0].usage, Some(usage));
    assert_eq!(turns[0].started_at, START);
    assert_eq!(
        turns[0].finished_at,
        Some(Timestamp::from_millis(START.as_millis() + 3_000))
    );
    assert_eq!(
        turns[1].started_at,
        Timestamp::from_millis(START.as_millis() + 3_000)
    );
}

#[test]
fn messages_of_every_role_and_block_come_back_the_same_after_reopening() {
    let mut env = env();
    let thread = env.thread();
    let (turn, _) = env
        .db
        .submit_prompt(
            thread.id,
            text("leia o main"),
            model(),
            thread.mutation_version,
        )
        .unwrap()
        .turn()
        .unwrap();
    let assistant = vec![
        ContentBlock::Thinking(Reasoning::Anthropic {
            thinking: "vou ler o arquivo".to_owned(),
            signature: "sig".to_owned(),
        }),
        ContentBlock::ToolUse {
            id: "toolu_1".to_owned(),
            name: "read_file".to_owned(),
            input: serde_json_value(),
        },
    ];
    let tool_result = vec![ContentBlock::ToolResult {
        tool_use_id: "toolu_1".to_owned(),
        content: "fn main() {}".to_owned(),
        is_error: false,
    }];
    for (role, content) in [
        (Role::System, text("seja breve")),
        (Role::Assistant, assistant.clone()),
        (Role::User, tool_result.clone()),
    ] {
        let version = env.version(&thread);
        env.db
            .append_message(turn.id, role, content, version)
            .unwrap();
    }
    let before = env.db.load_transcript(thread.id).unwrap();

    env.reopen();

    let after = env.db.load_transcript(thread.id).unwrap();
    assert_eq!(after.turns, before.turns);
    let messages = &after.turns[0].messages;
    let roles: Vec<_> = messages.iter().map(|message| message.role).collect();
    assert_eq!(
        roles,
        [Role::User, Role::System, Role::Assistant, Role::User]
    );
    assert_eq!(messages[2].content, assistant);
    assert_eq!(messages[3].content, tool_result);
    let seqs: Vec<_> = messages.iter().map(|message| message.seq).collect();
    assert_eq!(seqs, [0, 1, 2, 3]);
}

#[test]
fn every_kind_of_reasoning_comes_back_with_its_opaque_data_intact_after_reopening() {
    let mut env = env();
    let (thread, turn) = env.prompted();
    let reasoning = vec![
        ContentBlock::Thinking(Reasoning::Plain {
            thinking: "lendo o main".to_owned(),
        }),
        ContentBlock::Thinking(Reasoning::Anthropic {
            thinking: String::new(),
            signature: "EosnCkYICxIMMb3LzNrMu+/8w2hUQXcLnbVx3XJ0dGNoRZ==".to_owned(),
        }),
        ContentBlock::Thinking(Reasoning::AnthropicRedacted {
            data: "EmwKAhgBEgy3va3pzix/LafPsn4aDFIT2Xlxh0L5L8rLVyIwxtE3rAFBa8cr3qpP=".to_owned(),
        }),
        ContentBlock::Thinking(Reasoning::Responses {
            id: "rs_6876cf02e0bc8192b74af0fb64b715ff06fa2fcced15a5ac".to_owned(),
            encrypted_content: "gAAAAABoaH_9vK3x1Wm/Lw+QzR8sT2pYc0dVn4uJ6eFgHiKaLbMcNdOe=="
                .to_owned(),
            summary: vec![
                "**Lendo o main**".to_owned(),
                "**Conferindo os testes**".to_owned(),
            ],
        }),
        ContentBlock::Thinking(Reasoning::Gemini {
            thinking: String::new(),
            signature: "CiQB0e2Kb3vX9mN+8pQ/rS7tU6wY5zA4bC3dE2fG1hI0jK==".to_owned(),
        }),
    ];
    let version = env.version(&thread);
    env.db
        .append_message(turn.id, Role::Assistant, reasoning.clone(), version)
        .unwrap();

    env.reopen();

    let transcript = env.db.load_transcript(thread.id).unwrap();
    assert_eq!(transcript.turns[0].messages[1].content, reasoning);
}

#[test]
fn the_content_of_an_external_agent_turn_comes_back_the_same_after_reopening() {
    let mut env = env();
    let (thread, turn) = env.prompted();
    let text = |text: &str| ExternalContent::Text {
        text: text.to_owned(),
    };
    let mut content = Vec::new();
    for event in [
        ExternalEvent::MessageChunk {
            kind: MessageKind::Thought,
            message_id: "m1".to_owned(),
            content: text("Vou rodar os testes."),
        },
        ExternalEvent::MessageChunk {
            kind: MessageKind::Agent,
            message_id: "m1".to_owned(),
            content: text("Rodando os "),
        },
        ExternalEvent::ToolCall(ToolCallPatch {
            title: Patch::Set("cargo test".to_owned()),
            kind: Patch::Set(ToolKind::Execute),
            raw_input: Patch::Set(json!({ "command": "cargo test" })),
            ..ToolCallPatch::new("toolu_1")
        }),
        ExternalEvent::ToolCallContent {
            tool_call_id: "toolu_1".into(),
            section: ToolCallSection::Terminal {
                terminal_id: "term_1".into(),
            },
        },
        ExternalEvent::Terminal(TerminalPatch {
            command: Patch::Set("cargo test".to_owned()),
            ..TerminalPatch::new("term_1")
        }),
        ExternalEvent::TerminalOutput {
            terminal_id: "term_1".into(),
            data: b"\x1b[32mok\x1b[0m \xff\n".to_vec(),
        },
        ExternalEvent::ToolCall(ToolCallPatch {
            status: Patch::Set(ToolCallStatus::Completed),
            ..ToolCallPatch::new("toolu_1")
        }),
        ExternalEvent::MessageChunk {
            kind: MessageKind::Agent,
            message_id: "m1".to_owned(),
            content: text("testes."),
        },
        ExternalEvent::Title(Some("Rodar os testes".to_owned())),
    ] {
        external::apply(&mut content, event);
    }
    let version = env.version(&thread);
    env.db
        .append_message(turn.id, Role::Assistant, content.clone(), version)
        .unwrap();

    env.reopen();

    let transcript = env.db.load_transcript(thread.id).unwrap();
    assert_eq!(transcript.turns[0].messages[1].content, content);
}

fn serde_json_value() -> serde_json::Value {
    serde_json::json!({ "path": "src/main.rs" })
}

#[test]
fn the_database_refuses_a_second_open_turn_in_the_same_thread() {
    let mut env = env();
    let thread = env.thread();
    let (turn, _) = env
        .db
        .submit_prompt(thread.id, text("um"), model(), thread.mutation_version)
        .unwrap()
        .turn()
        .unwrap();
    let resume_at = Timestamp::from_millis(START.as_millis() + 60_000);

    for open in [
        TurnState::Pending,
        TurnState::Streaming,
        TurnState::Waiting { resume_at },
    ] {
        if open != TurnState::Pending {
            let version = env.version(&thread);
            env.db.advance_turn(turn.id, open, None, version).unwrap();
        }
        let version = env.version(&thread);
        let submitted = env
            .db
            .submit_prompt(thread.id, text("outro"), model(), version)
            .unwrap();
        assert!(submitted.queued().is_some(), "o prompt vai para a fila");
        assert_eq!(env.db.load_transcript(thread.id).unwrap().turns.len(), 1);
    }

    let raw = Connection::open(env.db_path()).unwrap();
    let runner: Vec<u8> = raw
        .query_row("SELECT id FROM runners", [], |row| row.get(0))
        .unwrap();
    let error = raw
        .execute(
            "INSERT INTO turns (id, thread_id, turn_index, runner_id, provider_id, model_id, state,
             started_at) VALUES (?1, ?2, 9, ?3, 'p', 'm', 'pending', 0)",
            rusqlite::params![
                trama_core::TurnId::new().as_bytes(),
                thread.id.as_bytes(),
                runner
            ],
        )
        .unwrap_err();
    assert!(error.to_string().contains("UNIQUE"));
}

#[test]
fn the_thread_status_is_derived_from_its_turns() {
    let mut env = env();
    let thread = env.thread();
    assert_eq!(env.db.thread_status(thread.id).unwrap(), ThreadStatus::Idle);

    let (turn, _) = env
        .db
        .submit_prompt(thread.id, text("um"), model(), thread.mutation_version)
        .unwrap()
        .turn()
        .unwrap();
    assert_eq!(
        env.db.thread_status(thread.id).unwrap(),
        ThreadStatus::Running
    );
    let version = env.version(&thread);
    env.db
        .advance_turn(turn.id, failed(), None, version)
        .unwrap();
    assert_eq!(
        env.db.thread_status(thread.id).unwrap(),
        ThreadStatus::Failed
    );

    let version = env.version(&thread);
    let (next, _) = env
        .db
        .submit_prompt(thread.id, text("de novo"), model(), version)
        .unwrap()
        .turn()
        .unwrap();
    let version = env.version(&thread);
    env.db
        .advance_turn(next.id, TurnState::Cancelled, None, version)
        .unwrap();
    assert_eq!(env.db.thread_status(thread.id).unwrap(), ThreadStatus::Idle);
}

#[test]
fn an_archived_thread_or_one_of_an_unavailable_checkout_refuses_prompts() {
    let mut env = env();
    let archived = env.thread();
    let archived = env
        .db
        .set_archived(archived.id, true, archived.mutation_version)
        .unwrap();
    assert!(matches!(
        env.db
            .submit_prompt(archived.id, text("oi"), model(), archived.mutation_version),
        Err(DbError::ThreadArchived { .. })
    ));

    let thread = env.thread();
    fs::rename(&env.opened.checkout.root, env.dir.path().join("movido")).unwrap();
    assert!(matches!(
        env.db
            .submit_prompt(thread.id, text("oi"), model(), thread.mutation_version),
        Err(DbError::CheckoutUnavailable { .. })
    ));
    assert_eq!(
        env.db.thread(thread.id).unwrap(),
        thread,
        "nada foi gravado"
    );
}

#[test]
fn threads_of_an_unavailable_checkout_stay_listed_and_accept_prompts_after_reopening_it() {
    let mut env = env();
    let thread = env.thread();
    let moved = env.dir.path().join("movido");
    fs::rename(&env.opened.checkout.root, &moved).unwrap();

    let listed: Vec<_> = env
        .db
        .list_threads(env.opened.workspace.id, false)
        .unwrap()
        .into_iter()
        .map(|thread| thread.id)
        .collect();
    assert_eq!(listed, [thread.id]);

    let reopened = env.db.open_workspace(&moved).unwrap();
    assert_eq!(reopened.checkout.id, env.opened.checkout.id);
    let (turn, _) = env
        .db
        .submit_prompt(thread.id, text("oi"), model(), thread.mutation_version)
        .unwrap()
        .turn()
        .unwrap();
    assert_eq!(turn.state, TurnState::Pending);
}

#[test]
fn each_persisted_turn_or_message_mutation_raises_the_thread_mutation_version() {
    let mut env = env();
    let thread = env.thread();
    assert_eq!(thread.mutation_version, MutationVersion::new(0));

    let (turn, _) = env
        .db
        .submit_prompt(thread.id, text("um"), model(), thread.mutation_version)
        .unwrap()
        .turn()
        .unwrap();
    assert_eq!(env.version(&thread), MutationVersion::new(1));
    env.db
        .advance_turn(turn.id, TurnState::Streaming, None, MutationVersion::new(1))
        .unwrap();
    assert_eq!(env.version(&thread), MutationVersion::new(2));
    env.db
        .append_message(
            turn.id,
            Role::Assistant,
            text("oi"),
            MutationVersion::new(2),
        )
        .unwrap();
    assert_eq!(env.version(&thread), MutationVersion::new(3));

    let before = env.db.load_transcript(thread.id).unwrap();
    let stale = MutationVersion::new(2);
    assert!(matches!(
        env.db
            .append_message(turn.id, Role::Assistant, text("velha"), stale),
        Err(DbError::Conflict { .. })
    ));
    assert!(matches!(
        env.db
            .advance_turn(turn.id, TurnState::Cancelled, None, stale),
        Err(DbError::Conflict { .. })
    ));
    assert_eq!(env.db.load_transcript(thread.id).unwrap(), before);
}

#[test]
fn a_finished_turn_takes_no_more_messages() {
    let mut env = env();
    let thread = env.thread();
    let (turn, _) = env
        .db
        .submit_prompt(thread.id, text("um"), model(), thread.mutation_version)
        .unwrap()
        .turn()
        .unwrap();
    let version = env.version(&thread);
    env.db
        .advance_turn(turn.id, TurnState::Cancelled, None, version)
        .unwrap();
    let version = env.version(&thread);
    assert!(matches!(
        env.db
            .append_message(turn.id, Role::Assistant, text("tarde"), version),
        Err(DbError::TurnClosed { .. })
    ));
}

/// Um banco gravado antes do M3, no schema 7, com o checkout em `root` e uma thread com um turno
/// `failed` por categoria antiga, cada um com a mensagem do prompt. Devolve a thread e os turnos.
fn database_before_m3(path: &Path, root: &Path, categories: &[&str]) -> (ThreadId, Vec<TurnId>) {
    let conn = Connection::open(path).unwrap();
    conn.pragma_update(None, "foreign_keys", true).unwrap();
    for migration in &MIGRATIONS[..7] {
        conn.execute_batch(migration.sql).unwrap();
    }
    conn.pragma_update(None, "user_version", 7).unwrap();
    let (workspace, checkout) = (WorkspaceId::new(), CheckoutId::new());
    let (thread, runner) = (ThreadId::new(), RunnerId::new());
    conn.execute(
        "INSERT INTO workspaces (id, name, created_at, last_opened_at) VALUES (?1, 'app', 0, 0)",
        [workspace.as_bytes()],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO checkouts (id, workspace_id, root_path, vcs, identity, created_at,
         last_opened_at, workspace_root) VALUES (?1, ?2, ?3, 'none', 'marker', 0, 0, 1)",
        params![
            checkout.as_bytes(),
            workspace.as_bytes(),
            root.to_str().unwrap()
        ],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO threads (id, workspace_id, checkout_id, created_at, updated_at)
         VALUES (?1, ?2, ?3, 0, 0)",
        params![thread.as_bytes(), workspace.as_bytes(), checkout.as_bytes()],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO runners (id, kind, name, created_at) VALUES (?1, 'local', 'local', 0)",
        [runner.as_bytes()],
    )
    .unwrap();
    let turns = categories
        .iter()
        .enumerate()
        .map(|(index, category)| {
            let turn = TurnId::new();
            conn.execute(
                "INSERT INTO turns (id, thread_id, turn_index, runner_id, provider_id, model_id,
                 state, failure_category, failure_message, started_at, finished_at)
                 VALUES (?1, ?2, ?3, ?4, 'anthropic', 'claude', 'failed', ?5, ?6, 0, 1)",
                params![
                    turn.as_bytes(),
                    thread.as_bytes(),
                    i64::try_from(index).unwrap(),
                    runner.as_bytes(),
                    category,
                    format!("falhou com {category}")
                ],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO messages (id, thread_id, turn_id, seq, role, content_json,
                 content_version, created_at) VALUES (?1, ?2, ?3, 0, 'user', ?4, 2, 0)",
                params![
                    MessageId::new().as_bytes(),
                    thread.as_bytes(),
                    turn.as_bytes(),
                    r#"{"blocks":[{"type":"text","text":"prompt"}]}"#
                ],
            )
            .unwrap();
            turn
        })
        .collect();
    (thread, turns)
}

#[test]
fn a_turn_stored_with_auth_before_the_m3_reads_as_authentication_and_the_others_keep_their_name() {
    let dir = tempfile::tempdir().unwrap();
    let (path, root) = (dir.path().join("m2.db"), dir.path().join("projeto"));
    fs::create_dir(&root).unwrap();
    let old = [
        ("auth", FailureCategory::Authentication),
        ("rate_limited", FailureCategory::RateLimited),
        ("overloaded", FailureCategory::Overloaded),
        ("invalid_request", FailureCategory::InvalidRequest),
        (
            "prompt_too_long",
            FailureCategory::PromptTooLong { tokens: None },
        ),
        ("network", FailureCategory::Network),
        ("internal", FailureCategory::Internal),
    ];
    let (thread, turns) = database_before_m3(&path, &root, &old.map(|(name, _)| name));

    let mut db = Db::open(&path, FixedClock::at(START)).unwrap();

    for ((name, category), turn) in old.iter().zip(&turns) {
        assert_eq!(
            db.turn(*turn).unwrap().state,
            TurnState::Failed {
                category: *category,
                message: format!("falhou com {name}"),
                resume_at: None,
            },
            "{name}"
        );
    }
    let transcript = db.load_transcript(thread).unwrap();
    let kept: Vec<_> = transcript
        .turns
        .iter()
        .map(|record| (record.turn.id, record.messages[0].content.clone()))
        .collect();
    let expected: Vec<_> = turns.iter().map(|turn| (*turn, text("prompt"))).collect();
    assert_eq!(kept, expected);
    let (next, _) = db
        .submit_prompt(thread, text("de novo"), model(), MutationVersion::INITIAL)
        .unwrap()
        .turn()
        .unwrap();
    assert_eq!(next.index as usize, old.len());
}

#[test]
fn a_message_put_at_the_start_of_an_open_turn_comes_before_the_ones_it_has() {
    let mut env = env();
    let thread = env.thread();
    let (turn, prompt) = env
        .db
        .submit_prompt(
            thread.id,
            text("o prompt"),
            model(),
            thread.mutation_version,
        )
        .unwrap()
        .turn()
        .unwrap();
    let version = env.version(&thread);
    env.db
        .append_message(turn.id, Role::User, text("da fila"), version)
        .unwrap();
    let version = env.version(&thread);

    let first = env
        .db
        .prepend_message(turn.id, Role::User, text("o contexto"), version)
        .unwrap();

    let transcript = env.db.load_transcript(thread.id).unwrap();
    let messages = &transcript.turns[0].messages;
    let texts: Vec<&[ContentBlock]> = messages
        .iter()
        .map(|message| message.content.as_slice())
        .collect();
    assert_eq!(
        texts,
        [
            text("o contexto").as_slice(),
            text("o prompt").as_slice(),
            text("da fila").as_slice(),
        ]
    );
    assert_eq!(messages[0].id, first.id);
    assert_eq!(first.seq, 0);
    assert_eq!(messages[1].id, prompt.id);
    let seqs: Vec<u32> = messages.iter().map(|message| message.seq).collect();
    assert_eq!(seqs, [0, 1, 2]);
    assert!(matches!(
        env.db
            .prepend_message(turn.id, Role::User, text("velha"), version),
        Err(DbError::Conflict { .. })
    ));
    let version = env.version(&thread);
    env.db
        .advance_turn(turn.id, TurnState::Cancelled, None, version)
        .unwrap();
    let version = env.version(&thread);
    assert!(
        env.db
            .prepend_message(turn.id, Role::User, text("tarde"), version)
            .is_err()
    );
}
