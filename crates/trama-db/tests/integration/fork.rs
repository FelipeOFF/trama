//! The fork of a thread (#142) at the database: the copied turns keep their compactions, mapped to
//! the copied messages, a message of another thread is not found, and the origin stays as it was.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common::{env, text};

use trama_core::{CompactionContent, Role, StopReason, TurnState};
use trama_db::{DbError, ForkKind};

#[test]
fn a_fork_keeps_the_compactions_of_the_messages_it_copies() {
    let mut env = env();
    let (thread, turn) = env.streaming();
    let prompt = env.db.load_transcript(thread.id).unwrap().turns[0].messages[0].id;
    let version = env.version(&thread);
    let reply = env
        .db
        .append_message(turn.id, Role::Assistant, text("feito"), version)
        .unwrap();
    let version = env.version(&thread);
    env.db
        .record_compaction(
            turn.id,
            prompt,
            CompactionContent::Summary {
                text: "resumo".to_owned(),
            },
            version,
        )
        .unwrap();
    let version = env.version(&thread);
    env.db
        .close_turn(
            turn.id,
            None,
            TurnState::Completed {
                stop: StopReason::EndTurn,
            },
            None,
            version,
        )
        .unwrap();
    let before = env.db.load_transcript(thread.id).unwrap();

    let whole = env
        .db
        .fork_thread(thread.id, Some(reply.id), ForkKind::Review)
        .unwrap();
    let only_prompt = env
        .db
        .fork_thread(thread.id, Some(prompt), ForkKind::Plain)
        .unwrap();

    let copied = env.db.load_transcript(whole.id).unwrap();
    let record = &copied.turns[0];
    assert_eq!(record.messages.len(), 2);
    assert_eq!(record.turn.state, before.turns[0].turn.state);
    assert_eq!(record.compactions.len(), 1);
    assert_eq!(record.compactions[0].through, record.messages[0].id);
    assert_eq!(record.compactions[0].thread_id, whole.id);
    assert_eq!(
        record.compactions[0].content,
        before.turns[0].compactions[0].content
    );
    let cut = env.db.load_transcript(only_prompt.id).unwrap();
    assert_eq!(cut.turns[0].messages.len(), 1);
    assert_eq!(
        cut.turns[0].messages[0].content,
        before.turns[0].messages[0].content
    );
    assert_eq!(cut.turns[0].compactions.len(), 1);
    assert_eq!(env.db.load_transcript(thread.id).unwrap(), before);
}

#[test]
fn a_message_of_another_thread_is_not_found_in_the_one_forked() {
    let mut env = env();
    let (first, _) = env.streaming();
    let (other, _) = env.streaming();
    let message = env.db.load_transcript(other.id).unwrap().turns[0].messages[0].id;

    let refused = env
        .db
        .fork_thread(first.id, Some(message), ForkKind::Plain)
        .unwrap_err();

    assert!(matches!(refused, DbError::NotFound { .. }), "{refused:?}");
}
