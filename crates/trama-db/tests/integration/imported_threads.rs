//! The threads brought from another app (#192): a thread keeps its id there and each segment a
//! stable key, so importing again changes nothing and a thread that grew there receives only the
//! new segments.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;

use common::{env, model, text};
use trama_core::{
    CheckoutId, ContentBlock, ModelRef, Role, StopReason, TagColor, ThreadMetadata, Timestamp,
    TurnState,
};
use trama_db::{
    DbError, ForkKind, ImportOutcome, Imported, ImportedSegment, ImportedThread, ImportedTurn,
};

const fn at(seconds: i64) -> Timestamp {
    Timestamp::from_millis(1_764_000_000_000 + seconds * 1000)
}

fn segment(key: &str, role: Role, words: &str, seconds: i64) -> ImportedSegment {
    ImportedSegment {
        key: key.to_owned(),
        role,
        content: if words.is_empty() {
            Vec::new()
        } else {
            text(words)
        },
        created_at: at(seconds),
    }
}

fn turn(segments: Vec<ImportedSegment>, start: i64) -> ImportedTurn {
    ImportedTurn {
        model: ModelRef::new("custom-kimi", "kimi-for-coding"),
        state: TurnState::Completed {
            stop: StopReason::EndTurn,
        },
        started_at: at(start),
        finished_at: at(start + 9),
        segments,
    }
}

fn delta_thread(env: &common::Env, id: &str, turns: Vec<ImportedTurn>) -> ImportedThread {
    ImportedThread {
        source: "delta".to_owned(),
        source_id: id.to_owned(),
        checkout: env.opened.checkout.id,
        primary: None,
        title: Some("Raiz".to_owned()),
        archived: false,
        created_at: at(0),
        metadata: Some(ThreadMetadata {
            summary: "A pessoa pede um ajuste.".to_owned(),
            keywords: vec!["ajuste".to_owned()],
            intents: vec!["ajustar".to_owned()],
        }),
        tag: Some(("Delta".to_owned(), TagColor::Gray)),
        turns,
    }
}

fn first_turn() -> ImportedTurn {
    turn(
        vec![
            segment("u1", Role::User, "Oi", 0),
            segment("a1", Role::Assistant, "Resposta", 1),
            segment("t1", Role::Assistant, "Thinking", 2),
            segment("x1", Role::Assistant, "", 3),
        ],
        0,
    )
}

#[test]
fn a_new_thread_enters_with_its_turns_metadata_and_tag() {
    let mut env = env();

    let outcome = env
        .db
        .import_thread(&delta_thread(&env, "th-root", vec![first_turn()]))
        .unwrap();

    let ImportOutcome::Created(imported) = outcome else {
        panic!("a thread nova é criada: {outcome:?}");
    };
    assert_eq!((imported.turns, imported.segments), (1, 4));
    let transcript = env.db.load_transcript(imported.thread).unwrap();
    assert_eq!(transcript.thread.title.as_deref(), Some("Raiz"));
    assert_eq!(transcript.thread.created_at, at(0));
    assert_eq!(transcript.thread.last_prompted_at, Some(at(0)));
    assert_eq!(transcript.turns.len(), 1);
    let record = &transcript.turns[0];
    assert_eq!(
        record.turn.model,
        ModelRef::new("custom-kimi", "kimi-for-coding")
    );
    assert_eq!(record.turn.started_at, at(0));
    assert_eq!(record.turn.finished_at, Some(at(9)));
    let messages: Vec<(Role, Vec<ContentBlock>, Timestamp)> = record
        .messages
        .iter()
        .map(|message| (message.role, message.content.clone(), message.created_at))
        .collect();
    assert_eq!(
        messages,
        [
            (Role::User, text("Oi"), at(0)),
            (Role::Assistant, text("Resposta"), at(1)),
            (Role::Assistant, text("Thinking"), at(2)),
        ]
    );
    assert_eq!(
        env.db
            .thread_metadata(imported.thread)
            .unwrap()
            .unwrap()
            .summary,
        "A pessoa pede um ajuste."
    );
    let tags = env.db.tags_for_thread(imported.thread).unwrap();
    assert_eq!(tags.len(), 1);
    assert_eq!(
        (tags[0].name.as_str(), tags[0].color),
        ("Delta", TagColor::Gray)
    );
    assert_eq!(
        env.db.imported_thread("delta", "th-root").unwrap(),
        Some(imported.thread)
    );
    assert!(env.db.last_turn_imported(imported.thread).unwrap());
}

