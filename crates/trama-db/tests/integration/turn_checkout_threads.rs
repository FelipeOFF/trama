//! O que cada turno grava das outras threads do checkout (#127): as raízes da última conferência,
//! o bloco que vale nele, o bloco que valia antes dele e o apagar da thread, que leva o registro.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common::{Env, env, model, text};

use trama_core::{Thread, ThreadId, Turn, TurnState};
use trama_db::TurnCheckoutThreads;

/// Fecha o turno aberto e abre outro na thread.
fn next_turn(env: &mut Env, thread: &Thread, turn: &Turn) -> Turn {
    let version = env.version(thread);
    env.db
        .advance_turn(turn.id, TurnState::Cancelled, None, version)
        .unwrap();
    let version = env.version(thread);
    env.db
        .submit_prompt(thread.id, text("de novo"), model(), version)
        .unwrap()
        .turn()
        .unwrap()
        .0
}

fn seen(threads: &[ThreadId], block: Option<&str>) -> TurnCheckoutThreads {
    TurnCheckoutThreads {
        threads: threads.to_vec(),
        block: block.map(str::to_owned),
    }
}

#[test]
fn a_turn_keeps_what_it_saw_and_the_next_turn_finds_the_last_block() {
    let mut env = env();
    let (thread, first) = env.streaming();
    let other = env.thread();
    assert_eq!(env.db.turn_checkout_threads(first.id).unwrap(), None);
    assert_eq!(env.db.previous_checkout_block(first.id).unwrap(), None);

    env.db
        .record_turn_checkout_threads(first.id, &seen(&[other.id], None))
        .unwrap();
    env.db
        .record_turn_checkout_threads(first.id, &seen(&[other.id], Some("bloco")))
        .unwrap();
    let second = next_turn(&mut env, &thread, &first);
    env.db
        .record_turn_checkout_threads(second.id, &seen(&[], Some("bloco")))
        .unwrap();
    let third = next_turn(&mut env, &thread, &second);
    env.db
        .record_turn_checkout_threads(third.id, &seen(&[], None))
        .unwrap();
    let fourth = next_turn(&mut env, &thread, &third);

    assert_eq!(
        env.db.turn_checkout_threads(first.id).unwrap(),
        Some(seen(&[other.id], Some("bloco")))
    );
    assert_eq!(env.db.previous_checkout_block(first.id).unwrap(), None);
    assert_eq!(
        env.db
            .previous_checkout_block(second.id)
            .unwrap()
            .as_deref(),
        Some("bloco")
    );
    assert_eq!(
        env.db
            .previous_checkout_block(fourth.id)
            .unwrap()
            .as_deref(),
        Some("bloco"),
        "um turno sem bloco não apaga o que valia"
    );
}

#[test]
fn deleting_the_thread_takes_what_its_turns_saw() {
    let mut env = env();
    let (thread, turn) = env.streaming();
    let other = env.thread();
    env.db
        .record_turn_checkout_threads(turn.id, &seen(&[other.id], Some("bloco")))
        .unwrap();
    let version = env.version(&thread);
    env.db
        .advance_turn(turn.id, TurnState::Cancelled, None, version)
        .unwrap();

    env.db.delete_thread(thread.id).unwrap();

    let left: i64 = rusqlite::Connection::open(env.db_path())
        .unwrap()
        .query_row("SELECT count(*) FROM turn_checkout_threads", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(left, 0);
}
