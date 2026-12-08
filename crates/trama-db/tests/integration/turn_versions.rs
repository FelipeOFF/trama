//! The tree's state at the start and at the end of each turn (#205, L147, L172): the turn syncs the
//! checkout and records the heads of its timeline, tied to the turn, so the file pane can show a
//! file as it was before the thread's last turn, as the reference's "Recorded version".

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::fs;
use std::path::Path;

use common::{Env, model, text};
use trama_core::{StopReason, Thread, Turn, TurnId, TurnState};
use trama_db::{FileContent, TurnFile, TurnMoment};

const START: TurnMoment = TurnMoment::Start;
const END: TurnMoment = TurnMoment::End;

fn write(root: &Path, relative: &str, body: &str) {
    let path = root.join(relative);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, body).unwrap();
}

/// Closes the turn and opens the next one of the thread.
fn next_turn(env: &mut Env, thread: &Thread, turn: &Turn) -> Turn {
    let version = env.version(thread);
    env.db
        .advance_turn(
            turn.id,
            TurnState::Completed {
                stop: StopReason::EndTurn,
            },
            None,
            version,
        )
        .unwrap();
    let version = env.version(thread);
    let next = env
        .db
        .submit_prompt(thread.id, text("de novo"), model(), version)
        .unwrap()
        .turn()
        .unwrap()
        .0;
    let version = env.version(thread);
    env.db
        .advance_turn(next.id, TurnState::Streaming, None, version)
        .unwrap()
}

fn text_of(file: Option<TurnFile>) -> Option<String> {
    match file?.content? {
        FileContent::Text(text) => Some(text),
        other => panic!("not text: {other:?}"),
    }
}

#[test]
fn the_file_shows_as_it_was_before_the_last_turn_of_the_thread() {
    let mut env = common::env();
    let checkout = env.opened.checkout.id;
    let root = env.opened.checkout.root.clone();
    let (thread, turn) = env.streaming();
    write(&root, "notes.md", "the person's, before the turn\n");

    env.db.sync_turn(turn.id, START, checkout).unwrap();
    write(&root, "notes.md", "the agent's\n");
    env.db.sync_turn(turn.id, END, checkout).unwrap();
    write(&root, "notes.md", "edited after the turn\n");

    let file = env
        .db
        .file_before_last_turn(thread.id, &root.join("notes.md"))
        .unwrap();
    assert_eq!(file.as_ref().map(|file| file.turn), Some(turn.id));
    assert_eq!(
        text_of(file).as_deref(),
        Some("the person's, before the turn\n")
    );
    let versions = env.db.turn_versions(turn.id).unwrap();
    assert_eq!(
        versions
            .iter()
            .map(|version| version.moment)
            .collect::<Vec<_>>(),
        [START, END]
    );
    let before = env.db.before_last_turn(thread.id, checkout).unwrap();
    assert_eq!(before.as_ref(), Some(&versions[0]));
}

#[test]
fn a_second_start_of_the_same_turn_keeps_the_first() {
    let mut env = common::env();
    let checkout = env.opened.checkout.id;
    let root = env.opened.checkout.root.clone();
    let (thread, turn) = env.streaming();
    write(&root, "notes.md", "before\n");
    env.db.sync_turn(turn.id, START, checkout).unwrap();
    write(&root, "notes.md", "during\n");

    env.db.sync_turn(turn.id, START, checkout).unwrap();

    let file = env
        .db
        .file_before_last_turn(thread.id, &root.join("notes.md"))
        .unwrap();
    assert_eq!(text_of(file).as_deref(), Some("before\n"));
    let states: i64 = rusqlite::Connection::open(env.db_path())
        .unwrap()
        .query_row("SELECT COUNT(*) FROM tree_versions", [], |row| row.get(0))
        .unwrap();
    assert_eq!(
        states, 1,
        "a repeated start must not create an unused state"
    );
}

