//! Valores gravados que o Trama não reconhece: a leitura falha com erro tipado, sem inventar um
//! valor no lugar.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use common::{Env, env};
use rusqlite::{Connection, params};
use trama_core::{FailureCategory, StopReason, TokenUsage, Turn, TurnState};
use trama_db::DbError;

impl Env {
    /// Grava direto no banco, sem as CHECK do schema, um valor que o Trama não gravaria.
    fn corrupt(&self, sql: &str, id: &[u8; 16]) {
        let raw = Connection::open(self.db_path()).unwrap();
        raw.pragma_update(None, "ignore_check_constraints", true)
            .unwrap();
        assert_eq!(raw.execute(sql, params![id]).unwrap(), 1, "{sql}");
    }

    /// Um turno concluído, com uso de tokens.
    fn completed(&mut self) -> Turn {
        let (thread, turn) = self.streaming();
        let version = self.version(&thread);
        let usage = TokenUsage {
            input: 10,
            output: 20,
            cache_read: 30,
            cache_write: 40,
            cache_write_split: None,
        };
        self.db
            .advance_turn(
                turn.id,
                TurnState::Completed {
                    stop: StopReason::EndTurn,
                },
                Some(usage),
                version,
            )
            .unwrap()
    }
}

fn unknown<T: std::fmt::Debug>(result: Result<T, DbError>) -> (&'static str, String) {
    match result {
        Err(DbError::UnknownValue { column, value }) => (column, value),
        other => panic!("esperava UnknownValue, veio {other:?}"),
    }
}

#[test]
fn a_negative_token_count_is_an_unknown_value_and_not_a_flipped_sign() {
    let mut env = env();
    let turn = env.completed();

    env.corrupt(
        "UPDATE turns SET output_tokens = -20 WHERE id = ?1",
        turn.id.as_bytes(),
    );

    assert_eq!(
        unknown(env.db.turn(turn.id)),
        ("turns.output_tokens", "-20".to_owned())
    );
}

#[test]
fn a_negative_mutation_version_is_an_unknown_value_and_not_a_flipped_sign() {
    let mut env = env();
    let thread = env.thread();

    env.corrupt(
        "UPDATE threads SET mutation_version = -3 WHERE id = ?1",
        thread.id.as_bytes(),
    );

    assert_eq!(
        unknown(env.db.thread(thread.id)),
        ("threads.mutation_version", "-3".to_owned())
    );
}

#[test]
fn an_unknown_turn_state_is_an_unknown_value() {
    let mut env = env();
    let (_, turn) = env.prompted();

    env.corrupt(
        "UPDATE turns SET state = 'paused' WHERE id = ?1",
        turn.id.as_bytes(),
    );

    assert_eq!(
        unknown(env.db.turn(turn.id)),
        ("turns.state", "paused".to_owned())
    );
}

#[test]
fn a_waiting_turn_without_a_return_time_is_an_unknown_value() {
    let mut env = env();
    let (_, turn) = env.prompted();

    env.corrupt(
        "UPDATE turns SET state = 'waiting', resume_at = NULL WHERE id = ?1",
        turn.id.as_bytes(),
    );

    assert_eq!(
        unknown(env.db.turn(turn.id)),
        ("turns.resume_at", "NULL".to_owned())
    );
}

#[test]
fn an_unknown_stop_reason_is_an_unknown_value() {
    let mut env = env();
    let turn = env.completed();

    env.corrupt(
        "UPDATE turns SET stop_reason = 'timeout' WHERE id = ?1",
        turn.id.as_bytes(),
    );

    assert_eq!(
        unknown(env.db.turn(turn.id)),
        ("turns.stop_reason", "timeout".to_owned())
    );
}

#[test]
fn an_unknown_failure_category_is_an_unknown_value() {
    let mut env = env();
    let (thread, turn) = env.prompted();
    let version = env.version(&thread);
    let failed = TurnState::Failed {
        category: FailureCategory::Network,
        message: "caiu".to_owned(),
        resume_at: None,
    };
    env.db.advance_turn(turn.id, failed, None, version).unwrap();

    env.corrupt(
        "UPDATE turns SET failure_category = 'cosmic_ray' WHERE id = ?1",
        turn.id.as_bytes(),
    );

    assert_eq!(
        unknown(env.db.turn(turn.id)),
        ("turns.failure_category", "cosmic_ray".to_owned())
    );
}

#[test]
fn an_unknown_message_role_is_an_unknown_value() {
    let mut env = env();
    let (thread, turn) = env.prompted();
    let message = &env.db.load_transcript(thread.id).unwrap().turns[0].messages[0];
    assert_eq!(message.turn_id, turn.id);

    env.corrupt(
        "UPDATE messages SET role = 'tool' WHERE id = ?1",
        message.id.as_bytes(),
    );

    assert_eq!(
        unknown(env.db.load_transcript(thread.id)),
        ("messages.role", "tool".to_owned())
    );
}

#[test]
fn an_unknown_checkout_vcs_or_identity_is_an_unknown_value() {
    let env = env();
    let checkout = env.opened.checkout.id;
    let workspace = env.opened.workspace.id;

    env.corrupt(
        "UPDATE checkouts SET vcs = 'svn' WHERE id = ?1",
        checkout.as_bytes(),
    );
    assert_eq!(
        unknown(env.db.checkouts(workspace)),
        ("checkouts.vcs", "svn".to_owned())
    );

    env.corrupt(
        "UPDATE checkouts SET vcs = 'none', identity = 'inode' WHERE id = ?1",
        checkout.as_bytes(),
    );
    assert_eq!(
        unknown(env.db.checkouts(workspace)),
        ("checkouts.identity", "inode".to_owned())
    );
}
