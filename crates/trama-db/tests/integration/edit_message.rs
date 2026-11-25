//! Editing an earlier message (#141) at the database: one transaction that refuses an open turn
//! or a message of another thread, and leaves the new turn unread.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common::{self, env, model, text};

use trama_core::{StopReason, Thread, TurnState};
use trama_db::DbError;

const fn completed() -> TurnState {
    TurnState::Completed {
        stop: StopReason::EndTurn,
    }
}

/// A thread whose first turn, prompted with "primeiro", ended.
fn answered(env: &mut common::Env) -> Thread {
    let (thread, turn) = env.streaming();
    let version = env.version(&thread);
    env.db
        .close_turn(turn.id, None, completed(), None, version)
        .unwrap();
    thread
}

#[test]
fn an_open_turn_refuses_the_edit_and_nothing_changes() {
    let mut env = env();
    let (thread, _) = env.streaming();
    let before = env.db.load_transcript(thread.id).unwrap();
    let prompt = before.turns[0].messages[0].id;
    let version = env.version(&thread);

    let refused = env
        .db
        .edit_message(thread.id, prompt, text("outro"), model(), version)
        .unwrap_err();

    assert!(
        matches!(refused, DbError::EditWhileRunning { .. }),
        "{refused:?}"
    );
    assert_eq!(env.db.load_transcript(thread.id).unwrap(), before);
    assert_eq!(env.version(&thread), version);
}

#[test]
fn a_message_of_another_thread_is_not_found_in_this_one() {
    let mut env = env();
    let first = answered(&mut env);
    let other = answered(&mut env);
    let prompt = env.db.load_transcript(other.id).unwrap().turns[0].messages[0].id;
    let version = env.version(&first);

    let refused = env
        .db
        .edit_message(first.id, prompt, text("outro"), model(), version)
        .unwrap_err();

    assert!(matches!(refused, DbError::NotFound { .. }), "{refused:?}");
}

#[test]
fn the_new_turn_takes_the_place_of_the_removed_one_and_is_unread_when_it_ends() {
    let mut env = env();
    let thread = answered(&mut env);
    env.db.mark_thread_opened(thread.id).unwrap();
    let prompt = env.db.load_transcript(thread.id).unwrap().turns[0].messages[0].id;
    let version = env.version(&thread);

    let (turn, edited) = env
        .db
        .edit_message(thread.id, prompt, text("editado"), model(), version)
        .unwrap();
    let version = env.version(&thread);
    env.db
        .advance_turn(turn.id, TurnState::Streaming, None, version)
        .unwrap();
    let version = env.version(&thread);
    env.db
        .close_turn(turn.id, None, completed(), None, version)
        .unwrap();

    assert_eq!(edited.content, text("editado"));
    let transcript = env.db.load_transcript(thread.id).unwrap();
    assert_eq!(transcript.turns.len(), 1);
    assert_eq!(transcript.turns[0].turn.id, turn.id);
    assert!(env.db.thread_state(thread.id).unwrap().unread);
}
