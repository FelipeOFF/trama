//! The child threads of the subagents (H11) as the sidebar reads them (#169): whether the
//! subagent started working, whether its last turn was stopped, and the child of a session.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common::{env, model};

use trama_core::external::SessionId;
use trama_core::{ContentBlock, LeaseOwnerId, TurnState};
use trama_db::{ChildKind, NativeResume, NativeTask, SubagentLimits, Submitted};

const LIMITS: SubagentLimits = SubagentLimits {
    per_thread: 4,
    total: 8,
};

#[test]
fn a_native_report_is_consumed_only_when_the_parent_receives_it() {
    check_report_delivery(true);
}

#[test]
fn a_native_report_can_stay_queued_when_the_parent_cannot_run() {
    check_report_delivery(false);
}

fn check_report_delivery(wake_parent: bool) {
    let mut env = env();
    let (parent, _) = env.streaming();
    let version = env.version(&parent);
    let child = env
        .db
        .create_native_child(parent.id, "worker", false, None, version, None)
        .unwrap();
    let text = |message: &str| {
        vec![ContentBlock::Text {
            text: message.to_owned(),
        }]
    };
    let owner = LeaseOwnerId::new();
    let model = model();
    let wake = wake_parent.then_some((&model, owner));
    let version = env.version(&child);
    let task = env
        .db
        .submit_native_task(child.id, text("Task"), &model, (version, owner), LIMITS)
        .unwrap()
        .submitted()
        .unwrap()
        .turn()
        .unwrap()
        .0;
    let version = env.version(&child);
    assert_eq!(
        env.db
            .submit_native_task(
                child.id,
                text("Duplicate task"),
                &model,
                (version, owner),
                LIMITS
            )
            .unwrap(),
        NativeTask::Taken
    );
    assert_eq!(
        env.db.native_subagents(parent.id).unwrap()[0].status,
        trama_core::ThreadStatus::Running
    );
    let parent_version = env.version(&parent);
    assert!(
        env.db
            .submit_native_report(
                (parent.id, child.id),
                text("Too soon"),
                wake,
                parent_version
            )
            .unwrap()
            .is_none()
    );
    env.db
        .advance_turn(task.id, TurnState::Streaming, None, version)
        .unwrap();
    let version = env.version(&child);
    env.db
        .close_turn(task.id, None, TurnState::Cancelled, None, version)
        .unwrap();

    assert!(env.db.native_report_pending(child.id).unwrap());
    let failed = env.db.submit_native_report(
        (parent.id, child.id),
        text("Report"),
        wake,
        parent.mutation_version,
    );
    assert!(matches!(failed, Err(trama_db::DbError::Conflict { .. })));
    assert!(env.db.native_report_pending(child.id).unwrap());

    let version = env.version(&parent);
    let submitted = env
        .db
        .submit_native_report((parent.id, child.id), text("Report"), wake, version)
        .unwrap();
    assert!(matches!(submitted, Some(trama_db::Submitted::Queued(_))));
    assert!(!env.db.native_report_pending(child.id).unwrap());
    let version = env.version(&parent);
    assert!(
        env.db
            .submit_native_report(
                (parent.id, child.id),
                text("Duplicate report"),
                wake,
                version,
            )
            .unwrap()
            .is_none()
    );
    assert!(env.db.native_subagents(parent.id).unwrap()[0].stopped);
}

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

#[test]
fn a_native_subagent_is_a_child_with_its_own_kind_and_no_session() {
    let mut env = env();
    let (parent, _) = env.streaming();
    let version = env.version(&parent);
    let child = env
        .db
        .create_native_child(
            parent.id,
            "worker",
            false,
            Some("Audit the retries"),
            version,
            None,
        )
        .unwrap();

    assert_eq!(child.title.as_deref(), Some("Audit the retries"));
    assert_eq!(child.workspace_id, parent.workspace_id);
    let native = env.db.native_child(child.id).unwrap().unwrap();
    assert_eq!(native.parent, parent.id);
    assert_eq!(native.profile, "worker");
    assert!(!native.shared, "a worker works in its own copy");
    assert_eq!(env.db.native_child(parent.id).unwrap(), None);
    assert_eq!(env.db.subagent_parent(child.id).unwrap(), Some(parent.id));
    assert_eq!(env.db.subagent_session(child.id).unwrap(), None);
    assert!(
        env.db.child_links(parent.workspace_id).unwrap().is_empty(),
        "the links of the external agent's subagents leave it out"
    );
    let (_, visible, _) = env.db.instance_threads_with_archive().unwrap();
    let row = visible
        .iter()
        .find(|row| row.thread.id == child.id)
        .unwrap();
    assert_eq!(row.parent, Some(parent.id));
    assert_eq!(row.state.child_kind, Some(ChildKind::NativeSubagent));
    assert_eq!(env.db.native_children(parent.id).unwrap(), vec![child.id]);
}

