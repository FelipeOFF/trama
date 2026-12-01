//! As saídas longas de tool guardadas com a thread em páginas: o turno guarda as páginas de uma
//! tool call e recebe um handle `out_…`, e a thread lê cada página pelo handle.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use common::env;
use trama_core::external::{SessionBinding, SessionId};
use trama_core::{LeaseOwnerId, TurnId, TurnState};
use trama_db::{Db, DbError, RetainedOutput, SCHEMA_VERSION};

fn pages(texts: &[&str]) -> Vec<String> {
    texts.iter().map(|text| (*text).to_owned()).collect()
}

/// Takes the database back to version 11, undoing what every later migration added.
const REWIND_TO_ELEVEN: &str = "DROP TABLE usage_daily;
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
     DROP TABLE tool_environments;
     ALTER TABLE queued_messages DROP COLUMN divergences;
     ALTER TABLE queued_messages DROP COLUMN principal;
     ALTER TABLE queued_messages DROP COLUMN environments;
     DROP TABLE thread_land_results; DROP TABLE thread_forks;
     DROP TABLE no_project_workspaces;
     DROP TABLE thread_attachments; DROP TABLE thread_highlights; DROP TABLE inbox_notifications; DROP TABLE thread_tags; DROP TABLE tags; DROP TABLE thread_marks; DROP TABLE thread_reads;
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
     DELETE FROM schema_migrations WHERE version > 11;
     PRAGMA user_version = 11;";

#[test]
fn upgrading_from_version_eleven_to_twelve_keeps_data_and_adds_readable_output_pages() {
    let mut env = env();
    let (thread, turn) = env.streaming();
    let binding = SessionBinding {
        session_id: SessionId::new("fixture-session"),
        cwd: env.dir.path().join("projeto"),
        cursor: Some(turn.id),
    };
    env.db
        .bind_session(thread.id, &binding, env.version(&thread))
        .unwrap();
    let lease = env
        .db
        .claim_turn(
            turn.id,
            LeaseOwnerId::new(),
            std::time::Duration::from_secs(30),
        )
        .unwrap();
    let before = env.db.load_transcript(thread.id).unwrap();
    let conn = rusqlite::Connection::open(env.db_path()).unwrap();
    conn.execute_batch(REWIND_TO_ELEVEN).unwrap();
    assert_eq!(env.db.info().unwrap().schema_version, 11);
    let previous = migration_history(&conn);

    env.reopen();

    assert_eq!(env.db.info().unwrap().schema_version, SCHEMA_VERSION);
    assert_eq!(env.db.load_transcript(thread.id).unwrap(), before);
    assert_eq!(env.db.session_binding(thread.id).unwrap(), Some(binding));
    assert_eq!(env.db.turn_lease(turn.id).unwrap(), Some(lease));
    let migrated = migration_history(&conn);
    assert_eq!(&migrated[..11], previous);
    assert_eq!(migrated.len(), usize::try_from(SCHEMA_VERSION).unwrap());
    assert_eq!(migrated[8].1, "model_effort");
    assert_eq!(migrated[9].1, "acp_sessions");
    assert_eq!(migrated[10].1, "turn_leases");
    assert_eq!(
        (migrated[11].0, migrated[11].1.as_str()),
        (12, "tool_outputs")
    );
    let retained = env
        .db
        .retain_tool_output(
            turn.id,
            "toolu_1",
            &pages(&["um", "dois"]),
            env.version(&thread),
        )
        .unwrap();
    env.reopen();
    assert_eq!(migration_history(&conn), migrated);
    assert_eq!(
        env.db
            .tool_output_page(thread.id, &retained.handle, 2)
            .unwrap(),
        Some("dois".to_owned())
    );
}

fn migration_history(conn: &rusqlite::Connection) -> Vec<(u32, String, i64)> {
    conn.prepare("SELECT version, name, applied_at FROM schema_migrations ORDER BY version")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

#[test]
fn the_pages_of_a_retained_output_are_read_back_by_handle_in_the_thread() {
    let mut env = env();
    let (thread, turn) = env.streaming();

    let retained = env
        .db
        .retain_tool_output(
            turn.id,
            "toolu_1",
            &pages(&["um\n", "dois\n", "três\n"]),
            env.version(&thread),
        )
        .unwrap();

    let handle = retained.handle.as_str();
    assert_eq!(retained.pages, 3);
    assert_eq!(handle.len(), "out_".len() + 12, "{handle}");
    assert!(handle.starts_with("out_"), "{handle}");
    assert!(
        handle[4..]
            .chars()
            .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c)),
        "{handle}"
    );
    assert_eq!(
        env.db.tool_output(thread.id, handle).unwrap(),
        Some(retained.clone())
    );
    assert_eq!(
        env.db.tool_output_page(thread.id, handle, 1).unwrap(),
        Some("um\n".to_owned())
    );
    assert_eq!(
        env.db.tool_output_page(thread.id, handle, 3).unwrap(),
        Some("três\n".to_owned())
    );
    assert_eq!(env.db.tool_output_page(thread.id, handle, 0).unwrap(), None);
    assert_eq!(env.db.tool_output_page(thread.id, handle, 4).unwrap(), None);
}

