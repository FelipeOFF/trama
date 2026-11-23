//! Os ambientes de cada turno e de cada tool call (R04, R09, R15, J48): o que o turno grava, o
//! bloco que valia antes dele e o apagar da thread, que leva os registros junto.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeMap;

use crate::common::{env, model, text};

use trama_core::{StopReason, Thread, Turn, TurnState};
use trama_db::TurnEnvironments;

const fn completed() -> TurnState {
    TurnState::Completed {
        stop: StopReason::EndTurn,
    }
}

/// O turno que um prompt novo abre na thread sem turno aberto.
fn prompt_again(env: &mut crate::common::Env, thread: &Thread) -> Turn {
    let version = env.version(thread);
    env.db
        .submit_prompt(thread.id, text("de novo"), model(), version)
        .unwrap()
        .turn()
        .unwrap()
        .0
}

fn cited(block: Option<&str>) -> TurnEnvironments {
    TurnEnvironments {
        environments: vec!["vps".to_owned(), "localmachine".to_owned()],
        principal: "vps".to_owned(),
        divergences: vec!["@vps está em main@abc1234; o local está em feat/x@def5678".to_owned()],
        block: block.map(str::to_owned),
    }
}

#[test]
fn a_turn_keeps_its_environments_and_each_tool_call_where_it_ran() {
    let mut env = env();
    let (thread, turn) = env.streaming();

    env.db
        .record_turn_environments(turn.id, &cited(None))
        .unwrap();
    env.db
        .record_turn_environments(turn.id, &cited(Some("bloco")))
        .unwrap();
    env.db
        .record_tool_environment(turn.id, "toolu_1", "vps")
        .unwrap();
    env.db
        .record_tool_environment(turn.id, "toolu_2", "localmachine")
        .unwrap();

    assert_eq!(
        env.db.turn_environments(turn.id).unwrap(),
        Some(cited(Some("bloco")))
    );
    assert_eq!(
        env.db.tool_environments(thread.id).unwrap(),
        BTreeMap::from([
            ("toolu_1".to_owned(), "vps".to_owned()),
            ("toolu_2".to_owned(), "localmachine".to_owned()),
        ])
    );
    assert_eq!(env.db.previous_environment_block(turn.id).unwrap(), None);
}

#[test]
fn the_previous_block_is_the_last_one_an_earlier_turn_of_the_thread_decided() {
    let mut env = env();
    let (thread, first) = env.streaming();
    env.db
        .record_turn_environments(first.id, &cited(Some("primeiro")))
        .unwrap();
    env.db
        .close_turn(first.id, None, completed(), None, env.version(&thread))
        .unwrap();
    let second = prompt_again(&mut env, &thread);
    env.db
        .record_turn_environments(second.id, &cited(None))
        .unwrap();

    assert_eq!(
        env.db.previous_environment_block(second.id).unwrap(),
        Some("primeiro".to_owned())
    );
}

#[test]
fn deleting_a_thread_takes_its_turn_and_tool_environments_along() {
    let mut env = env();
    let (thread, turn) = env.streaming();
    let (other, other_turn) = env.streaming();
    for (turn, thread) in [(&turn, &thread), (&other_turn, &other)] {
        env.db
            .record_turn_environments(turn.id, &cited(Some("bloco")))
            .unwrap();
        env.db
            .record_tool_environment(turn.id, "toolu_1", "vps")
            .unwrap();
        env.db
            .close_turn(turn.id, None, completed(), None, env.version(thread))
            .unwrap();
    }

    // As foreign keys recusariam apagar os turnos com os registros deles ainda no banco.
    env.db.delete_thread(thread.id).unwrap();

    assert!(env.db.thread(thread.id).is_err());
    assert_eq!(
        env.db.turn_environments(other_turn.id).unwrap(),
        Some(cited(Some("bloco")))
    );
    assert_eq!(env.db.tool_environments(other.id).unwrap().len(), 1);
}