#[test]
fn importing_the_same_thread_again_changes_nothing() {
    let mut env = env();
    let thread = delta_thread(&env, "th-root", vec![first_turn()]);
    let first = env.db.import_thread(&thread).unwrap();
    let before = env.db.load_transcript(first.thread()).unwrap();

    let again = env.db.import_thread(&thread).unwrap();

    assert_eq!(again, ImportOutcome::Unchanged(first.thread()));
    assert_eq!(env.db.load_transcript(first.thread()).unwrap(), before);
}

#[test]
fn a_thread_that_grew_receives_only_the_new_segments() {
    let mut env = env();
    let first = env
        .db
        .import_thread(&delta_thread(&env, "th-root", vec![first_turn()]))
        .unwrap();
    let mut grown = first_turn();
    grown
        .segments
        .push(segment("a2", Role::Assistant, "Mais", 4));
    let second = turn(
        vec![
            segment("u2", Role::User, "De novo", 20),
            segment("a3", Role::Assistant, "Feito", 21),
        ],
        20,
    );
    let mut thread = delta_thread(&env, "th-root", vec![grown, second]);
    thread.title = Some("Outro título".to_owned());
    thread.metadata = Some(ThreadMetadata {
        summary: "Resumo novo.".to_owned(),
        keywords: Vec::new(),
        intents: Vec::new(),
    });

    let outcome = env.db.import_thread(&thread).unwrap();

    assert_eq!(
        outcome,
        ImportOutcome::Updated(Imported {
            thread: first.thread(),
            turns: 1,
            segments: 3,
        })
    );
    let transcript = env.db.load_transcript(first.thread()).unwrap();
    assert_eq!(transcript.thread.title.as_deref(), Some("Raiz"));
    assert_eq!(transcript.thread.last_prompted_at, Some(at(20)));
    assert_eq!(transcript.turns.len(), 2);
    let appended = transcript.turns[0].messages.last().unwrap();
    assert_eq!((appended.seq, appended.content.clone()), (3, text("Mais")));
    let texts: Vec<Vec<ContentBlock>> = transcript.turns[1]
        .messages
        .iter()
        .map(|message| message.content.clone())
        .collect();
    assert_eq!(texts, [text("De novo"), text("Feito")]);
    assert_eq!(
        env.db
            .thread_metadata(first.thread())
            .unwrap()
            .unwrap()
            .summary,
        "Resumo novo."
    );
}

#[test]
fn the_tag_is_made_once_for_every_imported_thread() {
    let mut env = env();
    let tag = env.db.create_tag("delta", TagColor::Blue).unwrap();

    let first = env
        .db
        .import_thread(&delta_thread(&env, "th-1", vec![first_turn()]))
        .unwrap();
    let second = env
        .db
        .import_thread(&delta_thread(&env, "th-2", vec![first_turn()]))
        .unwrap();

    assert_ne!(first.thread(), second.thread());
    assert_eq!(env.db.tags().unwrap(), std::slice::from_ref(&tag));
    for thread in [first.thread(), second.thread()] {
        assert_eq!(
            env.db.tags_for_thread(thread).unwrap(),
            std::slice::from_ref(&tag)
        );
    }
}

#[test]
fn a_turn_the_trama_ran_after_the_import_is_not_imported() {
    let mut env = env();
    let imported = env
        .db
        .import_thread(&delta_thread(&env, "th-root", vec![first_turn()]))
        .unwrap();
    let version = env.db.thread(imported.thread()).unwrap().mutation_version;

    env.db
        .submit_prompt(imported.thread(), text("continua"), model(), version)
        .unwrap();

    assert!(!env.db.last_turn_imported(imported.thread()).unwrap());
}

#[test]
fn duplicate_source_keys_only_write_the_first_segment() {
    let mut env = env();
    let mut first = first_turn();
    first.segments.push(first.segments[1].clone());
    let repeat = turn(vec![first.segments[1].clone()], 20);
    let thread = delta_thread(&env, "duplicate", vec![first, repeat]);

    let ImportOutcome::Created(created) = env.db.import_thread(&thread).unwrap() else {
        panic!("esperava uma thread nova");
    };
    assert_eq!((created.turns, created.segments), (1, 4));
    let stored = env.db.load_transcript(created.thread).unwrap();
    assert_eq!(stored.turns[0].messages.len(), 3);
    assert_eq!(
        env.db.import_thread(&thread).unwrap(),
        ImportOutcome::Unchanged(created.thread)
    );
}

