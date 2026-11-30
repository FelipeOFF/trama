//! The comment the person has not sent yet (#177, L87): each thread keeps one, a new one takes the
//! place of the old, `None` drops it, its texts are kept redacted, and deleting the thread takes
//! it along.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;

use common::env;
use trama_core::{CommentEntry, CommentGroup, MessageId, Redactions};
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
fn each_thread_keeps_its_last_unsent_comment_until_it_is_dropped() {
    let mut env = env();
    let first = env.thread();
    let second = env.thread();
    assert_eq!(env.db.comment_draft(first.id).unwrap(), None);

    env.db
        .set_comment_draft(first.id, Some(&draft("Why?")))
        .unwrap();
    let kept = draft("Why one token?");
    env.db.set_comment_draft(first.id, Some(&kept)).unwrap();

    assert_eq!(env.db.comment_draft(first.id).unwrap(), Some(kept));
    assert_eq!(env.db.comment_draft(second.id).unwrap(), None);
    env.db.set_comment_draft(first.id, None).unwrap();
    assert_eq!(env.db.comment_draft(first.id).unwrap(), None);
}

#[test]
fn the_unsent_comment_is_kept_redacted_and_goes_with_the_thread() {
    let mut env = env();
    let thread = env.thread();
    let redactions = Redactions::new();
    redactions.add_vault("ACME", "acme_123456");
    env.db.redact_with(redactions);

    env.db
        .set_comment_draft(thread.id, Some(&draft("Token acme_123456?")))
        .unwrap();

    let kept = env.db.comment_draft(thread.id).unwrap().unwrap();
    assert!(!kept.comments[0].text.contains("acme_123456"), "{kept:?}");
    assert!(kept.comments[0].text.contains("[redacted:"), "{kept:?}");
    env.db.delete_thread(thread.id).unwrap();
    assert!(matches!(
        env.db.comment_draft(thread.id),
        Err(DbError::NotFound { .. })
    ));
}