#[test]
fn the_report_of_a_native_subagent_is_taken_once() {
    let mut env = env();
    let (parent, _) = env.streaming();
    let version = env.version(&parent);
    let child = env
        .db
        .create_native_child(parent.id, "worker", false, None, version, None)
        .unwrap();

    assert_eq!(env.db.take_native_report(child.id).unwrap(), None);
    assert!(!env.db.native_report_pending(child.id).unwrap());
    env.db.expect_native_report(child.id).unwrap();
    assert!(env.db.native_report_pending(child.id).unwrap());
    assert_eq!(
        env.db.take_native_report(child.id).unwrap(),
        Some(parent.id)
    );
    assert_eq!(env.db.take_native_report(child.id).unwrap(), None);
    assert!(!env.db.native_report_pending(child.id).unwrap());
    assert_eq!(env.db.take_native_report(parent.id).unwrap(), None);
}

#[test]
fn the_migration_keeps_the_children_of_the_external_agent() {
    let mut env = env();
    let (parent, _) = env.streaming();
    let version = env.version(&parent);
    let child = env
        .db
        .child_thread(parent.id, &SessionId::new("kept"), version)
        .unwrap();
    // The table as version 60 had it, with the child in it, so opening the database migrates it.
    rusqlite::Connection::open(env.db_path())
        .unwrap()
        .execute_batch(
            "CREATE TABLE old_children AS SELECT thread_id, parent_thread_id, session_id,
                    created_at FROM thread_children;
             DROP TABLE thread_children;
             CREATE TABLE thread_children (
                 thread_id        BLOB    PRIMARY KEY REFERENCES threads (id),
                 parent_thread_id BLOB    NOT NULL REFERENCES threads (id),
                 session_id       TEXT    NOT NULL CHECK (length(session_id) > 0),
                 created_at       INTEGER NOT NULL,
                 UNIQUE (parent_thread_id, session_id),
                 CHECK (thread_id <> parent_thread_id)
             ) STRICT;
             INSERT INTO thread_children SELECT * FROM old_children;
             DROP TABLE old_children;
             DELETE FROM schema_migrations WHERE version >= 61;
             PRAGMA user_version = 60;",
        )
        .unwrap();
    env.reopen();

    assert_eq!(
        env.db.subagent_session(child.id).unwrap(),
        Some((parent.id, SessionId::new("kept")))
    );
    assert_eq!(env.db.native_child(child.id).unwrap(), None);
    let version = env.version(&parent);
    let native = env
        .db
        .create_native_child(parent.id, "worker", false, None, version, None)
        .unwrap();
    assert_eq!(env.db.native_children(parent.id).unwrap(), vec![native.id]);
}

#[test]
fn a_native_subagent_of_a_shared_profile_works_in_the_parents_checkout() {
    let mut env = env();
    let (parent, _) = env.streaming();
    let version = env.version(&parent);
    let child = env
        .db
        .create_native_child(parent.id, "scout", true, None, version, None)
        .unwrap();

    assert_eq!(child.checkout_id, parent.checkout_id);
    let native = env.db.native_child(child.id).unwrap().unwrap();
    assert_eq!(native.profile, "scout");
    assert!(
        native.shared,
        "the scout works in the parent's live checkout"
    );
}

