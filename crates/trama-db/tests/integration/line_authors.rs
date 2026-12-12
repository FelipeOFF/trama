//! Line authorship (#209, L151): each write by an agent or by the person records who wrote the
//! lines it changed, with the thread and the turn; the other lines keep their authors as lines
//! are inserted or deleted above them, and a line changed outside the Trama has no author.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common::{self, Env, START};

use std::fs;
use std::path::{Path, PathBuf};

use trama_core::{ThreadId, Timestamp, TurnId};
use trama_db::{LineAuthor, LineWrite, LineWriter, TurnMoment};

fn path(env: &Env) -> PathBuf {
    env.opened.checkout.root.join("src/lib.rs")
}

const fn agent(thread: ThreadId, turn: TurnId) -> LineAuthor {
    LineAuthor::Thread {
        thread,
        turn: Some(turn),
    }
}

/// Who wrote each line of the text, as the file pane shows it: `-` for a line without an author,
/// `you` for the person and the thread's title for an agent.
fn authors(env: &Env, path: &Path, current: &str) -> Vec<String> {
    env.db
        .line_authors(path, current)
        .unwrap()
        .into_iter()
        .map(|writer| match writer {
            None => "-".to_owned(),
            Some(LineWriter {
                author: LineAuthor::Person,
                ..
            }) => "you".to_owned(),
            Some(writer) => writer.title.unwrap_or_else(|| "untitled".to_owned()),
        })
        .collect()
}

#[test]
fn a_write_authors_only_the_lines_it_changed() {
    let mut env = common::env();
    let (thread, turn) = env.streaming();
    let file = path(&env);

    env.db
        .record_line_write(
            &file,
            Some("a\nb\nc\n"),
            "a\nB\nc\nd\n",
            agent(thread.id, turn.id),
        )
        .unwrap();

    assert_eq!(
        authors(&env, &file, "a\nB\nc\nd\n"),
        ["-", "Thread", "-", "Thread"]
    );
    let line = env.db.line_authors(&file, "a\nB\nc\nd\n").unwrap()[1]
        .clone()
        .unwrap();
    assert_eq!(line.author, agent(thread.id, turn.id));
    assert_eq!(line.at, START);
}

#[test]
fn authorship_survives_normalizing_crlf_and_the_utf8_signature_for_display() {
    let mut env = common::env();
    let (thread, turn) = env.streaming();
    let file = path(&env);
    env.db
        .record_line_write(
            &file,
            Some("\u{feff}a\r\nb\r\nc"),
            "\u{feff}A\r\nb\r\nC",
            agent(thread.id, turn.id),
        )
        .unwrap();

    assert_eq!(authors(&env, &file, "A\nb\nC"), ["Thread", "-", "Thread"]);
    assert_eq!(authors(&env, &file, "A\nB\nC"), ["Thread", "-", "Thread"]);
}

#[test]
fn a_tool_call_keeps_earlier_authors_if_one_of_its_writes_fails() {
    let mut env = common::env();
    let file = path(&env);
    env.db
        .record_line_write(&file, None, "original", LineAuthor::Person)
        .unwrap();
    let writes = [
        LineWrite {
            path: file.clone(),
            before: None,
            after: None,
        },
        LineWrite {
            path: file.with_extension("txt"),
            before: None,
            after: Some("new file".to_owned()),
        },
    ];
    let missing_thread = LineAuthor::Thread {
        thread: ThreadId::new(),
        turn: None,
    };

    assert!(env.db.record_line_writes(&writes, missing_thread).is_err());
    assert_eq!(authors(&env, &file, "original"), ["you"]);
}

