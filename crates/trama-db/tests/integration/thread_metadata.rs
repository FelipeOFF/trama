//! O título, o resumo, as keywords e os intents que um pedido em paralelo ao envio gera para a
//! thread (H19): cada pedido ganha um número, e o que um pedido mais antigo gera não sobrescreve o
//! de um mais novo.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use common::env;
use trama_core::{MutationVersion, ThreadMetadata};
use trama_db::DbError;

fn metadata(summary: &str) -> ThreadMetadata {
    ThreadMetadata {
        summary: summary.to_owned(),
        keywords: vec!["banco".to_owned(), "migration".to_owned()],
        intents: vec!["migrar o banco".to_owned()],
    }
}

#[test]
fn the_generated_title_and_metadata_are_kept_with_the_thread_after_reopening() {
    let mut env = env();
    let thread = env.thread();
    let request = env.db.request_thread_metadata(thread.id).unwrap();

    let saved = env
        .db
        .save_thread_metadata(
            thread.id,
            request,
            "Migra o banco para o SQLite",
            &metadata("A pessoa pede para migrar o banco."),
            thread.mutation_version,
        )
        .unwrap()
        .expect("o pedido mais novo grava");
    env.reopen();

    let stored = env.db.thread(thread.id).unwrap();
    assert_eq!(stored, saved);
    assert_eq!(stored.title.as_deref(), Some("Migra o banco para o SQLite"));
    assert_eq!(stored.mutation_version, thread.mutation_version.next());
    assert_eq!(
        env.db.thread_metadata(thread.id).unwrap(),
        Some(metadata("A pessoa pede para migrar o banco."))
    );
}

#[test]
fn a_thread_without_a_generated_title_has_no_metadata() {
    let mut env = env();
    let thread = env.thread();
    env.db.request_thread_metadata(thread.id).unwrap();

    assert_eq!(env.db.thread_metadata(thread.id).unwrap(), None);
    assert_eq!(env.version(&thread), MutationVersion::INITIAL);
}

#[test]
fn an_older_request_that_finishes_last_does_not_replace_a_newer_one() {
    let mut env = env();
    let thread = env.thread();
    let older = env.db.request_thread_metadata(thread.id).unwrap();
    let newer = env.db.request_thread_metadata(thread.id).unwrap();
    let saved = env
        .db
        .save_thread_metadata(
            thread.id,
            newer,
            "Novo",
            &metadata("novo"),
            thread.mutation_version,
        )
        .unwrap()
        .unwrap();

    let stale = env
        .db
        .save_thread_metadata(
            thread.id,
            older,
            "Velho",
            &metadata("velho"),
            saved.mutation_version,
        )
        .unwrap();

    assert!(newer > older);
    assert_eq!(stale, None);
    assert_eq!(env.db.thread(thread.id).unwrap(), saved);
    assert_eq!(
        env.db.thread_metadata(thread.id).unwrap(),
        Some(metadata("novo"))
    );
}

#[test]
fn a_request_number_that_was_never_handed_out_writes_nothing() {
    let mut env = env();
    let thread = env.thread();
    let request = env.db.request_thread_metadata(thread.id).unwrap();

    let saved = env
        .db
        .save_thread_metadata(
            thread.id,
            request + 1,
            "Futuro",
            &metadata("futuro"),
            thread.mutation_version,
        )
        .unwrap();

    assert_eq!(saved, None);
    assert_eq!(env.db.thread(thread.id).unwrap(), thread);
}

#[test]
fn a_stale_mutation_version_refuses_the_metadata_and_keeps_the_request_open() {
    let mut env = env();
    let thread = env.thread();
    let request = env.db.request_thread_metadata(thread.id).unwrap();
    let renamed = env
        .db
        .rename_thread(thread.id, Some("Outro"), thread.mutation_version)
        .unwrap();

    let refused = env.db.save_thread_metadata(
        thread.id,
        request,
        "Novo",
        &metadata("novo"),
        thread.mutation_version,
    );
    let saved = env
        .db
        .save_thread_metadata(
            thread.id,
            request,
            "Novo",
            &metadata("novo"),
            renamed.mutation_version,
        )
        .unwrap();

    assert!(
        matches!(refused, Err(DbError::Conflict { .. })),
        "{refused:?}"
    );
    assert_eq!(saved.unwrap().title.as_deref(), Some("Novo"));
}

#[test]
fn a_request_for_a_thread_that_does_not_exist_is_refused() {
    let mut env = env();
    let thread = env.thread();
    let other = trama_core::ThreadId::new();

    assert!(matches!(
        env.db.request_thread_metadata(other),
        Err(DbError::NotFound { .. })
    ));
    assert!(matches!(
        env.db.thread_metadata(other),
        Err(DbError::NotFound { .. })
    ));
    assert_eq!(env.db.thread_metadata(thread.id).unwrap(), None);
}

#[test]
fn upgrading_from_version_sixteen_keeps_the_titles_and_starts_without_metadata() {
    let mut env = env();
    let thread = env.thread();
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
         ALTER TABLE thread_compactions DROP COLUMN without_usage;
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
         DELETE FROM schema_migrations WHERE version > 16;
         PRAGMA user_version = 16;",
    )
    .unwrap();

    env.reopen();

    assert_eq!(
        env.db.info().unwrap().schema_version,
        trama_db::SCHEMA_VERSION
    );
    assert_eq!(env.db.thread(thread.id).unwrap(), thread);
    assert_eq!(env.db.thread_metadata(thread.id).unwrap(), None);
    let request = env.db.request_thread_metadata(thread.id).unwrap();
    assert_eq!(request, 1);
}

#[test]
fn keywords_or_intents_that_are_not_a_list_of_texts_are_an_unknown_value() {
    let mut env = env();
    let thread = env.thread();
    let request = env.db.request_thread_metadata(thread.id).unwrap();
    env.db
        .save_thread_metadata(
            thread.id,
            request,
            "Título",
            &metadata("resumo"),
            thread.mutation_version,
        )
        .unwrap();
    let raw = rusqlite::Connection::open(env.db_path()).unwrap();

    for (column, value) in [("keywords_json", "{\"a\": 1}"), ("intents_json", "[1, 2]")] {
        raw.execute(
            &format!("UPDATE thread_metadata SET {column} = ?2 WHERE thread_id = ?1"),
            rusqlite::params![thread.id.as_bytes(), value],
        )
        .unwrap();

        let read = env.db.thread_metadata(thread.id);

        assert!(
            matches!(&read, Err(DbError::UnknownValue { value: found, .. }) if found == value),
            "{read:?}"
        );
        raw.execute(
            &format!("UPDATE thread_metadata SET {column} = '[]' WHERE thread_id = ?1"),
            rusqlite::params![thread.id.as_bytes()],
        )
        .unwrap();
    }
}
