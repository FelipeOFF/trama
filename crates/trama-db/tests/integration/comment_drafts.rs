//! The comments the person has not sent yet (#177, L87; #196): each thread keeps all of them, a
//! new list takes the place of the old, an empty one drops them, their texts are kept redacted,
//! deleting the thread takes them along, and the one comment the #177 kept reads as a list of it.
//! A turn the person interrupted before the agent answered gives its prompt and its comments
//! back.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common::{self, env, model};

use trama_core::{
    CommentEntry, CommentGroup, Comments, ContentBlock, MessageId, Redactions, Role, TurnState,
};
use trama_db::DbError;

fn draft(text: &str) -> CommentGroup {
    CommentGroup {
        id: None,
        message: MessageId::new(),
        offset: 4,
        before: "The ".to_owned(),
        quote: "parser".to_owned(),
        after: " reads".to_owned(),
        comments: vec![CommentEntry::new("Felipe", text)],
    }
}

#[test]
fn each_thread_keeps_its_unsent_comments_until_they_are_dropped() {
    let mut env = env();
    let first = env.thread();
    let second = env.thread();
    assert_eq!(env.db.pending_comments(first.id).unwrap(), []);

    env.db
        .set_pending_comments(first.id, &[draft("Why?")])
        .unwrap();
    let kept = [draft("Why one token?"), draft("And the lexer?")];
    env.db.set_pending_comments(first.id, &kept).unwrap();

    assert_eq!(env.db.pending_comments(first.id).unwrap(), kept);
    assert_eq!(env.db.pending_comments(second.id).unwrap(), []);
    env.db.set_pending_comments(first.id, &[]).unwrap();
    assert_eq!(env.db.pending_comments(first.id).unwrap(), []);
}

#[test]
fn the_unsent_comments_are_kept_redacted_and_go_with_the_thread() {
    let mut env = env();
    let thread = env.thread();
    let redactions = Redactions::new();
    redactions.add_vault("ACME", "acme_123456");
    env.db.redact_with(redactions);

    env.db
        .set_pending_comments(thread.id, &[draft("Token acme_123456?")])
        .unwrap();

    let kept = env.db.pending_comments(thread.id).unwrap().remove(0);
    assert!(!kept.comments[0].text.contains("acme_123456"), "{kept:?}");
    assert!(kept.comments[0].text.contains("[redacted:"), "{kept:?}");
    env.db.delete_thread(thread.id).unwrap();
    assert!(matches!(
        env.db.pending_comments(thread.id),
        Err(DbError::NotFound { .. })
    ));
}

#[test]
fn the_one_comment_the_177_kept_reads_as_a_list_of_it() {
    let mut env = env();
    let thread = env.thread();
    let old = draft("Why one?");
    let conn = rusqlite::Connection::open(env.db_path()).unwrap();
    conn.execute(
        "INSERT INTO comment_drafts (thread_id, draft) VALUES (?1, ?2)",
        rusqlite::params![thread.id.as_bytes(), serde_json::to_string(&old).unwrap()],
    )
    .unwrap();
    drop(conn);
    env.reopen();

    assert_eq!(
        env.db.pending_comments(thread.id).unwrap(),
        std::slice::from_ref(&old)
    );
    let next = draft("And the lexer?");
    env.db
        .set_pending_comments(thread.id, &[old.clone(), next.clone()])
        .unwrap();
    assert_eq!(env.db.pending_comments(thread.id).unwrap(), [old, next]);
}

#[test]
fn a_kept_row_that_does_not_read_is_no_comment() {
    let mut env = env();
    let thread = env.thread();
    let conn = rusqlite::Connection::open(env.db_path()).unwrap();
    conn.execute(
        "INSERT INTO comment_drafts (thread_id, draft) VALUES (?1, 'not json')",
        [thread.id.as_bytes()],
    )
    .unwrap();
    drop(conn);
    env.reopen();

    assert_eq!(env.db.pending_comments(thread.id).unwrap(), []);
}