#[test]
fn a_retained_output_belongs_to_its_thread_and_survives_a_reopen() {
    let mut env = env();
    let (thread, turn) = env.streaming();
    let (other, _) = env.streaming();
    let retained = env
        .db
        .retain_tool_output(
            turn.id,
            "toolu_1",
            &pages(&["a", "b"]),
            env.version(&thread),
        )
        .unwrap();
    let again = env
        .db
        .retain_tool_output(turn.id, "toolu_2", &pages(&["c"]), env.version(&thread))
        .unwrap();

    env.reopen();

    assert_ne!(retained.handle, again.handle);
    assert_eq!(
        env.db.tool_output(thread.id, &again.handle).unwrap(),
        Some(RetainedOutput {
            handle: again.handle.clone(),
            pages: 1
        })
    );
    assert_eq!(
        env.db
            .tool_output_page(thread.id, &retained.handle, 2)
            .unwrap(),
        Some("b".to_owned())
    );
    assert_eq!(
        env.db.tool_output(other.id, &retained.handle).unwrap(),
        None
    );
    assert_eq!(
        env.db
            .tool_output_page(other.id, &retained.handle, 1)
            .unwrap(),
        None
    );
    assert_eq!(
        env.db.tool_output(thread.id, "out_000000000000").unwrap(),
        None
    );
}

#[test]
fn an_output_is_retained_only_for_a_turn_that_exists_and_with_some_page() {
    let mut env = env();
    let (thread, turn) = env.streaming();

    let missing = env
        .db
        .retain_tool_output(
            TurnId::new(),
            "toolu_1",
            &pages(&["a"]),
            env.version(&thread),
        )
        .unwrap_err();
    let empty = env
        .db
        .retain_tool_output(turn.id, "toolu_1", &[], env.version(&thread))
        .unwrap_err();

    assert!(
        matches!(
            missing,
            DbError::NotFound {
                entity: "turno",
                ..
            }
        ),
        "{missing:?}"
    );
    assert!(matches!(empty, DbError::EmptyToolOutput), "{empty:?}");
}

#[test]
fn retaining_output_advances_the_thread_version() {
    let mut env = env();
    let (thread, turn) = env.streaming();
    let before = env.version(&thread);

    env.db
        .retain_tool_output(turn.id, "toolu_1", &pages(&["a"]), before)
        .unwrap();

    assert_eq!(env.version(&thread), before.next());
}

#[test]
fn a_closed_turn_does_not_accept_late_tool_output() {
    let mut env = env();
    let (thread, turn) = env.streaming();
    env.db
        .close_turn(
            turn.id,
            None,
            TurnState::Cancelled,
            None,
            env.version(&thread),
        )
        .unwrap();
    let before = env.version(&thread);

    let result = env
        .db
        .retain_tool_output(turn.id, "late", &pages(&["a"]), before);

    assert!(
        matches!(result, Err(DbError::TurnClosed { .. })),
        "{result:?}"
    );
    assert_eq!(env.version(&thread), before);
    assert_eq!(stored_outputs(&env.db_path()), 0);
}

#[test]
fn a_second_connection_cannot_retain_output_with_a_stale_version() {
    let mut env = env();
    let (thread, turn) = env.streaming();
    let mut second = Db::open(&env.db_path(), env.clock.clone()).unwrap();
    let stale = second.thread(thread.id).unwrap().mutation_version;
    let first = env
        .db
        .retain_tool_output(turn.id, "first", &pages(&["a"]), stale)
        .unwrap();

    let result = second.retain_tool_output(turn.id, "second", &pages(&["b", "c"]), stale);

    assert!(
        matches!(result, Err(DbError::Conflict { expected, actual, .. })
        if expected == stale.get() && actual == stale.next().get()),
        "{result:?}"
    );
    assert_eq!(env.version(&thread), stale.next());
    assert_eq!(stored_outputs(&env.db_path()), 1);
    assert_eq!(
        second
            .tool_output_page(thread.id, &first.handle, 1)
            .unwrap(),
        Some("a".to_owned())
    );

    let retried = second
        .retain_tool_output(turn.id, "second", &pages(&["b", "c"]), stale.next())
        .unwrap();
    assert_eq!(env.version(&thread), stale.next().next());
    assert_eq!(
        env.db
            .tool_output_page(thread.id, &retried.handle, 2)
            .unwrap(),
        Some("c".to_owned())
    );
}

fn stored_outputs(path: &std::path::Path) -> i64 {
    rusqlite::Connection::open(path)
        .unwrap()
        .query_row("SELECT count(*) FROM tool_outputs", [], |row| row.get(0))
        .unwrap()
}
