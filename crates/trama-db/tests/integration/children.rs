//! The child threads of the subagents (H11) as the sidebar reads them (#169): whether the
//! subagent started working, whether its last turn was stopped, and the child of a session.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common::{env, model};

use trama_core::TurnState;
use trama_core::external::SessionId;

#[test]
fn a_subagent_thread_says_whether_it_started_and_whether_its_last_turn_was_stopped() {
    let mut env = env();
    let (parent, _) = env.streaming();
    let version = env.version(&parent);
    let queued = env
        .db
        .child_thread(parent.id, &SessionId::new("queued"), version)
        .unwrap();
    let version = env.version(&parent);
    let stopped = env
        .db
        .child_thread(parent.id, &SessionId::new("stopped"), version)
        .unwrap();
    let version = env.version(&stopped);
    let turn = env
        .db
        .start_child_turn(stopped.id, &model(), version)
        .unwrap();
    let version = env.version(&stopped);
    env.db
        .close_turn(turn.id, None, TurnState::Cancelled, None, version)
        .unwrap();

    let (_, visible, _) = env.db.instance_threads_with_archive().unwrap();
    let state = |id| {
        visible
            .iter()
            .find(|row| row.thread.id == id)
            .unwrap()
            .state
    };
    assert!(!state(queued.id).started);
    assert!(!state(queued.id).stopped);
    assert!(state(stopped.id).started);
    assert!(state(stopped.id).stopped);
    assert!(state(parent.id).started);
    assert!(!state(parent.id).stopped);
    let read = env.db.thread_state(stopped.id).unwrap();
    assert!(read.started && read.stopped);
    assert!(!env.db.thread_state(queued.id).unwrap().started);
}

#[test]
fn the_child_of_a_session_is_found_below_its_parent() {
    let mut env = env();
    let (parent, _) = env.streaming();
    let version = env.version(&parent);
    let child = env
        .db
        .child_thread(parent.id, &SessionId::new("child-1"), version)
        .unwrap();

    assert_eq!(
        env.db
            .subagent_thread(parent.id, &SessionId::new("child-1"))
            .unwrap(),
        Some(child.id)
    );
    assert_eq!(
        env.db
            .subagent_thread(parent.id, &SessionId::new("other"))
            .unwrap(),
        None
    );
    assert_eq!(
        env.db.subagent_session(child.id).unwrap(),
        Some((parent.id, SessionId::new("child-1")))
    );
    assert_eq!(env.db.subagent_session(parent.id).unwrap(), None);
}
