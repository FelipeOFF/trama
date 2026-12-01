//! O esforço faz parte do modelo persistido e acompanha os turnos abertos pela fila.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;

use common::{env, model, text};
use trama_core::{Effort, TurnState};
use trama_db::{Db, MIGRATIONS, SCHEMA_VERSION};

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
fn upgrading_from_version_eight_keeps_turns_and_adds_the_pending_migrations() {
    let mut env = env();
    let (thread, turn) = env.prompted();
    let before = env.db.load_transcript(thread.id).unwrap();
    let conn = rusqlite::Connection::open(env.db_path()).unwrap();
    conn.execute_batch(
        "DROP TABLE tool_environments;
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
         DROP TABLE usage_daily;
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
         DROP TABLE acp_sessions;
         DROP INDEX turns_id_thread;
         ALTER TABLE turns DROP COLUMN model_effort;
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
         DELETE FROM schema_migrations WHERE version > 8;
         PRAGMA user_version = 8;",
    )
    .unwrap();
    assert_eq!(
        conn.pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))
            .unwrap(),
        8
    );

    let upgraded = Db::open(&env.db_path(), env.clock.clone()).unwrap();

    assert_eq!(upgraded.info().unwrap().schema_version, SCHEMA_VERSION);
    assert_eq!(upgraded.turn(turn.id).unwrap().model.effort, None);
    assert_eq!(upgraded.turn_lease(turn.id).unwrap(), None);
    assert_eq!(upgraded.load_transcript(thread.id).unwrap(), before);
    assert_eq!(upgraded.session_binding(thread.id).unwrap(), None);
    let migrations: Vec<(u32, String)> = conn
        .prepare("SELECT version, name FROM schema_migrations WHERE version > 8 ORDER BY version")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    let expected: Vec<(u32, String)> = MIGRATIONS
        .iter()
        .filter(|migration| migration.version > 8)
        .map(|migration| (migration.version, migration.name.to_owned()))
        .collect();
    assert_eq!(migrations, expected);
    assert_eq!(migrations[0], (9, "model_effort".to_owned()));
    assert!(migrations.contains(&(41, "thread_marks".to_owned())));
}