#[test]
fn a_last_turn_without_a_start_does_not_show_an_earlier_turns_version() {
    let mut env = common::env();
    let checkout = env.opened.checkout.id;
    let root = env.opened.checkout.root.clone();
    let (thread, first) = env.streaming();
    write(&root, "notes.md", "first\n");
    env.db.sync_turn(first.id, START, checkout).unwrap();
    env.db.sync_turn(first.id, END, checkout).unwrap();
    let second = next_turn(&mut env, &thread, &first);
    let path = root.join("notes.md");

    assert_eq!(env.db.before_last_turn(thread.id, checkout).unwrap(), None);
    assert_eq!(
        env.db.file_before_last_turn(thread.id, &path).unwrap(),
        None
    );
    env.db.sync_turn(second.id, END, checkout).unwrap();

    assert_eq!(
        env.db.file_before_last_turn(thread.id, &path).unwrap(),
        None
    );
    assert_eq!(env.db.before_last_turn(thread.id, checkout).unwrap(), None);
}

#[test]
fn a_missing_turn_does_not_commit_a_checkout_sync() {
    let mut env = common::env();
    let checkout = env.opened.checkout.id;
    let root = env.opened.checkout.root.clone();
    let initial = env.db.sync_checkout(checkout).unwrap();
    let before = env.db.timeline_files(initial.timeline.id).unwrap();
    write(&root, "notes.md", "no turn\n");

    assert!(env.db.sync_turn(TurnId::new(), END, checkout).is_err());
    assert_eq!(env.db.timeline_files(initial.timeline.id).unwrap(), before);
}

#[test]
fn a_turn_that_changed_nothing_shares_the_state_the_earlier_turn_recorded() {
    let mut env = common::env();
    let checkout = env.opened.checkout.id;
    let root = env.opened.checkout.root.clone();
    let (thread, first) = env.streaming();
    write(&root, "notes.md", "first\n");
    env.db.sync_turn(first.id, END, checkout).unwrap();
    let second = next_turn(&mut env, &thread, &first);
    env.clock.advance(1_000);
    env.db.sync_turn(second.id, END, checkout).unwrap();
    let third = next_turn(&mut env, &thread, &second);
    env.db.sync_turn(third.id, START, checkout).unwrap();
    write(&root, "notes.md", "third\n");
    env.db.sync_turn(third.id, END, checkout).unwrap();

    let state = |turn: &Turn, moment: TurnMoment| {
        let versions = env.db.turn_versions(turn.id).unwrap();
        let version = versions
            .iter()
            .find(|version| version.moment == moment)
            .unwrap();
        assert_eq!(version.checkout, checkout);
        version.clone()
    };
    let (first, second) = (state(&first, END), state(&second, END));
    let (third_start, third_end) = (state(&third, START), state(&third, END));
    assert_eq!(second.state, first.state);
    assert_eq!(second.heads, first.heads);
    assert_eq!(
        second.recorded_at.as_millis(),
        first.recorded_at.as_millis() + 1_000
    );
    // The start of a turn that finds the tree as the earlier turn left it shares that state.
    assert_eq!(third_start.state, second.state);
    assert_ne!(third_end.state, third_start.state);
    let file = env
        .db
        .file_before_last_turn(thread.id, &root.join("notes.md"))
        .unwrap();
    assert_eq!(file.map(|file| file.state), Some(third_start.state));
}

#[test]
fn the_last_turn_wins_and_a_file_it_did_not_start_with_has_no_contents() {
    let mut env = common::env();
    let checkout = env.opened.checkout.id;
    let root = env.opened.checkout.root.clone();
    let (thread, first) = env.streaming();
    write(&root, "notes.md", "first\n");
    write(&root, "gone.md", "soon deleted\n");
    env.db.sync_turn(first.id, START, checkout).unwrap();
    let second = next_turn(&mut env, &thread, &first);
    write(&root, "notes.md", "second\n");
    fs::remove_file(root.join("gone.md")).unwrap();
    env.db.sync_turn(second.id, START, checkout).unwrap();

    let before = |path: &str| {
        env.db
            .file_before_last_turn(thread.id, &root.join(path))
            .unwrap()
    };
    let notes = before("notes.md");
    assert_eq!(notes.as_ref().map(|file| file.turn), Some(second.id));
    assert_eq!(text_of(notes).as_deref(), Some("second\n"));
    let gone = before("gone.md");
    assert_eq!(gone.as_ref().map(|file| file.turn), Some(second.id));
    assert_eq!(gone.unwrap().content, None);
}

