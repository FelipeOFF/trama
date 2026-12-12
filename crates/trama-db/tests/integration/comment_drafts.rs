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
use trama_db::{Db, DbError, PendingDelivery, SendNow, SendNowRequest};

fn draft(text: &str) -> CommentGroup {
    CommentGroup {
        id: None,
        message: MessageId::new(),
        offset: 4,
        before: "The ".to_owned(),
        quote: "parser".to_owned(),
        after: " reads".to_owned(),
        comments: vec![CommentEntry::new("Felipe", text)],
        file: None,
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
fn independent_views_keep_both_comments_and_a_stale_removal_keeps_the_newer_edit() {
    use std::sync::{Arc, Barrier};

    let mut env = env();
    let thread = env.thread().id;
    let path = env.db_path();
    let clock = &env.clock;
    let first = draft("First?");
    let second = draft("Second?");
    let barrier = Barrier::new(2);
    std::thread::scope(|tasks| {
        for group in [&first, &second] {
            let (path, barrier) = (&path, &barrier);
            tasks.spawn(move || {
                let mut db = trama_db::Db::open(path, Arc::clone(clock)).unwrap();
                assert!(db.pending_comments(thread).unwrap().is_empty());
                barrier.wait();
                db.update_pending_comments(thread, &[], std::slice::from_ref(group))
                    .unwrap();
            });
        }
    });
    let mut edit = first.clone();
    edit.comments[0].text = "Edited first?".to_owned();
    env.db
        .update_pending_comments(
            thread,
            std::slice::from_ref(&first),
            std::slice::from_ref(&edit),
        )
        .unwrap();
    env.db
        .update_pending_comments(thread, &[first], &[])
        .unwrap();
    let kept = env.db.pending_comments(thread).unwrap();
    assert_eq!(kept.len(), 2);
    assert!(kept.contains(&edit));
    assert!(kept.contains(&second));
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
fn an_unsent_comment_on_a_file_keeps_its_excerpt_redacted() {
    let mut env = env();
    let thread = env.thread().id;
    let redactions = Redactions::new();
    redactions.add_vault("ACME", "acme_123456");
    env.db.redact_with(redactions);
    let text = "let key = \"acme_123456\";\n";
    let start = text.find("123456").unwrap();
    let (excerpt, quote) =
        trama_core::FileExcerpt::of_file("/work", "src/keys.rs", text, start..start + 6);
    let group = CommentGroup {
        quote,
        file: Some(excerpt),
        ..draft("Why here?")
    };
    assert!(
        group.file.as_ref().unwrap().lines[0]
            .text
            .contains("acme_123456")
    );

    env.db.set_pending_comments(thread, &[group]).unwrap();

    let kept = env.db.pending_comments(thread).unwrap();
    let excerpt = kept[0].file.as_ref().unwrap();
    assert_eq!(excerpt.path, "src/keys.rs");
    assert_eq!(excerpt.start, trama_core::TextPoint::new(1, 17));
    assert_eq!(kept[0].quote, "[redacted:ACME]");
    assert!(excerpt.lines[0].text.contains("[redacted:"), "{kept:?}");
    assert!(!excerpt.lines[0].text.contains("acme_123456"), "{kept:?}");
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

#[test]
fn only_one_view_can_deliver_a_snapshot_of_pending_comments() {
    use std::sync::Barrier;

    let mut env = env();
    let thread = env.thread();
    let sending = draft("Send once");
    let other = draft("Still pending");
    env.db
        .set_pending_comments(thread.id, &[sending.clone(), other.clone()])
        .unwrap();
    let peers = [
        Db::open(&env.db_path(), env.clock.clone()).unwrap(),
        Db::open(&env.db_path(), env.clock.clone()).unwrap(),
    ];
    let delivery = PendingDelivery {
        thread: thread.id,
        groups: vec![sending.clone()],
    };
    let barrier = Barrier::new(2);
    let results = std::thread::scope(|tasks| {
        peers
            .map(|mut db| {
                let (delivery, barrier, sending) = (&delivery, &barrier, &sending);
                let thread = thread.id;
                let version = env.db.thread(thread).unwrap().mutation_version;
                tasks.spawn(move || {
                    barrier.wait();
                    db.submit_prompt_with_drafts(
                        thread,
                        commented_prompt(sending),
                        model(),
                        version,
                        None,
                        Some(delivery),
                    )
                })
            })
            .map(|task| task.join().unwrap())
    });
    assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
    assert!(
        results
            .iter()
            .any(|result| matches!(result, Err(DbError::PendingCommentsChanged)))
    );
    let (transcript, queue) = env.db.load_transcript_with_queue(thread.id).unwrap();
    assert_eq!(transcript.turns.len(), 1);
    assert!(queue.is_empty());
    assert_eq!(env.db.pending_comments(thread.id).unwrap(), [other]);
}

#[test]
fn refusing_the_prompt_rolls_back_consumption_of_its_drafts() {
    let mut env = env();
    let thread = env.thread();
    let sending = draft("Keep if refused");
    let delivery = PendingDelivery {
        thread: thread.id,
        groups: vec![sending.clone()],
    };
    env.db
        .set_pending_comments(thread.id, std::slice::from_ref(&sending))
        .unwrap();
    // A stale version fails after the transaction has tried to consume the drafts.
    env.db
        .submit_prompt(
            thread.id,
            common::text("first"),
            model(),
            thread.mutation_version,
        )
        .unwrap();

    let refused = env.db.submit_prompt_with_drafts(
        thread.id,
        commented_prompt(&sending),
        model(),
        thread.mutation_version,
        None,
        Some(&delivery),
    );

    assert!(matches!(refused, Err(DbError::Conflict { .. })));
    assert_eq!(env.db.pending_comments(thread.id).unwrap(), [sending]);
}

#[test]
fn a_send_now_request_takes_its_drafts_once_before_the_handoff() {
    use std::time::Duration;
    use trama_core::{LeaseOwnerId, TurnId};

    let mut env = env();
    let (thread, turn) = env.streaming();
    let owner = LeaseOwnerId::new();
    env.db
        .claim_turn(turn.id, owner, Duration::from_secs(30))
        .unwrap();
    let sending = draft("Send now");
    env.db
        .set_pending_comments(thread.id, std::slice::from_ref(&sending))
        .unwrap();
    let delivery = PendingDelivery {
        thread: thread.id,
        groups: vec![sending.clone()],
    };
    let request = SendNowRequest {
        turn: TurnId::new(),
        owner,
        model: model(),
        content: commented_prompt(&sending),
        environments: None,
        skill: None,
    };
    let version = env.version(&thread);
    assert_eq!(
        env.db
            .request_send_now_with_drafts(
                thread.id,
                &request,
                version,
                None,
                (Some(&delivery), None)
            )
            .unwrap(),
        None
    );
    assert!(env.db.pending_comments(thread.id).unwrap().is_empty());

    let version = env.version(&thread);
    assert_eq!(
        env.db
            .request_send_now_with_drafts(
                thread.id,
                &request,
                version,
                None,
                (Some(&delivery), None)
            )
            .unwrap(),
        None
    );
    close_cancelled(&mut env, &thread, turn.id);
    let version = env.version(&thread);
    let sent = env
        .db
        .request_send_now_with_drafts(thread.id, &request, version, None, (Some(&delivery), None))
        .unwrap();
    assert!(matches!(sent, Some(SendNow::Started(turn)) if turn.id == request.turn));
    let transcript = env.db.load_transcript(thread.id).unwrap();
    assert_eq!(transcript.turns.len(), 2);
    assert_eq!(
        transcript.turns[1].messages[0].content,
        commented_prompt(&sending)
    );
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
    close_cancelled(&mut env, &thread, first.id);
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