#[test]
fn a_large_file_can_be_truncated_and_written_again_without_restoring_old_authors() {
    let mut env = common::env();
    let (thread, turn) = env.streaming();
    let file = path(&env);
    let text = "first\n".repeat(3_000) + "last";
    env.db
        .record_line_write(&file, None, &text, agent(thread.id, turn.id))
        .unwrap();
    let lines = env.db.line_authors(&file, &text).unwrap();
    assert_eq!(lines.len(), 3_001);
    assert!(lines.iter().all(|line| {
        line.as_ref()
            .is_some_and(|writer| writer.author == agent(thread.id, turn.id))
    }));

    env.db
        .record_line_write(&file, Some(&text), "", LineAuthor::Person)
        .unwrap();
    assert!(env.db.line_authors(&file, "").unwrap().is_empty());
    assert_eq!(authors(&env, &file, "last"), ["-"]);
}

#[test]
fn lines_keep_their_authors_when_lines_are_inserted_or_deleted_above_them() {
    let mut env = common::env();
    let (thread, turn) = env.streaming();
    let file = path(&env);
    env.db
        .record_line_write(
            &file,
            Some("a\nb\nc\n"),
            "a\nB\nc\n",
            agent(thread.id, turn.id),
        )
        .unwrap();

    env.db
        .record_line_write(
            &file,
            Some("a\nB\nc\n"),
            "x\ny\na\nB\nc\n",
            LineAuthor::Person,
        )
        .unwrap();
    assert_eq!(
        authors(&env, &file, "x\ny\na\nB\nc\n"),
        ["you", "you", "-", "Thread", "-"]
    );

    env.db
        .record_line_write(
            &file,
            Some("x\ny\na\nB\nc\n"),
            "y\nB\nc\n",
            LineAuthor::Person,
        )
        .unwrap();
    env.reopen();
    assert_eq!(authors(&env, &file, "y\nB\nc\n"), ["you", "Thread", "-"]);
}

#[test]
fn a_line_changed_outside_the_trama_has_no_author() {
    let mut env = common::env();
    let (thread, turn) = env.streaming();
    let file = path(&env);
    env.db
        .record_line_write(&file, None, "one\ntwo\nthree\n", agent(thread.id, turn.id))
        .unwrap();
    assert_eq!(
        authors(&env, &file, "one\ntwo\nthree\n"),
        ["Thread", "Thread", "Thread"]
    );

    // The disk now holds a line nobody in the Trama wrote, above and in place of the agent's.
    assert_eq!(
        authors(&env, &file, "zero\none\nTWO\nthree\n"),
        ["-", "Thread", "-", "Thread"]
    );

    // The person's next write starts from that disk: the outside line stays without author.
    env.db
        .record_line_write(
            &file,
            Some("zero\none\nTWO\nthree\n"),
            "zero\none\nTWO\nthree\nfour\n",
            LineAuthor::Person,
        )
        .unwrap();
    assert_eq!(
        authors(&env, &file, "zero\none\nTWO\nthree\nfour\n"),
        ["-", "Thread", "-", "Thread", "you"]
    );
}

#[test]
fn a_file_without_writes_has_no_authors_and_a_removed_file_forgets_them() {
    let mut env = common::env();
    let (thread, turn) = env.streaming();
    let file = path(&env);
    assert_eq!(authors(&env, &file, "a\nb\n"), ["-", "-"]);

    env.db
        .record_line_write(&file, None, "a\nb\n", agent(thread.id, turn.id))
        .unwrap();
    env.db.forget_line_authors(&file).unwrap();

    assert_eq!(authors(&env, &file, "a\nb\n"), ["-", "-"]);
}

#[test]
fn deleting_the_thread_leaves_its_lines_without_author() {
    let mut env = common::env();
    let thread = env.thread();
    let file = path(&env);
    let author = LineAuthor::Thread {
        thread: thread.id,
        turn: None,
    };
    env.db
        .record_line_write(&file, None, "a\n", author)
        .unwrap();
    env.db
        .record_line_write(&file, Some("a\n"), "a\nb\n", LineAuthor::Person)
        .unwrap();

    env.db.delete_thread(thread.id).unwrap();

    assert_eq!(authors(&env, &file, "a\nb\n"), ["-", "you"]);
}

fn write(root: &Path, relative: &str, body: &str) {
    let path = root.join(relative);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, body).unwrap();
}