#[test]
fn a_thread_without_a_recorded_turn_or_a_path_outside_its_checkouts_has_no_turn_file() {
    let mut env = common::env();
    let checkout = env.opened.checkout.id;
    let root = env.opened.checkout.root.clone();
    let (thread, turn) = env.streaming();
    write(&root, "notes.md", "first\n");
    let notes = root.join("notes.md");

    assert_eq!(
        env.db.file_before_last_turn(thread.id, &notes).unwrap(),
        None
    );
    env.db.sync_turn(turn.id, START, checkout).unwrap();
    let other = env.dir.path().join("elsewhere/notes.md");
    assert_eq!(
        env.db.file_before_last_turn(thread.id, &other).unwrap(),
        None
    );
    let idle = env.thread();
    assert_eq!(env.db.file_before_last_turn(idle.id, &notes).unwrap(), None);
    assert_eq!(env.db.before_last_turn(idle.id, checkout).unwrap(), None);
}

#[test]
fn compacting_the_tree_keeps_only_the_state_it_still_has() {
    let mut env = common::env();
    let checkout = env.opened.checkout.id;
    let root = env.opened.checkout.root.clone();
    let (thread, first) = env.streaming();
    write(&root, "notes.md", "first\n");
    let synced = env.db.sync_turn(first.id, END, checkout).unwrap();
    let second = next_turn(&mut env, &thread, &first);
    env.db.sync_turn(second.id, START, checkout).unwrap();
    write(&root, "notes.md", "second\n");
    env.db.sync_turn(second.id, END, checkout).unwrap();

    env.db.compact_tree(synced.timeline.tree_id).unwrap();

    assert_eq!(env.db.turn_versions(first.id).unwrap(), []);
    let notes = root.join("notes.md");
    // The state from before the second turn is gone with the old epoch.
    assert_eq!(
        env.db.file_before_last_turn(thread.id, &notes).unwrap(),
        None
    );
    let third = next_turn(&mut env, &thread, &second);
    env.db.sync_turn(third.id, START, checkout).unwrap();
    assert_eq!(
        env.db.turn_versions(third.id).unwrap()[0].state,
        env.db.turn_versions(second.id).unwrap()[0].state
    );
    let file = env.db.file_before_last_turn(thread.id, &notes).unwrap();
    assert_eq!(text_of(file).as_deref(), Some("second\n"));
}

#[test]
fn a_new_recorded_state_cannot_reuse_the_id_of_one_removed_by_compaction() {
    let mut env = common::env();
    let checkout = env.opened.checkout.id;
    let root = env.opened.checkout.root.clone();
    let (thread, first) = env.streaming();
    write(&root, "notes.md", "first\n");
    let synced = env.db.sync_turn(first.id, END, checkout).unwrap();
    let previous = env.db.turn_versions(first.id).unwrap()[0].state;
    write(&root, "notes.md", "different\n");
    env.db.sync_checkout(checkout).unwrap();
    env.db.compact_tree(synced.timeline.tree_id).unwrap();
    assert!(env.db.turn_versions(first.id).unwrap().is_empty());

    let second = next_turn(&mut env, &thread, &first);
    env.db.sync_turn(second.id, END, checkout).unwrap();
    assert_ne!(env.db.turn_versions(second.id).unwrap()[0].state, previous);
}

#[test]
fn a_file_of_a_repository_inside_the_checkout_shows_as_that_repository_was_before_the_turn() {
    let (dir, _clock, mut db) = common::temp_db();
    let root = fs::canonicalize(dir.path()).unwrap().join("acme");
    fs::create_dir_all(root.join("api")).unwrap();
    common::git(&root.join("api"), &["init", "-q"]);
    write(&root, "README.md", "acme\n");
    write(&root, "api/main.rs", "fn main() {}\n");
    let opened = db.open_workspace(&root).unwrap();
    let thread = db
        .create_thread(opened.checkout.id, Some("Thread"))
        .unwrap();
    let (turn, _) = db
        .submit_prompt(
            thread.id,
            text("primeiro"),
            model(),
            thread.mutation_version,
        )
        .unwrap()
        .turn()
        .unwrap();

    db.sync_turn(turn.id, START, opened.checkout.id).unwrap();
    write(&root, "api/main.rs", "fn main() { later() }\n");

    assert_eq!(db.turn_versions(turn.id).unwrap().len(), 2);
    let file = db
        .file_before_last_turn(thread.id, &root.join("api/main.rs"))
        .unwrap();
    assert_eq!(text_of(file).as_deref(), Some("fn main() {}\n"));
    let readme = db
        .file_before_last_turn(thread.id, &root.join("README.md"))
        .unwrap();
    assert_eq!(text_of(readme).as_deref(), Some("acme\n"));
}

