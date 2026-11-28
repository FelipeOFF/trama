//! Threads de um workspace: criar, listar, renomear, arquivar e a concorrência otimista.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use common::{START, env};
use trama_core::{CheckoutId, MutationVersion};
use trama_db::DbError;

#[test]
fn a_thread_with_or_without_title_belongs_to_the_workspace_and_a_checkout() {
    let mut env = env();
    let checkout = env.opened.checkout.id;

    let named = env
        .db
        .create_thread(checkout, Some("  Migrar o banco  "))
        .unwrap();
    env.clock.advance(1_000);
    let untitled = env.db.create_thread(checkout, None).unwrap();
    env.clock.advance(1_000);
    let blank = env.db.create_thread(checkout, Some("   ")).unwrap();

    assert_eq!(named.title.as_deref(), Some("Migrar o banco"));
    assert_eq!(untitled.title, None);
    assert_eq!(blank.title, None);
    for thread in [&named, &untitled, &blank] {
        assert_eq!(thread.workspace_id, env.opened.workspace.id);
        assert_eq!(thread.checkout_id, checkout);
        assert!(!thread.archived);
        assert_eq!(thread.mutation_version, MutationVersion::INITIAL);
        assert_eq!(thread.last_prompted_at, None);
    }
    let order: Vec<_> = env
        .db
        .list_threads(env.opened.workspace.id, false)
        .unwrap()
        .into_iter()
        .map(|thread| thread.id)
        .collect();
    assert_eq!(order, [blank.id, untitled.id, named.id]);
}

#[test]
fn a_thread_needs_a_registered_checkout() {
    let mut env = env();
    assert!(matches!(
        env.db.create_thread(CheckoutId::new(), None),
        Err(DbError::NotFound { .. })
    ));
}

#[test]
fn a_failed_thread_insert_rolls_back_its_private_checkout_and_folder() {
    let (dir, _, mut db) = common::temp_db();
    let managed = dir.path().join("threads");
    let conn = rusqlite::Connection::open(dir.path().join("trama.db")).unwrap();
    conn.execute_batch(
        "CREATE TRIGGER reject_thread BEFORE INSERT ON threads
         BEGIN SELECT RAISE(ABORT, 'thread insertion refused'); END;",
    )
    .unwrap();

    assert!(db.create_thread_without_project(&managed).is_err());

    let counts: (i64, i64, i64, i64) = conn
        .query_row(
            "SELECT (SELECT count(*) FROM workspaces), (SELECT count(*) FROM checkouts),
                    (SELECT count(*) FROM no_project_workspaces), (SELECT count(*) FROM threads)",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .unwrap();
    assert_eq!(counts, (0, 0, 0, 0));
    assert_eq!(std::fs::read_dir(&managed).unwrap().count(), 0);

    conn.execute_batch("DROP TRIGGER reject_thread").unwrap();
    let thread = db.create_thread_without_project(&managed).unwrap();
    assert!(managed.join(thread.id.to_string()).is_dir());
}

#[test]
fn rename_archive_and_unarchive_persist_after_reopening_the_database() {
    let mut env = env();
    let thread = env
        .db
        .create_thread(env.opened.checkout.id, Some("Antes"))
        .unwrap();
    let renamed = env
        .db
        .rename_thread(thread.id, Some("Depois"), thread.mutation_version)
        .unwrap();
    let archived = env
        .db
        .set_archived(thread.id, true, renamed.mutation_version)
        .unwrap();
    env.reopen();
    let stored = env.db.thread(thread.id).unwrap();
    assert_eq!(stored.title.as_deref(), Some("Depois"));
    assert!(stored.archived);
    assert_eq!(stored, archived);

    let unarchived = env
        .db
        .set_archived(thread.id, false, stored.mutation_version)
        .unwrap();
    env.reopen();
    assert_eq!(env.db.thread(thread.id).unwrap(), unarchived);
    assert!(!unarchived.archived);
}

#[test]
fn an_archived_thread_leaves_the_default_list() {
    let mut env = env();
    let workspace = env.opened.workspace.id;
    let kept = env
        .db
        .create_thread(env.opened.checkout.id, Some("Fica"))
        .unwrap();
    let gone = env
        .db
        .create_thread(env.opened.checkout.id, Some("Sai"))
        .unwrap();

    env.db
        .set_archived(gone.id, true, gone.mutation_version)
        .unwrap();

    let default: Vec<_> = env
        .db
        .list_threads(workspace, false)
        .unwrap()
        .into_iter()
        .map(|thread| thread.id)
        .collect();
    assert_eq!(default, [kept.id]);
    assert_eq!(env.db.list_threads(workspace, true).unwrap().len(), 2);
}

#[test]
fn each_persisted_mutation_raises_the_mutation_version_by_one() {
    let mut env = env();
    let thread = env.db.create_thread(env.opened.checkout.id, None).unwrap();
    env.clock.advance(500);

    let renamed = env
        .db
        .rename_thread(thread.id, Some("Um"), thread.mutation_version)
        .unwrap();
    let archived = env
        .db
        .set_archived(thread.id, true, renamed.mutation_version)
        .unwrap();
    let unarchived = env
        .db
        .set_archived(thread.id, false, archived.mutation_version)
        .unwrap();

    assert_eq!(renamed.mutation_version, MutationVersion::new(1));
    assert_eq!(archived.mutation_version, MutationVersion::new(2));
    assert_eq!(unarchived.mutation_version, MutationVersion::new(3));
    assert_eq!(renamed.updated_at.as_millis(), START.as_millis() + 500);
    assert_eq!(renamed.created_at, START);
}

#[test]
fn a_write_with_a_stale_mutation_version_is_refused_and_writes_nothing() {
    let mut env = env();
    let thread = env
        .db
        .create_thread(env.opened.checkout.id, Some("Original"))
        .unwrap();
    let stale = thread.mutation_version;
    let current = env
        .db
        .rename_thread(thread.id, Some("Primeira janela"), stale)
        .unwrap();

    let rename = env
        .db
        .rename_thread(thread.id, Some("Segunda janela"), stale);
    let archive = env.db.set_archived(thread.id, true, stale);

    for result in [rename, archive] {
        assert!(matches!(
            result,
            Err(DbError::Conflict {
                expected: 0,
                actual: 1,
                ..
            })
        ));
    }
    assert_eq!(env.db.thread(thread.id).unwrap(), current);
}
