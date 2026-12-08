//! The tree's state at the end of each turn (#205, L147): the end of a turn syncs the checkout and
//! records the heads of its timeline, tied to the turn, so the file pane can show a file as the
//! thread's last turn left it.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::fs;
use std::path::Path;

use common::{Env, model, text};
use trama_core::{StopReason, Thread, Turn, TurnId, TurnState};
use trama_db::{FileContent, TurnFile};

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
fn the_file_shows_as_the_last_turn_of_the_thread_left_it() {
    let mut env = common::env();
    let checkout = env.opened.checkout.id;
    let root = env.opened.checkout.root.clone();
    let (thread, turn) = env.streaming();
    write(&root, "notes.md", "first\n");

    env.db.sync_turn(turn.id, checkout).unwrap();
    write(&root, "notes.md", "edited after the turn\n");

    let file = env.db.turn_file(thread.id, &root.join("notes.md")).unwrap();
    assert_eq!(file.as_ref().map(|file| file.turn), Some(turn.id));
    assert_eq!(text_of(file).as_deref(), Some("first\n"));
}

#[test]
fn a_missing_turn_does_not_commit_a_checkout_sync() {
    let mut env = common::env();
    let checkout = env.opened.checkout.id;
    let root = env.opened.checkout.root.clone();
    let initial = env.db.sync_checkout(checkout).unwrap();
    let before = env.db.timeline_files(initial.timeline.id).unwrap();
    write(&root, "notes.md", "no turn\n");

    assert!(env.db.sync_turn(TurnId::new(), checkout).is_err());
    assert_eq!(env.db.timeline_files(initial.timeline.id).unwrap(), before);
}

#[test]
fn a_turn_that_changed_nothing_shares_the_state_the_earlier_turn_recorded() {
    let mut env = common::env();
    let checkout = env.opened.checkout.id;
    let root = env.opened.checkout.root.clone();
    let (thread, first) = env.streaming();
    write(&root, "notes.md", "first\n");
    env.db.sync_turn(first.id, checkout).unwrap();
    let second = next_turn(&mut env, &thread, &first);
    env.clock.advance(1_000);
    env.db.sync_turn(second.id, checkout).unwrap();
    let third = next_turn(&mut env, &thread, &second);
    write(&root, "notes.md", "third\n");
    env.db.sync_turn(third.id, checkout).unwrap();

    let state = |turn: &Turn| {
        let versions = env.db.turn_versions(turn.id).unwrap();
        assert_eq!(versions.len(), 1);
        assert_eq!(versions[0].checkout, checkout);
        versions[0].clone()
    };
    let (first, second, third) = (state(&first), state(&second), state(&third));
    assert_eq!(second.state, first.state);
    assert_eq!(second.heads, first.heads);
    assert_eq!(
        second.recorded_at.as_millis(),
        first.recorded_at.as_millis() + 1_000
    );
    assert_ne!(third.state, second.state);
    let file = env.db.turn_file(thread.id, &root.join("notes.md")).unwrap();
    assert_eq!(file.map(|file| file.state), Some(third.state));
}

#[test]
fn the_last_turn_wins_and_a_file_it_did_not_have_has_no_contents() {
    let mut env = common::env();
    let checkout = env.opened.checkout.id;
    let root = env.opened.checkout.root.clone();
    let (thread, first) = env.streaming();
    write(&root, "notes.md", "first\n");
    write(&root, "gone.md", "soon deleted\n");
    env.db.sync_turn(first.id, checkout).unwrap();
    let second = next_turn(&mut env, &thread, &first);
    write(&root, "notes.md", "second\n");
    fs::remove_file(root.join("gone.md")).unwrap();
    env.db.sync_turn(second.id, checkout).unwrap();

    let notes = env.db.turn_file(thread.id, &root.join("notes.md")).unwrap();
    assert_eq!(notes.as_ref().map(|file| file.turn), Some(second.id));
    assert_eq!(text_of(notes).as_deref(), Some("second\n"));
    let gone = env.db.turn_file(thread.id, &root.join("gone.md")).unwrap();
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

    assert_eq!(
        env.db.turn_file(thread.id, &root.join("notes.md")).unwrap(),
        None
    );
    env.db.sync_turn(turn.id, checkout).unwrap();
    let other = env.dir.path().join("elsewhere/notes.md");
    assert_eq!(env.db.turn_file(thread.id, &other).unwrap(), None);
    let idle = env.thread();
    assert_eq!(
        env.db.turn_file(idle.id, &root.join("notes.md")).unwrap(),
        None
    );
}