#[test]
fn the_migration_adds_the_turn_versions_to_an_existing_database() {
    let mut env = common::env();
    let checkout = env.opened.checkout.id;
    let root = env.opened.checkout.root.clone();
    let (thread, turn) = env.streaming();
    rusqlite::Connection::open(env.db_path())
        .unwrap()
        .execute_batch(
            "ALTER TABLE request_usage DROP COLUMN metered_api;
             DROP TABLE turn_versions;
             DROP TABLE tree_versions;
             DELETE FROM schema_migrations WHERE version > 64;
             PRAGMA user_version = 64;",
        )
        .unwrap();
    env.reopen();
    write(&root, "notes.md", "first\n");

    env.db.sync_turn(turn.id, START, checkout).unwrap();

    let file = env
        .db
        .file_before_last_turn(thread.id, &root.join("notes.md"))
        .unwrap();
    assert_eq!(text_of(file).as_deref(), Some("first\n"));
}

#[test]
fn an_existing_version_65_keeps_end_records_and_can_record_starts() {
    let mut env = common::env();
    let checkout = env.opened.checkout.id;
    let root = env.opened.checkout.root.clone();
    let (thread, turn) = env.streaming();
    write(&root, "notes.md", "old end\n");
    env.db.sync_turn(turn.id, END, checkout).unwrap();
    let old_end = env.db.turn_versions(turn.id).unwrap().pop().unwrap();
    rusqlite::Connection::open(env.db_path())
        .unwrap()
        .execute_batch(
            "ALTER TABLE request_usage DROP COLUMN metered_api;
             CREATE TABLE turn_versions_v65 (
                 turn_id BLOB NOT NULL REFERENCES turns (id) ON DELETE CASCADE,
                 checkout_id BLOB NOT NULL REFERENCES checkouts (id) ON DELETE CASCADE,
                 version_id INTEGER NOT NULL REFERENCES tree_versions (id) ON DELETE CASCADE,
                 recorded_at INTEGER NOT NULL,
                 PRIMARY KEY (turn_id, checkout_id)
             ) STRICT;
             INSERT INTO turn_versions_v65
                 SELECT turn_id, checkout_id, version_id, recorded_at FROM turn_versions;
             DROP TABLE turn_versions;
             ALTER TABLE turn_versions_v65 RENAME TO turn_versions;
             CREATE INDEX turn_versions_by_version ON turn_versions (version_id);
             CREATE INDEX turn_versions_by_checkout ON turn_versions (checkout_id);
             DELETE FROM schema_migrations WHERE version > 65;
             PRAGMA user_version = 65;",
        )
        .unwrap();

    env.reopen();

    assert_eq!(env.db.turn_versions(turn.id).unwrap(), [old_end]);
    assert_eq!(env.db.before_last_turn(thread.id, checkout).unwrap(), None);

    let next = next_turn(&mut env, &thread, &turn);
    write(&root, "notes.md", "new start\n");
    env.db.sync_turn(next.id, START, checkout).unwrap();
    let latest = env
        .db
        .file_before_last_turn(thread.id, &root.join("notes.md"))
        .unwrap();
    assert_eq!(text_of(latest).as_deref(), Some("new start\n"));
}

#[test]
fn a_version_65_that_already_has_moments_keeps_its_start_records() {
    let mut env = common::env();
    let checkout = env.opened.checkout.id;
    let (thread, turn) = env.streaming();
    env.db.sync_turn(turn.id, START, checkout).unwrap();
    let before = env.db.before_last_turn(thread.id, checkout).unwrap();
    rusqlite::Connection::open(env.db_path())
        .unwrap()
        .execute_batch(
            "ALTER TABLE request_usage DROP COLUMN metered_api;
             DELETE FROM schema_migrations WHERE version > 65;
             PRAGMA user_version = 65;",
        )
        .unwrap();

    env.reopen();

    assert!(before.is_some());
    assert_eq!(
        env.db.info().unwrap().schema_version,
        trama_db::SCHEMA_VERSION
    );
    assert_eq!(
        env.db.before_last_turn(thread.id, checkout).unwrap(),
        before
    );
}
