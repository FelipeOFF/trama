//! The base of the diff the person chose in a thread (#207, L199): it comes back after the
//! database opens again, with the branch picked in each checkout, and goes with the thread or the
//! checkout.

#![allow(clippy::unwrap_used)]

use std::fs;

use trama_core::{DiffBase, ThreadId};
use trama_db::{DbError, ForkKind};

use crate::common::env;

fn connection(env: &crate::common::Env) -> rusqlite::Connection {
    let conn = rusqlite::Connection::open(env.db_path()).unwrap();
    conn.pragma_update(None, "foreign_keys", true).unwrap();
    conn
}

fn branch_rows(env: &crate::common::Env, thread: ThreadId) -> i64 {
    connection(env)
        .query_row(
            "SELECT count(*) FROM thread_diff_base_branches WHERE thread_id = ?1",
            [thread.as_bytes()],
            |row| row.get(0),
        )
        .unwrap()
}

#[test]
fn a_thread_without_a_choice_has_no_base() {
    let mut env = env();
    let thread = env.thread();

    assert_eq!(env.db.thread_diff_base(thread.id).unwrap(), None);
}

#[test]
fn each_kind_of_base_comes_back_after_a_reopen() {
    let mut env = env();
    let checkout = env.opened.checkout.id;
    fs::create_dir(env.dir.path().join("outro")).unwrap();
    let second = env
        .db
        .open_workspace(&env.dir.path().join("outro"))
        .unwrap()
        .checkout
        .id;
    let picked = DiffBase::default_branch()
        .with_branch(checkout, "develop".to_owned())
        .with_branch(second, "release".to_owned());
    let bases = [
        DiffBase::default_branch(),
        picked,
        DiffBase::LastCommit,
        DiffBase::LastTurn,
    ];
    let threads: Vec<ThreadId> = bases.iter().map(|_| env.thread().id).collect();
    for (thread, base) in threads.iter().zip(&bases) {
        env.db.set_thread_diff_base(*thread, base).unwrap();
    }
    env.reopen();

    for (thread, base) in threads.iter().zip(&bases) {
        assert_eq!(
            env.db.thread_diff_base(*thread).unwrap().as_ref(),
            Some(base)
        );
    }
}

#[test]
fn choosing_another_kind_drops_the_picked_branches() {
    let mut env = env();
    let thread = env.thread().id;
    let checkout = env.opened.checkout.id;
    let develop = DiffBase::default_branch().with_branch(checkout, "develop".to_owned());
    env.db.set_thread_diff_base(thread, &develop).unwrap();
    assert_eq!(branch_rows(&env, thread), 1);

    env.db
        .set_thread_diff_base(thread, &DiffBase::LastCommit)
        .unwrap();

    assert_eq!(branch_rows(&env, thread), 0);
    assert_eq!(
        env.db.thread_diff_base(thread).unwrap(),
        Some(DiffBase::LastCommit)
    );
}

#[test]
fn the_base_goes_with_the_thread_and_a_branch_with_its_checkout() {
    let mut env = env();
    let thread = env.thread().id;
    let kept = env.thread().id;
    let checkout = env.opened.checkout.id;
    fs::create_dir(env.dir.path().join("outro")).unwrap();
    let second = env
        .db
        .open_workspace(&env.dir.path().join("outro"))
        .unwrap()
        .checkout
        .id;
    let picked = DiffBase::default_branch()
        .with_branch(checkout, "develop".to_owned())
        .with_branch(second, "release".to_owned());
    env.db.set_thread_diff_base(thread, &picked).unwrap();
    env.db.set_thread_diff_base(kept, &picked).unwrap();

    env.db.delete_thread(thread).unwrap();
    connection(&env)
        .execute("DELETE FROM checkouts WHERE id = ?1", [second.as_bytes()])
        .unwrap();
    env.reopen();

    assert_eq!(branch_rows(&env, thread), 0);
    let base_rows: i64 = connection(&env)
        .query_row(
            "SELECT count(*) FROM thread_diff_bases WHERE thread_id = ?1",
            [thread.as_bytes()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(base_rows, 0);
    assert_eq!(
        env.db.thread_diff_base(kept).unwrap(),
        Some(DiffBase::default_branch().with_branch(checkout, "develop".to_owned()))
    );
}

#[test]
fn a_fork_starts_without_a_chosen_base() {
    let mut env = env();
    let thread = env.thread().id;
    env.db
        .set_thread_diff_base(thread, &DiffBase::LastTurn)
        .unwrap();

    let fork = env.db.fork_thread(thread, None, ForkKind::Plain).unwrap();

    assert_eq!(env.db.thread_diff_base(fork.id).unwrap(), None);
}

#[test]
fn an_unknown_stored_kind_is_an_error() {
    let mut env = env();
    let thread = env.thread().id;
    let conn = connection(&env);
    conn.pragma_update(None, "ignore_check_constraints", true)
        .unwrap();
    conn.execute(
        "INSERT INTO thread_diff_bases (thread_id, kind) VALUES (?1, 'uncommitted')",
        [thread.as_bytes()],
    )
    .unwrap();

    let error = env.db.thread_diff_base(thread).unwrap_err();

    assert!(
        matches!(&error, DbError::UnknownValue { value, .. } if value == "uncommitted"),
        "{error:?}"
    );
}

#[test]
fn a_missing_thread_fails_as_its_seen_files_do() {
    let mut env = env();
    let missing = ThreadId::new();

    let base = env.db.thread_diff_base(missing).unwrap_err();
    let seen = env.db.seen_files(missing).unwrap_err();
    let set = env
        .db
        .set_thread_diff_base(missing, &DiffBase::LastTurn)
        .unwrap_err();

    assert_eq!(std::mem::discriminant(&base), std::mem::discriminant(&seen));
    assert_eq!(std::mem::discriminant(&set), std::mem::discriminant(&seen));
}
