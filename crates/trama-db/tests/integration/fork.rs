//! The fork of a thread (#142) at the database: the copied turns keep their compactions, mapped to
//! the copied messages and the pages of their retained tool outputs, a message of another thread is
//! not found, and the origin stays as it was.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common::{Env, env, model, text};

use trama_core::external::SessionId;
use trama_core::{CompactionContent, ContentBlock, Role, StopReason, Thread, Turn, TurnState};
use trama_db::{ChildKind, DbError, ForkKind};

#[test]
fn a_fork_keeps_the_compactions_of_the_messages_it_copies() {
    let mut env = env();
    let (thread, turn) = env.streaming();
    let prompt = env.db.load_transcript(thread.id).unwrap().turns[0].messages[0].id;
    let version = env.version(&thread);
    let reply = env
        .db
        .append_message(turn.id, Role::Assistant, text("feito"), version)
        .unwrap();
    for (through, text) in [(prompt, "first"), (prompt, "second"), (reply.id, "later")] {
        let version = env.version(&thread);
        env.db
            .record_compaction(
                turn.id,
                through,
                CompactionContent::Summary {
                    text: text.to_owned(),
                },
                version,
            )
            .unwrap();
    }
    let version = env.version(&thread);
    env.db
        .close_turn(
            turn.id,
            None,
            TurnState::Completed {
                stop: StopReason::EndTurn,
            },
            None,
            version,
        )
        .unwrap();
    env.db
        .save_turn_summary(thread.id, turn.id, "The parser was fixed.")
        .unwrap();
    env.db.toggle_message_bookmark(thread.id, prompt).unwrap();
    let before = env.db.load_transcript(thread.id).unwrap();

    let whole = env
        .db
        .fork_thread(thread.id, Some(reply.id), ForkKind::Review)
        .unwrap();
    let only_prompt = env
        .db
        .fork_thread(thread.id, Some(prompt), ForkKind::Plain)
        .unwrap();

    let copied = env.db.load_transcript(whole.id).unwrap();
    let record = &copied.turns[0];
    assert_eq!(record.messages.len(), 2);
    assert_eq!(record.turn.state, before.turns[0].turn.state);
    assert_eq!(record.summary, before.turns[0].summary);
    assert_eq!(record.bookmarks, [record.messages[0].id]);
    assert_eq!(record.compactions.len(), 3);
    assert_eq!(record.compactions[0].through, record.messages[0].id);
    assert_eq!(record.compactions[0].thread_id, whole.id);
    assert_eq!(record.compactions[2].through, record.messages[1].id);
    let contents = |compactions: &[trama_core::Compaction]| {
        compactions
            .iter()
            .map(|entry| entry.content.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        contents(&record.compactions),
        contents(&before.turns[0].compactions)
    );
    let cut = env.db.load_transcript(only_prompt.id).unwrap();
    assert_eq!(cut.turns[0].messages.len(), 1);
    assert_eq!(cut.turns[0].summary, None);
    assert_eq!(cut.turns[0].bookmarks, [cut.turns[0].messages[0].id]);
    assert_eq!(
        cut.turns[0].messages[0].content,
        before.turns[0].messages[0].content
    );
    assert_eq!(
        contents(&cut.turns[0].compactions),
        contents(&before.turns[0].compactions[..2])
    );
    assert_eq!(env.db.load_transcript(thread.id).unwrap(), before);
}

#[test]
fn a_message_of_another_thread_is_not_found_in_the_one_forked() {
    let mut env = env();
    let (first, _) = env.streaming();
    let (other, _) = env.streaming();
    let message = env.db.load_transcript(other.id).unwrap().turns[0].messages[0].id;

    let refused = env
        .db
        .fork_thread(first.id, Some(message), ForkKind::Plain)
        .unwrap_err();

    assert!(matches!(refused, DbError::NotFound { .. }), "{refused:?}");
}

fn complete(env: &mut Env, thread: &Thread, turn: &Turn) {
    let version = env.version(thread);
    env.db
        .close_turn(
            turn.id,
            None,
            TurnState::Completed {
                stop: StopReason::EndTurn,
            },
            None,
            version,
        )
        .unwrap();
}

#[test]
fn a_fork_reads_the_retained_outputs_of_its_origin_after_the_origin_changes() {
    let mut env = env();
    let (thread, turn) = env.streaming();
    let pages = vec!["first page".to_owned(), "second page".to_owned()];
    let retained = env
        .db
        .retain_tool_output(turn.id, "toolu_1", &pages, env.version(&thread))
        .unwrap();
    let version = env.version(&thread);
    let result = env
        .db
        .append_message(
            turn.id,
            Role::User,
            vec![ContentBlock::ToolResult {
                tool_use_id: "toolu_1".to_owned(),
                content: retained.handle.clone(),
                is_error: false,
            }],
            version,
        )
        .unwrap();
    complete(&mut env, &thread, &turn);
    let prompt = env.db.load_transcript(thread.id).unwrap().turns[0].messages[0].id;
    let kept = env
        .db
        .fork_thread(thread.id, Some(result.id), ForkKind::Plain)
        .unwrap();
    let deleted = env
        .db
        .fork_thread(thread.id, None, ForkKind::Plain)
        .unwrap();
    let before_result = env
        .db
        .fork_thread(thread.id, Some(prompt), ForkKind::Plain)
        .unwrap();
    let page = |env: &Env, thread: &Thread, page| {
        env.db
            .tool_output_page(thread.id, &retained.handle, page)
            .unwrap()
    };

    assert_eq!(
        env.db.tool_output(kept.id, &retained.handle).unwrap(),
        Some(retained.clone())
    );
    assert_eq!(page(&env, &kept, 2), Some("second page".to_owned()));
    assert_eq!(page(&env, &before_result, 2), None);
    env.db.delete_thread(deleted.id).unwrap();
    assert_eq!(page(&env, &thread, 1), Some("first page".to_owned()));
    assert_eq!(page(&env, &kept, 1), Some("first page".to_owned()));
    let version = env.version(&thread);
    let (edited, _) = env
        .db
        .edit_message(thread.id, prompt, text("another"), model(), version)
        .unwrap();

    assert_eq!(page(&env, &thread, 1), None);
    assert_eq!(page(&env, &kept, 2), Some("second page".to_owned()));
    let again = env
        .db
        .retain_tool_output(edited.id, "toolu_2", &pages, env.version(&thread))
        .unwrap();
    assert_ne!(again.handle, retained.handle);
}

#[test]
fn a_pending_fork_cannot_be_opened_or_unarchived() {
    let mut env = env();
    let (origin, _) = env.streaming();
    let (fork, isolation) = env.db.stage_fork(origin.id, None, ForkKind::Plain).unwrap();
    assert!(isolation.is_none());

    assert!(matches!(
        env.db.thread(fork.id),
        Err(DbError::NotFound { .. })
    ));
    let listed = env.db.list_threads(origin.workspace_id, true).unwrap();
    assert!(listed.iter().all(|thread| thread.id != fork.id));
    let (_, visible, archived) = env.db.instance_threads_with_archive().unwrap();
    assert!(
        visible
            .into_iter()
            .chain(archived)
            .all(|row| row.thread.id != fork.id)
    );
    assert!(matches!(
        env.db.set_archived(fork.id, false, fork.mutation_version),
        Err(DbError::NotFound { .. })
    ));
}

#[test]
fn a_land_fork_is_not_published_when_the_origin_changes_during_the_copy() {
    let mut env = env();
    let (origin, turn) = env.streaming();
    env.db
        .advance_turn(
            turn.id,
            TurnState::Completed {
                stop: StopReason::EndTurn,
            },
            None,
            env.version(&origin),
        )
        .unwrap();
    let (fork, _) = env.db.stage_fork(origin.id, None, ForkKind::Land).unwrap();
    let checkout = env.db.checkout(origin.checkout_id).unwrap();
    env.db
        .rename_thread(
            origin.id,
            Some("Changed during the copy"),
            env.version(&origin),
        )
        .unwrap();

    let result = env
        .db
        .record_isolation(fork.id, checkout.id, &checkout.root, None, &[]);

    assert!(matches!(result, Err(DbError::LandSourceChanged)));
    assert!(matches!(
        env.db.thread(fork.id),
        Err(DbError::NotFound { .. })
    ));
    assert!(env.db.isolation(fork.id).unwrap().is_none());
}

#[test]
fn checked_deletion_preserves_a_fork_created_after_inspection() {
    let mut env = env();
    let (origin, turn) = env.streaming();
    complete(&mut env, &origin, &turn);
    let checked = env.db.family_isolations(origin.id).unwrap();
    let fork = env
        .db
        .fork_thread(origin.id, None, ForkKind::Plain)
        .unwrap();

    assert!(matches!(
        env.db.delete_checked_family(origin.id, &checked, None),
        Err(DbError::ThreadFamilyChanged { .. })
    ));
    assert_eq!(env.db.fork_parent(fork.id).unwrap(), Some(origin.id));
}

#[test]
fn each_child_thread_says_what_kind_it_is() {
    let mut env = env();
    let (origin, turn) = env.streaming();
    complete(&mut env, &origin, &turn);
    let plain = env
        .db
        .fork_thread(origin.id, None, ForkKind::Plain)
        .unwrap();
    let review = env
        .db
        .fork_thread(origin.id, None, ForkKind::Review)
        .unwrap();
    let version = env.version(&origin);
    let subagent = env
        .db
        .child_thread(origin.id, &SessionId::new("sub-1"), version)
        .unwrap();

    let (_, visible, _) = env.db.instance_threads_with_archive().unwrap();
    let kind = |id| {
        visible
            .iter()
            .find(|row| row.thread.id == id)
            .unwrap()
            .state
            .child_kind
    };
    assert_eq!(kind(origin.id), None);
    assert_eq!(kind(plain.id), Some(ChildKind::Plain));
    assert_eq!(kind(review.id), Some(ChildKind::Review));
    assert_eq!(kind(subagent.id), Some(ChildKind::Subagent));
    assert_eq!(
        env.db.thread_state(review.id).unwrap().child_kind,
        Some(ChildKind::Review)
    );
}

#[test]
fn the_time_of_each_tool_call_stays_with_its_turn_goes_with_a_fork_and_leaves_with_the_thread() {
    let mut env = env();
    let (thread, turn) = env.streaming();
    env.db.record_tool_duration(turn.id, "toolu_1", 18).unwrap();
    env.db
        .record_tool_duration(turn.id, "toolu_2", 1_250)
        .unwrap();
    env.db.record_tool_duration(turn.id, "toolu_1", 20).unwrap();
    complete(&mut env, &thread, &turn);
    let durations = |env: &Env, thread: trama_core::ThreadId| {
        env.db.load_transcript(thread).unwrap().turns[0]
            .tool_durations
            .clone()
    };
    let recorded = std::collections::BTreeMap::from([
        ("toolu_1".to_owned(), 20),
        ("toolu_2".to_owned(), 1_250),
    ]);
    assert_eq!(durations(&env, thread.id), recorded);

    let fork = env
        .db
        .fork_thread(thread.id, None, ForkKind::Plain)
        .unwrap();
    assert_eq!(durations(&env, fork.id), recorded);

    env.db.delete_thread(fork.id).unwrap();
    assert_eq!(durations(&env, thread.id), recorded);
    let rows: i64 = rusqlite::Connection::open(env.db_path())
        .unwrap()
        .query_row("SELECT count(*) FROM tool_durations", [], |row| row.get(0))
        .unwrap();
    assert_eq!(rows, 2, "the fork's times left with it");
}
