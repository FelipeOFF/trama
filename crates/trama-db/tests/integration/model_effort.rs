//! O esforço faz parte do modelo persistido e acompanha os turnos abertos pela fila.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;

use common::{env, model, text};
use trama_core::{Effort, TurnState};
use trama_db::{Db, SCHEMA_VERSION};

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
    assert_eq!(
        migrations,
        [
            (9, "model_effort".to_owned()),
            (10, "acp_sessions".to_owned()),
            (11, "turn_leases".to_owned()),
            (12, "tool_outputs".to_owned()),
            (13, "thread_compactions".to_owned()),
            (14, "queue_successors".to_owned()),
            (15, "send_now_requests".to_owned()),
            (16, "thread_children".to_owned()),
            (17, "thread_metadata".to_owned()),
            (18, "skill_invocations".to_owned()),
            (19, "skill_hooks".to_owned()),
            (20, "thread_settings".to_owned()),
            (21, "usage".to_owned()),
            (22, "environment_state".to_owned()),
            (23, "compaction_usage".to_owned()),
            (24, "cache_prints".to_owned()),
            (25, "turn_environments".to_owned()),
            (26, "agent_usage".to_owned()),
            (27, "usage_review".to_owned()),
            (28, "agent_provisional_usage".to_owned()),
            (29, "queued_environments".to_owned()),
            (30, "turn_checkout_threads".to_owned()),
            (31, "virtual_workspaces".to_owned()),
            (32, "external_edits".to_owned()),
            (33, "isolated_checkouts".to_owned()),
            (34, "external_edit_writes".to_owned()),
        ]
    );
}
