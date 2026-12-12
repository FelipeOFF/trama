//! The files marked as seen in a thread's review diff (#207): they come back after the database
//! opens again, each with the revision it was marked on and the base it was marked in (L200), and
//! belong to their thread.

#![allow(clippy::unwrap_used)]

use std::path::PathBuf;

use trama_core::CheckoutId;
use trama_db::{SeenFile, SeenMark};

use crate::common::env;

fn mark(checkout: CheckoutId, base: &str, path: &str, revision: Option<&str>) -> SeenMark {
    SeenMark {
        checkout,
        base: base.to_owned(),
        path: PathBuf::from(path),
        revision: revision.map(str::to_owned),
    }
}

fn seen(checkout: CheckoutId, base: &str, path: &str, revision: &str) -> SeenFile {
    SeenFile {
        checkout,
        base: base.to_owned(),
        path: PathBuf::from(path),
        revision: revision.to_owned(),
    }
}

#[test]
fn seen_files_survive_a_reopen_and_belong_to_their_thread() {
    let mut env = env();
    let thread = env.thread();
    let other = env.thread();
    let checkout = env.opened.checkout.id;
    env.db
        .set_seen_files(
            thread.id,
            &[
                mark(checkout, "last_commit", "src/b.rs", Some("rev-1")),
                mark(checkout, "last_commit", "a.txt", Some("rev-2")),
            ],
        )
        .unwrap();
    // Marking again keeps the newer revision; unmarking drops the file.
    env.db
        .set_seen_files(
            thread.id,
            &[
                mark(checkout, "last_commit", "src/b.rs", Some("rev-3")),
                mark(checkout, "last_commit", "a.txt", None),
            ],
        )
        .unwrap();
    env.reopen();

    assert_eq!(
        env.db.seen_files(thread.id).unwrap(),
        [seen(checkout, "last_commit", "src/b.rs", "rev-3")]
    );
    assert_eq!(env.db.seen_files(other.id).unwrap(), []);
}

#[test]
fn each_base_keeps_its_own_marks() {
    let mut env = env();
    let thread = env.thread().id;
    let checkout = env.opened.checkout.id;
    env.db
        .set_seen_files(
            thread,
            &[
                mark(checkout, "last_turn", "a.rs", Some("rev-1")),
                mark(checkout, "branch:develop", "a.rs", Some("rev-1")),
                mark(checkout, "branch", "a.rs", Some("rev-0")),
            ],
        )
        .unwrap();

    env.db
        .set_seen_files(thread, &[mark(checkout, "last_turn", "a.rs", None)])
        .unwrap();
    env.reopen();

    assert_eq!(
        env.db.seen_files(thread).unwrap(),
        [
            seen(checkout, "branch", "a.rs", "rev-0"),
            seen(checkout, "branch:develop", "a.rs", "rev-1"),
        ]
    );
}

#[test]
fn a_batch_of_marks_that_fails_leaves_none_of_them() {
    let mut env = env();
    let thread = env.thread().id;
    let checkout = env.opened.checkout.id;

    let result = env.db.set_seen_files(
        thread,
        &[
            mark(checkout, "last_turn", "a.rs", Some("rev-1")),
            mark(checkout, "last_turn", "b.rs", Some("rev-2")),
            mark(CheckoutId::new(), "last_turn", "c.rs", Some("rev-3")),
        ],
    );

    assert!(result.is_err());
    assert_eq!(env.db.seen_files(thread).unwrap(), []);
}

#[test]
fn the_marks_go_with_the_thread_and_with_the_checkout() {
    let mut env = env();
    let gone = env.thread().id;
    let kept = env.thread().id;
    let checkout = env.opened.checkout.id;
    std::fs::create_dir(env.dir.path().join("outro")).unwrap();
    let second = env
        .db
        .open_workspace(&env.dir.path().join("outro"))
        .unwrap()
        .checkout
        .id;
    for thread in [gone, kept] {
        env.db
            .set_seen_files(
                thread,
                &[
                    mark(checkout, "last_turn", "a.rs", Some("rev-1")),
                    mark(second, "last_turn", "b.rs", Some("rev-2")),
                ],
            )
            .unwrap();
    }

    env.db.delete_thread(gone).unwrap();
    let conn = rusqlite::Connection::open(env.db_path()).unwrap();
    conn.pragma_update(None, "foreign_keys", true).unwrap();
    conn.execute("DELETE FROM checkouts WHERE id = ?1", [second.as_bytes()])
        .unwrap();
    let gone_rows: i64 = conn
        .query_row(
            "SELECT count(*) FROM diff_seen_files WHERE thread_id = ?1",
            [gone.as_bytes()],
            |row| row.get(0),
        )
        .unwrap();
    env.reopen();

    assert_eq!(gone_rows, 0);
    assert_eq!(
        env.db.seen_files(kept).unwrap(),
        [seen(checkout, "last_turn", "a.rs", "rev-1")]
    );
}
