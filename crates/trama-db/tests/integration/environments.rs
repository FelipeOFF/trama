//! O estado dos ambientes remotos (R17, J46): a chave do host aceita e o último teste, pelo nome
//! do ambiente, e a migration que cria a tabela num banco que já existe.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;

use common::{START, env};
use trama_core::Timestamp;
use trama_db::EnvironmentState;

#[test]
fn a_new_database_has_no_environment_state() {
    let env = env();

    assert_eq!(env.db.environment_states().unwrap(), []);
}

#[test]
fn the_accepted_host_key_and_the_last_test_are_kept_by_name_and_replaced() {
    let mut env = env();

    env.db
        .accept_host_key("vps", "vps ssh-ed25519 AAAA1")
        .unwrap();
    env.db.record_environment_test("app").unwrap();
    env.clock.advance(60_000);
    env.db.record_environment_test("vps").unwrap();
    env.db
        .accept_host_key("vps", "vps ssh-ed25519 AAAA2")
        .unwrap();

    assert_eq!(
        env.db.environment_states().unwrap(),
        [
            EnvironmentState {
                name: "app".to_owned(),
                host_key: None,
                last_tested_at: Some(START),
            },
            EnvironmentState {
                name: "vps".to_owned(),
                host_key: Some("vps ssh-ed25519 AAAA2".to_owned()),
                last_tested_at: Some(Timestamp::from_millis(START.as_millis() + 60_000)),
            },
        ]
    );
}

#[test]
fn forgetting_an_environment_removes_its_state_and_says_whether_there_was_one() {
    let mut env = env();
    env.db
        .accept_host_key("vps", "vps ssh-ed25519 AAAA1")
        .unwrap();
    env.db
        .accept_host_key("app", "app ssh-ed25519 AAAA3")
        .unwrap();

    let forgotten = env.db.forget_environment("vps").unwrap();
    let again = env.db.forget_environment("vps").unwrap();

    assert!(forgotten);
    assert!(!again);
    let names: Vec<String> = env
        .db
        .environment_states()
        .unwrap()
        .into_iter()
        .map(|state| state.name)
        .collect();
    assert_eq!(names, ["app"]);
}

#[test]
fn the_migration_runs_on_an_existing_database_and_keeps_its_data() {
    let mut env = env();
    let thread = env.thread();
    let conn = rusqlite::Connection::open(env.db_path()).unwrap();
    conn.execute_batch(
        "DROP TABLE thread_land_results; DROP TABLE thread_forks;
         ALTER TABLE thread_metadata DROP COLUMN title_invalidated_through;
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
         ALTER TABLE usage_state DROP COLUMN last_prune_kept_from;
         ALTER TABLE usage_daily DROP COLUMN acp_agent;
         ALTER TABLE request_usage DROP COLUMN acp_agent;
         DROP INDEX request_usage_day;
         DROP TABLE environment_state;
         DROP TABLE tool_environments;
         ALTER TABLE queued_messages DROP COLUMN divergences;
         ALTER TABLE queued_messages DROP COLUMN principal;
         ALTER TABLE queued_messages DROP COLUMN environments;
         DROP TABLE agent_provisional_usage;
         DROP TABLE agent_cost_baselines;
         DROP TABLE agent_turn_costs;
         ALTER TABLE turns DROP COLUMN agent_without_usage;
         ALTER TABLE request_usage DROP COLUMN currency;
         DROP TABLE turn_environments;
         ALTER TABLE thread_compactions DROP COLUMN without_usage;
         ALTER TABLE request_usage DROP COLUMN explicit_cache_marker;
         ALTER TABLE request_usage DROP COLUMN cache_print;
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
         DELETE FROM schema_migrations WHERE version > 21;
         PRAGMA user_version = 21;",
    )
    .unwrap();
    drop(conn);

    env.reopen();

    assert_eq!(
        env.db.info().unwrap().schema_version,
        trama_db::SCHEMA_VERSION
    );
    assert_eq!(env.db.thread(thread.id).unwrap().id, thread.id);
    assert_eq!(env.db.environment_states().unwrap(), []);
    env.db
        .accept_host_key("vps", "vps ssh-ed25519 AAAA1")
        .unwrap();
    assert_eq!(env.db.environment_states().unwrap().len(), 1);
}
