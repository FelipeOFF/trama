//! Turnos e transcript: prompt, estados, mensagens, um turno aberto por thread, status derivado,
//! prompt recusado e a mutation_version dos turnos e das mensagens.

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

use rusqlite::Connection;
use tempfile::TempDir;
use trama_core::{
    ContentBlock, FailureCategory, FixedClock, ModelRef, MutationVersion, Role, StopReason, Thread,
    ThreadStatus, Timestamp, TokenUsage, TurnState,
};
use trama_db::{Db, DbError, Opened};

const START: Timestamp = Timestamp::from_millis(1_763_312_400_000);

struct Env {
    dir: TempDir,
    clock: Arc<FixedClock>,
    db: Db,
    opened: Opened,
}

fn env() -> Env {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(FixedClock::at(START));
    let mut db = Db::open(&dir.path().join("trama.db"), clock.clone()).unwrap();
    let root = dir.path().join("projeto");
    fs::create_dir(&root).unwrap();
    let opened = db.open_dir(&root).unwrap();
    Env {
        dir,
        clock,
        db,
        opened,
    }
}

impl Env {
    fn db_path(&self) -> PathBuf {
        self.dir.path().join("trama.db")
    }

    fn reopen(&mut self) {
        self.db = Db::open(&self.db_path(), self.clock.clone()).unwrap();
    }

    fn thread(&mut self) -> Thread {
        self.db
            .create_thread(self.opened.checkout.id, Some("Thread"))
            .unwrap()
    }

    fn version(&self, thread: &Thread) -> MutationVersion {
        self.db.thread(thread.id).unwrap().mutation_version
    }
}

fn model() -> ModelRef {
    ModelRef {
        provider_id: "anthropic".to_owned(),
        model_id: "claude-opus-5-5".to_owned(),
    }
}

fn text(value: &str) -> Vec<ContentBlock> {
    vec![ContentBlock::Text {
        text: value.to_owned(),
    }]
}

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
    for category in [
        FailureCategory::RateLimited,
        FailureCategory::Auth,
        FailureCategory::InvalidRequest,
        FailureCategory::PromptTooLong,
        FailureCategory::Network,
        FailureCategory::Internal,
    ] {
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
        ContentBlock::Thinking {
            thinking: "vou ler o arquivo".to_owned(),
            signature: Some("sig".to_owned()),
        },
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

    let reopened = env.db.open_dir(&moved).unwrap();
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