#[test]
fn importing_a_new_turn_while_a_local_turn_is_open_rolls_back() {
    let mut env = env();
    let imported = env
        .db
        .import_thread(&delta_thread(&env, "active", vec![first_turn()]))
        .unwrap();
    let id = imported.thread();
    let version = env.db.thread(id).unwrap().mutation_version;
    env.db
        .submit_prompt(id, text("continua"), model(), version)
        .unwrap();
    let before = env.db.load_transcript(id).unwrap();

    let mut first = first_turn();
    first
        .segments
        .push(segment("a2", Role::Assistant, "mais", 4));
    let second = turn(vec![segment("u2", Role::User, "de novo", 20)], 20);
    let grown = delta_thread(&env, "active", vec![first, second]);
    assert!(matches!(
        env.db.import_thread(&grown),
        Err(DbError::ImportWhileRunning { .. })
    ));
    assert_eq!(env.db.load_transcript(id).unwrap(), before);

    let open = env.db.open_turn(id).unwrap().unwrap();
    env.db
        .advance_turn(
            open.id,
            TurnState::Cancelled,
            None,
            before.thread.mutation_version,
        )
        .unwrap();
    assert!(matches!(
        env.db.import_thread(&grown).unwrap(),
        ImportOutcome::Updated(_)
    ));
}

#[test]
fn completion_alone_updates_an_imported_turn_once() {
    let mut env = env();
    let mut partial = first_turn();
    partial.state = TurnState::Cancelled;
    partial.finished_at = at(3);
    let initial = delta_thread(&env, "completion", vec![partial]);
    let id = env.db.import_thread(&initial).unwrap().thread();
    let finished = delta_thread(&env, "completion", vec![first_turn()]);

    assert_eq!(
        env.db.import_thread(&finished).unwrap(),
        ImportOutcome::Updated(Imported {
            thread: id,
            turns: 0,
            segments: 0
        })
    );
    let stored = env.db.load_transcript(id).unwrap();
    assert_eq!(stored.turns[0].turn.finished_at, Some(at(9)));
    assert_eq!(
        env.db.import_thread(&finished).unwrap(),
        ImportOutcome::Unchanged(id)
    );
    assert_eq!(
        env.db.import_thread(&initial).unwrap(),
        ImportOutcome::Unchanged(id)
    );
    assert_eq!(env.db.load_transcript(id).unwrap(), stored);
}

#[test]
fn an_archived_thread_without_title_metadata_or_tag_enters_as_it_is() {
    let mut env = env();
    let mut thread = delta_thread(&env, "th-fork", vec![first_turn()]);
    thread.title = Some("   ".to_owned());
    thread.archived = true;
    thread.metadata = None;
    thread.tag = None;

    let outcome = env.db.import_thread(&thread).unwrap();

    let stored = env.db.load_transcript(outcome.thread()).unwrap().thread;
    assert_eq!(stored.title, None);
    assert!(stored.archived);
    assert_eq!(env.db.thread_metadata(outcome.thread()).unwrap(), None);
    assert!(env.db.tags_for_thread(outcome.thread()).unwrap().is_empty());
}

#[test]
fn an_open_turn_is_refused_and_nothing_is_written() {
    let mut env = env();
    let mut open = first_turn();
    open.state = TurnState::Streaming;

    let refused = env
        .db
        .import_thread(&delta_thread(&env, "th-root", vec![open]))
        .unwrap_err();

    assert!(
        matches!(refused, DbError::UnknownValue { .. }),
        "{refused:?}"
    );
    assert_eq!(env.db.imported_thread("delta", "th-root").unwrap(), None);
}

#[test]
fn a_deleted_import_can_be_deleted_and_imported_again() {
    let mut env = env();
    let thread = delta_thread(&env, "th-root", vec![first_turn()]);
    let first = env.db.import_thread(&thread).unwrap();

    env.db.delete_thread(first.thread()).unwrap();
    let again = env.db.import_thread(&thread).unwrap();

    assert!(matches!(again, ImportOutcome::Created(_)), "{again:?}");
    assert_ne!(again.thread(), first.thread());
}

#[test]
fn a_fork_of_an_imported_thread_keeps_its_turns_as_imported() {
    let mut env = env();
    let imported = env
        .db
        .import_thread(&delta_thread(&env, "th-root", vec![first_turn()]))
        .unwrap();

    let fork = env
        .db
        .fork_thread(imported.thread(), None, ForkKind::Plain)
        .unwrap();

    assert!(env.db.last_turn_imported(fork.id).unwrap());
    assert_eq!(
        env.db.imported_thread("delta", "th-root").unwrap(),
        Some(imported.thread())
    );
}

#[test]
fn a_missing_checkout_is_refused() {
    let mut env = env();
    let mut thread = delta_thread(&env, "th-root", vec![first_turn()]);
    thread.checkout = CheckoutId::new();

    let refused = env.db.import_thread(&thread).unwrap_err();

    assert!(
        matches!(
            refused,
            DbError::NotFound {
                entity: "checkout",
                ..
            }
        ),
        "{refused:?}"
    );
}