#[test]
fn a_file_removed_or_replaced_with_binary_during_an_acp_turn_forgets_its_authors() {
    let mut env = common::env();
    let checkout = env.opened.checkout.id;
    let root = env.opened.checkout.root.clone();
    let (thread, turn) = env.streaming();
    let paths = ["removed.txt", "binary.txt"];
    for name in paths {
        write(&root, name, "original\n");
        env.db
            .record_line_write(
                &root.join(name),
                None,
                "original\n",
                agent(thread.id, turn.id),
            )
            .unwrap();
    }
    env.db
        .sync_turn(turn.id, TurnMoment::Start, checkout)
        .unwrap();

    fs::remove_file(root.join(paths[0])).unwrap();
    fs::write(root.join(paths[1]), b"\0binary").unwrap();
    env.db
        .sync_turn(turn.id, TurnMoment::End, checkout)
        .unwrap();
    let changed = env.db.attribute_turn(turn.id).unwrap();

    for name in paths {
        let file = root.join(name);
        write(&root, name, "original\n");
        assert_eq!(authors(&env, &file, "original\n"), ["-"]);
        assert!(changed.contains(&file));
    }
}

#[test]
fn an_agent_turn_authors_what_changed_during_it_except_the_persons_writes() {
    let mut env = common::env();
    let checkout = env.opened.checkout.id;
    let root = env.opened.checkout.root.clone();
    let file = path(&env);
    write(&root, "src/lib.rs", "a\nb\nc\nd\n");
    write(&root, "notes.md", "untouched\n");
    let (thread, turn) = env.streaming();
    env.db
        .sync_turn(turn.id, TurnMoment::Start, checkout)
        .unwrap();

    // The agent changes the first line; the person, from the editor, the third.
    env.clock.advance(1_000);
    write(&root, "src/lib.rs", "A\nb\nc\nd\n");
    env.db
        .record_line_write(
            &file,
            Some("A\nb\nc\nd\n"),
            "A\nb\nC\nd\n",
            LineAuthor::Person,
        )
        .unwrap();
    write(&root, "src/lib.rs", "A\nb\nC\nd\nE\n");
    write(&root, "src/new.rs", "fn new() {}\n");
    env.db
        .sync_turn(turn.id, TurnMoment::End, checkout)
        .unwrap();

    env.db.attribute_turn(turn.id).unwrap();

    assert_eq!(
        authors(&env, &file, "A\nb\nC\nd\nE\n"),
        ["Thread", "-", "you", "-", "Thread"]
    );
    assert_eq!(
        authors(&env, &root.join("src/new.rs"), "fn new() {}\n"),
        ["Thread"]
    );
    assert_eq!(authors(&env, &root.join("notes.md"), "untouched\n"), ["-"]);
    let line = env.db.line_authors(&file, "A\nb\nC\nd\nE\n").unwrap()[0]
        .clone()
        .unwrap();
    assert_eq!(line.author, agent(thread.id, turn.id));
}

#[test]
fn the_persons_writes_since_a_moment_name_their_files() {
    let mut env = common::env();
    let (thread, turn) = env.streaming();
    let root = env.opened.checkout.root.clone();
    let (early, late, theirs) = (
        root.join("early.rs"),
        root.join("late.rs"),
        root.join("a.rs"),
    );
    env.db
        .record_line_write(&early, Some("a\n"), "b\n", LineAuthor::Person)
        .unwrap();
    env.clock.advance(5_000);
    env.db
        .record_line_write(&late, Some("a\nb\n"), "a\n", LineAuthor::Person)
        .unwrap();
    env.db
        .record_line_write(&theirs, None, "a\n", agent(thread.id, turn.id))
        .unwrap();

    let since = Timestamp::from_millis(START.as_millis() + 1_000);
    let written = env
        .db
        .person_wrote_since(&[early, late.clone(), theirs], since)
        .unwrap();

    // A write that only deleted lines still counts.
    assert_eq!(written.into_iter().collect::<Vec<_>>(), [late]);
}
