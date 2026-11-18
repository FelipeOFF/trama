//! O esforço faz parte do modelo persistido e acompanha os turnos abertos pela fila.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use common::{env, model, text};
use trama_core::{Effort, TurnState};
use trama_db::Db;

#[test]
fn every_effort_survives_reopening_and_is_inherited_by_the_queued_turn() {
    let mut env = env();
    for effort in Effort::ALL {
        let thread = env.thread();
        let mut chosen = model();
        chosen.effort = Some(effort);
        let turn = env
            .db
            .submit_prompt(
                thread.id,
                text("primeiro"),
                chosen.clone(),
                thread.mutation_version,
            )
            .unwrap()
            .turn()
            .unwrap()
            .0;
        env.db
            .submit_prompt(thread.id, text("na fila"), model(), env.version(&thread))
            .unwrap();
        env.db
            .advance_turn(turn.id, TurnState::Cancelled, None, env.version(&thread))
            .unwrap();

        env.reopen();

        let transcript = env.db.load_transcript(thread.id).unwrap();
        assert_eq!(transcript.turns.len(), 2);
        for record in transcript.turns {
            assert_eq!(record.turn.model, chosen);
        }
    }
}

#[test]
fn upgrading_a_database_without_effort_keeps_existing_turns_and_messages() {
    let mut env = env();
    let (thread, turn) = env.prompted();
    let before = env.db.load_transcript(thread.id).unwrap();
    let conn = rusqlite::Connection::open(env.db_path()).unwrap();
    conn.execute_batch(
        "ALTER TABLE turns DROP COLUMN lease_expires_at;
         ALTER TABLE turns DROP COLUMN lease_owner;
         ALTER TABLE turns DROP COLUMN model_effort;
         DELETE FROM schema_migrations WHERE version >= 9;
         PRAGMA user_version = 8;",
    )
    .unwrap();
    drop(conn);

    let upgraded = Db::open(&env.db_path(), env.clock.clone()).unwrap();

    assert_eq!(upgraded.turn(turn.id).unwrap().model.effort, None);
    assert_eq!(upgraded.load_transcript(thread.id).unwrap(), before);
}
