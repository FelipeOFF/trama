//! Turno em waiting por limite de uso: a espera, a falha, a retomada automática e os turnos
//! prontos para retomar depois de reabrir o banco.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use common::{Env, START, env, model, text};
use trama_core::{
    FailureCategory, Role, Thread, ThreadStatus, Timestamp, TokenUsage, Turn, TurnState,
};
use trama_db::{DbError, TurnReply};

const HOUR: i64 = 3_600_000;

impl Env {
    /// O limite de uso com a retomada automática ligada.
    fn limit(&mut self, thread: &Thread, turn: &Turn, resume_at: Option<Timestamp>) -> Turn {
        self.limit_with(thread, turn, resume_at, true)
    }

    fn limit_with(
        &mut self,
        thread: &Thread,
        turn: &Turn,
        resume_at: Option<Timestamp>,
        auto_resume: bool,
    ) -> Turn {
        let version = self.version(thread);
        self.db
            .hit_usage_limit(
                turn.id,
                resume_at,
                auto_resume,
                "limite semanal atingido",
                version,
            )
            .unwrap()
    }
}

const fn at(offset: i64) -> Timestamp {
    Timestamp::from_millis(START.as_millis() + offset)
}

#[test]
fn a_usage_limit_with_a_return_time_waits_until_it_and_resuming_goes_back_to_streaming() {
    let mut env = env();
    let (thread, turn) = env.streaming();

    let waiting = env.limit(&thread, &turn, Some(at(HOUR)));
    assert_eq!(
        waiting.state,
        TurnState::Waiting {
            resume_at: at(HOUR)
        }
    );
    assert_eq!(waiting.finished_at, None);

    env.clock.advance(HOUR);
    let version = env.version(&thread);
    let resumed = env.db.resume_turn(turn.id, version).unwrap();
    assert_eq!(resumed.state, TurnState::Streaming);
}

#[test]
fn a_usage_limit_without_a_return_time_fails_as_rate_limited() {
    let mut env = env();
    let (thread, turn) = env.streaming();

    let failed = env.limit(&thread, &turn, None);

    assert_eq!(
        failed.state,
        TurnState::Failed {
            category: FailureCategory::RateLimited,
            message: "limite semanal atingido".to_owned(),
            resume_at: None,
        }
    );
    assert!(failed.finished_at.is_some());
}

#[test]
fn with_auto_resume_off_a_usage_limit_fails_and_keeps_the_return_time() {
    let mut env = env();
    let (thread, turn) = env.streaming();

    let failed = env.limit_with(&thread, &turn, Some(at(HOUR)), false);

    assert_eq!(
        failed.state,
        TurnState::Failed {
            category: FailureCategory::RateLimited,
            message: "limite semanal atingido".to_owned(),
            resume_at: Some(at(HOUR)),
        }
    );
    env.reopen();
    assert_eq!(env.db.turn(turn.id).unwrap().state, failed.state);
}

#[test]
fn after_reopening_a_waiting_turn_whose_time_has_passed_is_ready_to_resume_at_once() {
    let mut env = env();
    let (first_thread, due) = env.streaming();
    let (second_thread, later) = env.streaming();
    env.limit(&first_thread, &due, Some(at(HOUR)));
    env.limit(&second_thread, &later, Some(at(3 * HOUR)));

    env.clock.advance(2 * HOUR);
    env.reopen();

    let ready: Vec<_> = env
        .db
        .turns_ready_to_resume()
        .unwrap()
        .into_iter()
        .map(|turn| turn.id)
        .collect();
    assert_eq!(ready, [due.id]);
    let version = env.version(&first_thread);
    assert_eq!(
        env.db.resume_turn(due.id, version).unwrap().state,
        TurnState::Streaming
    );
    assert!(env.db.turns_ready_to_resume().unwrap().is_empty());
}

#[test]
fn a_waiting_turn_counts_as_open_so_the_thread_runs_and_no_second_turn_opens() {
    let mut env = env();
    let (thread, turn) = env.streaming();
    env.limit(&thread, &turn, Some(at(HOUR)));

    assert_eq!(
        env.db.thread_status(thread.id).unwrap(),
        ThreadStatus::Running
    );
    let version = env.version(&thread);
    let submitted = env
        .db
        .submit_prompt(thread.id, text("e agora?"), model(), version)
        .unwrap();
    assert!(submitted.queued().is_some());
    assert_eq!(env.db.load_transcript(thread.id).unwrap().turns.len(), 1);
}

#[test]
fn only_a_waiting_turn_can_be_resumed() {
    let mut env = env();
    let (thread, turn) = env.streaming();
    let version = env.version(&thread);
    assert!(matches!(
        env.db.resume_turn(turn.id, version),
        Err(DbError::NotWaiting { .. })
    ));
}

#[test]
fn pausing_puts_the_turn_in_waiting_with_the_reply_and_the_usage_in_one_write() {
    let mut env = env();
    let (thread, turn) = env.streaming();
    let version = env.version(&thread);
    let partial = env
        .db
        .append_message(turn.id, Role::Assistant, text("Olá"), version)
        .unwrap();
    let usage = TokenUsage {
        input: 12,
        output: 3,
        ..TokenUsage::default()
    };

    let version = env.version(&thread);
    let waiting = env
        .db
        .pause_turn(
            turn.id,
            Some(TurnReply::Replace {
                message: partial.id,
                content: Vec::new(),
            }),
            at(HOUR),
            Some(usage),
            version,
        )
        .unwrap();

    assert_eq!(
        waiting.state,
        TurnState::Waiting {
            resume_at: at(HOUR)
        }
    );
    assert_eq!(waiting.usage, Some(usage));
    assert_eq!(waiting.finished_at, None);
    assert!(env.version(&thread) > version);
    let transcript = env.db.load_transcript(thread.id).unwrap();
    assert_eq!(transcript.turns[0].messages.len(), 1);
    assert_eq!(transcript.turns[0].turn, waiting);
}

#[test]
fn pausing_a_finished_turn_is_refused_and_writes_nothing() {
    let mut env = env();
    let (thread, turn) = env.streaming();
    let version = env.version(&thread);
    env.db
        .advance_turn(turn.id, TurnState::Cancelled, None, version)
        .unwrap();

    let version = env.version(&thread);
    let refused = env.db.pause_turn(
        turn.id,
        Some(TurnReply::Append(text("tarde"))),
        at(HOUR),
        None,
        version,
    );

    assert!(matches!(refused, Err(DbError::TurnClosed { .. })));
    assert_eq!(env.version(&thread), version);
    let transcript = env.db.load_transcript(thread.id).unwrap();
    assert_eq!(transcript.turns[0].messages.len(), 1);
}
