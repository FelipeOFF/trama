//! O vínculo de cada thread com a sessão dela no agente externo (G07): o id da sessão, o checkout
//! em que ela trabalha e o último turno que ela já viu.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::path::PathBuf;

use common::env;
use trama_core::external::{SessionBinding, SessionId};
use trama_core::{ThreadId, TurnId};
use trama_db::{DbError, SCHEMA_VERSION};

fn binding(session: &str, cursor: Option<TurnId>) -> SessionBinding {
    SessionBinding {
        session_id: SessionId::new(session),
        cwd: PathBuf::from("/trama-test/projeto"),
        cursor,
    }
}

#[test]
fn a_bound_session_is_read_back_after_the_database_is_reopened() {
    let mut env = env();
    let other = env.thread();
    let (thread, turn) = env.prompted();
    assert_eq!(env.db.session_binding(thread.id).unwrap(), None);

    let version = env.version(&thread);
    let stored = env
        .db
        .bind_session(thread.id, &binding("sessao-1", Some(turn.id)), version)
        .unwrap();
    env.reopen();

    assert_eq!(stored, binding("sessao-1", Some(turn.id)));
    assert_eq!(
        env.db.session_binding(thread.id).unwrap(),
        Some(binding("sessao-1", Some(turn.id)))
    );
    assert_eq!(env.version(&thread), version.next());
    assert_eq!(env.db.session_binding(other.id).unwrap(), None);
}

#[test]
fn binding_again_replaces_the_session_of_the_thread() {
    let mut env = env();
    let (thread, turn) = env.prompted();
    let version = env.version(&thread);
    env.db
        .bind_session(thread.id, &binding("sessao-1", None), version)
        .unwrap();

    let version = env.version(&thread);
    env.db
        .bind_session(thread.id, &binding("sessao-2", Some(turn.id)), version)
        .unwrap();

    assert_eq!(
        env.db.session_binding(thread.id).unwrap(),
        Some(binding("sessao-2", Some(turn.id)))
    );
}

#[test]
fn a_stale_version_or_a_cursor_from_another_thread_binds_nothing() {
    let mut env = env();
    let (_, foreign) = env.prompted();
    let (thread, _) = env.prompted();
    let version = env.version(&thread);

    let stale = env
        .db
        .bind_session(thread.id, &binding("sessao-1", None), version.next())
        .unwrap_err();
    let foreign = env
        .db
        .bind_session(thread.id, &binding("sessao-1", Some(foreign.id)), version)
        .unwrap_err();

    assert!(matches!(stale, DbError::Conflict { .. }), "{stale:?}");
    assert!(!matches!(foreign, DbError::Conflict { .. }), "{foreign:?}");
    assert_eq!(env.db.session_binding(thread.id).unwrap(), None);
    assert_eq!(env.version(&thread), version);
}

#[test]
fn an_unknown_thread_has_no_session_to_read_or_bind() {
    let mut env = env();
    let unknown = ThreadId::new();

    let read = env.db.session_binding(unknown).unwrap_err();
    let written = env
        .db
        .bind_session(
            unknown,
            &binding("sessao-1", None),
            trama_core::MutationVersion::INITIAL,
        )
        .unwrap_err();

    for error in [read, written] {
        assert!(
            matches!(
                error,
                DbError::NotFound {
                    entity: "thread",
                    ..
                }
            ),
            "{error:?}"
        );
    }
}

#[test]
fn upgrading_from_version_ten_keeps_the_session_and_adds_turn_leases() {
    let mut env = env();
    let (thread, turn) = env.prompted();
    let session = binding("sessao-1", Some(turn.id));
    env.db
        .bind_session(thread.id, &session, env.version(&thread))
        .unwrap();
    let before = env.db.load_transcript(thread.id).unwrap();
    let conn = rusqlite::Connection::open(env.db_path()).unwrap();
    conn.execute_batch(
        "DROP TABLE usage_daily;
         DROP TABLE request_usage;
         DROP TABLE usage_state;
         ALTER TABLE turns DROP COLUMN cache_write_1h_tokens;
         ALTER TABLE turns DROP COLUMN cache_write_5m_tokens;
         DROP TABLE thread_settings;
         DROP TABLE skill_hooks_spent;
         DROP TABLE skill_invocations;
         DROP TABLE thread_metadata;
         DROP TABLE thread_children;
         DROP TABLE send_now_requests;
         DROP TABLE queue_successors;
         DROP TABLE thread_compactions;
         DROP INDEX messages_id_thread;
         DROP TABLE tool_output_pages;
         DROP TABLE tool_outputs;
         ALTER TABLE turns DROP COLUMN lease_expires_at;
         ALTER TABLE turns DROP COLUMN lease_owner;
         DROP TABLE tool_environments;
         ALTER TABLE queued_messages DROP COLUMN divergences;
         ALTER TABLE queued_messages DROP COLUMN principal;
         ALTER TABLE queued_messages DROP COLUMN environments;
         DROP TABLE thread_land_results; DROP TABLE thread_forks;
         DROP TABLE no_project_workspaces;
         DROP TABLE thread_attachments; DROP TABLE thread_highlights; DROP TABLE inbox_notifications; DROP TABLE thread_tags; DROP TABLE tags; DROP TABLE thread_marks;
         DROP TABLE thread_reads;
         DROP TABLE thread_state_blocks;
         DROP TABLE external_edit_writes;
         DROP TABLE isolated_checkouts;
         DROP TABLE thread_isolations;
         DROP TABLE external_edit_files;
         DROP TABLE external_edit_roots;
         DROP TABLE external_edit_contents;
         ALTER TABLE threads DROP COLUMN primary_checkout_id;
         DROP INDEX checkouts_member_alias;
         ALTER TABLE checkouts DROP COLUMN member_alias;
         ALTER TABLE workspaces DROP COLUMN kind;
         DROP TABLE turn_checkout_threads;
         DROP TABLE agent_provisional_usage;
         DROP TABLE agent_cost_baselines;
         DROP TABLE agent_turn_costs;
         ALTER TABLE turns DROP COLUMN agent_without_usage;
         DROP TABLE turn_environments;
         DROP TABLE environment_state;
         ALTER TABLE turns DROP COLUMN native_report_pending;
         ALTER TABLE turns DROP COLUMN native_stop_by_agent;
         ALTER TABLE queued_messages DROP COLUMN native_report_pending;
         ALTER TABLE queued_messages DROP COLUMN skill_invocation;
         ALTER TABLE queued_messages DROP COLUMN native_edit;
         DROP TABLE imported_segments;
         DROP TABLE imported_threads;
         DROP TABLE subagent_queued_sends;
         ALTER TABLE turns DROP COLUMN native_start_failed;
         DROP TABLE subagent_queue_parents;
         DROP TABLE subagent_queue;
         DELETE FROM schema_migrations WHERE version > 10;
         PRAGMA user_version = 10;",
    )
    .unwrap();

    env.reopen();

    assert_eq!(env.db.info().unwrap().schema_version, SCHEMA_VERSION);
    assert_eq!(env.db.load_transcript(thread.id).unwrap(), before);
    assert_eq!(env.db.session_binding(thread.id).unwrap(), Some(session));
    assert_eq!(env.db.turn_lease(turn.id).unwrap(), None);
    env.db
        .claim_turn(
            turn.id,
            trama_core::LeaseOwnerId::new(),
            std::time::Duration::from_secs(30),
        )
        .unwrap();
}
