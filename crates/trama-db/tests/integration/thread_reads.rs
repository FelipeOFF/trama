//! Unread thread (#138): a thread with a turn that ended after the person last opened it is
//! unread until she opens it again, and an upgrade counts the threads that exist as read.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common::{self, env};

use trama_core::{StopReason, ThreadId, TurnState};

const fn completed() -> TurnState {
    TurnState::Completed {
        stop: StopReason::EndTurn,
    }
}

fn unread(env: &common::Env, thread: ThreadId) -> bool {
    let listed = env.db.instance_threads().unwrap().1;
    let row = listed
        .iter()
        .find(|listed| listed.thread.id == thread)
        .unwrap();
    assert_eq!(row.state, env.db.thread_state(thread).unwrap());
    row.state.unread
}

fn end_turn(env: &mut common::Env) -> ThreadId {
    let (thread, turn) = env.streaming();
    let version = env.version(&thread);
    env.db
        .close_turn(turn.id, None, completed(), None, version)
        .unwrap();
    thread.id
}

#[test]
fn a_turn_ended_after_the_last_open_leaves_the_thread_unread_until_it_opens_again() {
    let mut env = env();
    let (thread, turn) = env.streaming();
    assert!(!unread(&env, thread.id));

    env.db.mark_thread_opened(thread.id).unwrap();
    let version = env.version(&thread);
    env.db
        .close_turn(turn.id, None, completed(), None, version)
        .unwrap();
    assert!(unread(&env, thread.id));

    env.db.mark_thread_opened(thread.id).unwrap();
    assert!(!unread(&env, thread.id));
}

#[test]
fn the_upgrade_counts_the_threads_that_exist_as_read() {
    let mut env = env();
    let thread = end_turn(&mut env);
    assert!(unread(&env, thread));
    let conn = rusqlite::Connection::open(env.db_path()).unwrap();
    conn.execute_batch(
        "DROP TABLE thread_land_results; DROP TABLE thread_forks;
         ALTER TABLE thread_metadata DROP COLUMN title_invalidated_through;
         DROP TABLE no_project_workspaces;
         DROP TABLE thread_attachments; DROP TABLE thread_highlights; DROP TABLE inbox_notifications; DROP TABLE thread_tags; DROP TABLE tags; DROP TABLE thread_marks;
         DROP TABLE thread_reads;
         ALTER TABLE turns DROP COLUMN native_report_pending;
         ALTER TABLE turns DROP COLUMN native_stop_by_agent;
         ALTER TABLE queued_messages DROP COLUMN native_report_pending;
         ALTER TABLE turns DROP COLUMN native_start_failed;
         DROP TABLE subagent_queue_parents;
         DROP TABLE subagent_queue;
         ALTER TABLE send_now_requests DROP COLUMN queued_id;
         ALTER TABLE send_now_requests DROP COLUMN prompt_environments;
         ALTER TABLE send_now_requests DROP COLUMN prompt_skill;
         ALTER TABLE queued_messages DROP COLUMN skill_invocation;
         ALTER TABLE queued_messages DROP COLUMN native_edit;
         DROP TABLE imported_segments;
         DROP TABLE imported_threads;
         DROP TABLE subagent_queued_sends;
         DELETE FROM schema_migrations WHERE version > 35;
         PRAGMA user_version = 35;",
    )
    .unwrap();
    drop(conn);

    env.reopen();

    assert!(!unread(&env, thread));
}

#[test]
fn a_deleted_thread_takes_its_read_mark_along() {
    let mut env = env();
    let thread = end_turn(&mut env);
    env.db.mark_thread_opened(thread).unwrap();

    env.db.delete_thread(thread).unwrap();

    assert!(env.db.thread_state(thread).is_err());
}