/// A prompt of the person with her text and one comment.
fn commented_prompt(group: &CommentGroup) -> Vec<ContentBlock> {
    vec![
        ContentBlock::Text {
            text: "And the tests?".to_owned(),
        },
        ContentBlock::Comments(Comments {
            groups: vec![group.clone()],
        }),
    ]
}

/// A thread whose turn, prompted with `content`, the person cancelled while it streamed.
fn cancelled(
    env: &mut common::Env,
    content: Vec<ContentBlock>,
) -> (trama_core::Thread, trama_core::Turn) {
    let thread = env.thread();
    let (turn, _) = env
        .db
        .submit_prompt(thread.id, content, model(), thread.mutation_version)
        .unwrap()
        .turn()
        .unwrap();
    let version = env.version(&thread);
    let turn = env
        .db
        .advance_turn(turn.id, TurnState::Streaming, None, version)
        .unwrap();
    (thread, turn)
}

fn close_cancelled(env: &mut common::Env, thread: &trama_core::Thread, turn: trama_core::TurnId) {
    let version = env.version(thread);
    env.db
        .close_turn(turn, None, TurnState::Cancelled, None, version)
        .unwrap();
}

#[test]
fn a_turn_interrupted_before_the_answer_gives_its_prompt_and_comments_back() {
    let mut env = env();
    let comment = draft("Why one?");
    let (thread, turn) = cancelled(&mut env, commented_prompt(&comment));
    let open = env.db.withdraw_unanswered_turn(thread.id, turn.id).unwrap();
    assert_eq!(open, None, "an open turn stays");
    close_cancelled(&mut env, &thread, turn.id);
    let waiting = draft("Still pending");
    env.db
        .set_pending_comments(thread.id, std::slice::from_ref(&waiting))
        .unwrap();
    let version = env.version(&thread);

    let content = env.db.withdraw_unanswered_turn(thread.id, turn.id).unwrap();

    assert_eq!(content, Some(commented_prompt(&comment)));
    assert!(env.db.load_transcript(thread.id).unwrap().turns.is_empty());
    assert_eq!(
        env.db.pending_comments(thread.id).unwrap(),
        [waiting, comment]
    );
    assert_ne!(env.version(&thread), version);
}

#[test]
fn a_turn_the_agent_answered_stays() {
    let mut env = env();
    let (thread, turn) = cancelled(&mut env, commented_prompt(&draft("Why one?")));
    let version = env.version(&thread);
    env.db
        .append_message(
            turn.id,
            Role::Assistant,
            vec![ContentBlock::Text {
                text: "Partial".to_owned(),
            }],
            version,
        )
        .unwrap();
    close_cancelled(&mut env, &thread, turn.id);

    let content = env.db.withdraw_unanswered_turn(thread.id, turn.id).unwrap();

    assert_eq!(content, None);
    assert_eq!(env.db.load_transcript(thread.id).unwrap().turns.len(), 1);
    assert_eq!(env.db.pending_comments(thread.id).unwrap(), []);
}

#[test]
fn only_the_last_turn_ended_cancelled_is_taken_back() {
    let mut env = env();
    let (thread, first) = cancelled(&mut env, commented_prompt(&draft("Why one?")));
    let version = env.version(&thread);
    env.db
        .close_turn(
            first.id,
            None,
            TurnState::Completed {
                stop: trama_core::StopReason::EndTurn,
            },
            None,
            version,
        )
        .unwrap();
    assert_eq!(
        env.db
            .withdraw_unanswered_turn(thread.id, first.id)
            .unwrap(),
        None,
        "a turn that ended is not cancelled"
    );
    let version = env.version(&thread);
    let (second, _) = env
        .db
        .submit_prompt(thread.id, common::text("segundo"), model(), version)
        .unwrap()
        .turn()
        .unwrap();
    close_cancelled(&mut env, &thread, second.id);

    assert_eq!(
        env.db
            .withdraw_unanswered_turn(thread.id, first.id)
            .unwrap(),
        None,
        "an earlier turn stays"
    );
    assert_eq!(
        env.db
            .withdraw_unanswered_turn(thread.id, second.id)
            .unwrap(),
        Some(common::text("segundo"))
    );
    assert_eq!(env.db.load_transcript(thread.id).unwrap().turns.len(), 1);
}
