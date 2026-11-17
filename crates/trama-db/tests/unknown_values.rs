//! Valores gravados que o Trama não reconhece: a leitura falha com erro tipado, sem inventar um
//! valor no lugar.

mod common;

use common::{Env, env};
use rusqlite::{Connection, params};
use trama_core::{StopReason, TokenUsage, Turn, TurnState};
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