#[test]
fn compacting_the_tree_keeps_only_the_state_it_still_has() {
    let mut env = common::env();
    let checkout = env.opened.checkout.id;
    let root = env.opened.checkout.root.clone();
    let (thread, first) = env.streaming();
    write(&root, "notes.md", "first\n");
    let synced = env.db.sync_turn(first.id, checkout).unwrap();
    let second = next_turn(&mut env, &thread, &first);
    write(&root, "notes.md", "second\n");
    env.db.sync_turn(second.id, checkout).unwrap();

    env.db.compact_tree(synced.timeline.tree_id).unwrap();

    assert_eq!(env.db.turn_versions(first.id).unwrap(), []);
    let file = env.db.turn_file(thread.id, &root.join("notes.md")).unwrap();
    assert_eq!(file.as_ref().map(|file| file.turn), Some(second.id));
    assert_eq!(text_of(file).as_deref(), Some("second\n"));
    let third = next_turn(&mut env, &thread, &second);
    env.db.sync_turn(third.id, checkout).unwrap();
    assert_eq!(
        env.db.turn_versions(third.id).unwrap()[0].state,
        env.db.turn_versions(second.id).unwrap()[0].state
    );
}

#[test]
fn a_new_recorded_state_cannot_reuse_the_id_of_one_removed_by_compaction() {
    let mut env = common::env();
    let checkout = env.opened.checkout.id;
    let root = env.opened.checkout.root.clone();
    let (thread, first) = env.streaming();
    write(&root, "notes.md", "first\n");
    let synced = env.db.sync_turn(first.id, checkout).unwrap();
    let previous = env.db.turn_versions(first.id).unwrap()[0].state;
    write(&root, "notes.md", "different\n");
    env.db.sync_checkout(checkout).unwrap();
    env.db.compact_tree(synced.timeline.tree_id).unwrap();
    assert!(env.db.turn_versions(first.id).unwrap().is_empty());

    let second = next_turn(&mut env, &thread, &first);
    env.db.sync_turn(second.id, checkout).unwrap();
    assert_ne!(env.db.turn_versions(second.id).unwrap()[0].state, previous);
}

#[test]
fn a_file_of_a_repository_inside_the_checkout_shows_as_the_turn_left_that_repository() {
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

    db.sync_turn(turn.id, opened.checkout.id).unwrap();
    write(&root, "api/main.rs", "fn main() { later() }\n");

    assert_eq!(db.turn_versions(turn.id).unwrap().len(), 2);
    let file = db.turn_file(thread.id, &root.join("api/main.rs")).unwrap();
    assert_eq!(text_of(file).as_deref(), Some("fn main() {}\n"));
    let readme = db.turn_file(thread.id, &root.join("README.md")).unwrap();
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
            "DROP TABLE turn_versions;
             DROP TABLE tree_versions;
             DELETE FROM schema_migrations WHERE version = 65;
             PRAGMA user_version = 64;",
        )
        .unwrap();
    env.reopen();
    write(&root, "notes.md", "first\n");

    env.db.sync_turn(turn.id, checkout).unwrap();

    let file = env.db.turn_file(thread.id, &root.join("notes.md")).unwrap();
    assert_eq!(text_of(file).as_deref(), Some("first\n"));
}