#[test]
fn a_native_task_opens_only_within_the_limits_of_the_running_subagents() {
    let mut env = env();
    let limits = SubagentLimits {
        per_thread: 1,
        total: 2,
    };
    let owner = LeaseOwnerId::new();
    let model = model();
    let parents = [env.thread(), env.thread(), env.thread()];
    let child = |env: &mut crate::common::Env, parent: &trama_core::Thread| {
        let version = env.version(parent);
        env.db
            .create_native_child(parent.id, "worker", false, None, version, None)
            .unwrap()
    };
    let children: Vec<_> = [0, 0, 1, 2]
        .into_iter()
        .map(|at| child(&mut env, &parents[at]))
        .collect();
    let submit = |env: &mut crate::common::Env, child: &trama_core::Thread| {
        let version = env.version(child);
        let task = vec![ContentBlock::Text {
            text: "Task".to_owned(),
        }];
        env.db
            .submit_native_task(child.id, task, &model, (version, owner), limits)
            .unwrap()
    };

    let first = submit(&mut env, &children[0]).submitted().unwrap();
    assert_eq!(
        submit(&mut env, &children[1]),
        NativeTask::Full,
        "the first parent runs one already"
    );
    assert!(submit(&mut env, &children[2]).submitted().is_some());
    assert_eq!(
        submit(&mut env, &children[3]),
        NativeTask::Full,
        "two run in the instance"
    );
    let running = env.db.running_subagents().unwrap();
    assert_eq!(running.total(), 2);
    assert_eq!(running.of(parents[0].id), 1);

    let (turn, _) = first.turn().unwrap();
    let version = env.version(&children[0]);
    env.db
        .advance_turn(turn.id, TurnState::Streaming, None, version)
        .unwrap();
    let version = env.version(&children[0]);
    env.db
        .close_turn(turn.id, None, TurnState::Cancelled, None, version)
        .unwrap();

    assert!(
        submit(&mut env, &children[1]).submitted().is_some(),
        "the ended turn freed its slot"
    );
}

#[test]
fn a_native_task_report_waits_for_its_parents_slot_and_is_delivered_once() {
    let mut env = env();
    let root = env.thread();
    let owner = LeaseOwnerId::new();
    let model = model();
    let paused = SubagentLimits {
        total: 0,
        per_thread: 4,
    };
    let child = |env: &mut crate::common::Env, parent: &trama_core::Thread| {
        let version = env.version(parent);
        env.db
            .create_native_child(parent.id, "worker", true, None, version, None)
            .unwrap()
    };
    let parent = child(&mut env, &root);
    let child = child(&mut env, &parent);
    let finish = |env: &mut crate::common::Env, thread: &trama_core::Thread| {
        let version = env.version(thread);
        let turn = env.db.start_child_turn(thread.id, &model, version).unwrap();
        let version = env.version(thread);
        env.db
            .close_turn(turn.id, None, TurnState::Cancelled, None, version)
            .unwrap();
    };
    finish(&mut env, &parent);
    finish(&mut env, &child);
    env.db.expect_native_report(child.id).unwrap();
    let version = env.version(&parent);
    let text = vec![ContentBlock::Text {
        text: "Child's report".to_owned(),
    }];
    let (submitted, deferred) = env
        .db
        .submit_native_report_in_limits(
            (parent.id, child.id),
            text.clone(),
            Some((&model, owner)),
            version,
            Some((root.id, paused)),
        )
        .unwrap()
        .unwrap();
    assert!(deferred && matches!(submitted, Submitted::Queued(_)));
    assert!(!env.db.native_report_pending(child.id).unwrap());
    let version = env.version(&parent);
    assert!(matches!(
        env.db
            .resume_queued_subagent((parent.id, root.id), (version, owner), paused)
            .unwrap(),
        NativeResume::Full
    ));
    let resumed = env
        .db
        .resume_queued_subagent((parent.id, root.id), (version, owner), LIMITS)
        .unwrap();
    let NativeResume::Started(turn) = resumed else {
        panic!("the report should have opened a turn");
    };
    assert_eq!(env.db.turn_messages(turn.id).unwrap()[0].content, text);
    let version = env.version(&parent);
    assert!(matches!(
        env.db
            .resume_queued_subagent((parent.id, root.id), (version, owner), LIMITS)
            .unwrap(),
        NativeResume::Taken
    ));
}
