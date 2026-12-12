//! The threads brought from another app (#192): a thread keeps its id there and each segment a
//! stable key, so importing again changes nothing and a thread that grew there receives only the
//! new segments.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;

use common::{env, model, text};
use trama_core::external::{ExternalBlock, Notice, NoticeSeverity};
use trama_core::{
    CheckoutId, CommentEntry, CommentGroup, Comments, ContentBlock, ImageBlock, MessageId,
    ModelRef, Role, StopReason, TagColor, ThreadMetadata, Timestamp, TurnState,
};
use trama_db::{
    ACP_SESSION_NOTICE_KEY, DbError, ForkKind, ImportOutcome, Imported, ImportedAddition,
    ImportedSegment, ImportedThread, ImportedTurn,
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
        additions: Vec::new(),
        read_only: None,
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

fn acp_notice(title: String, description: String) -> Vec<ContentBlock> {
    vec![ContentBlock::External(ExternalBlock::Notice(Notice {
        severity: NoticeSeverity::Warning,
        title,
        description: Some(description),
    }))]
}

#[test]
fn upgrading_unlocks_only_delta_threads_of_newly_known_agents() {
    let mut env = env();
    let cases = [
        ("delta", "codex-acp", Some("Codex"), true),
        ("delta", "gemini", Some("Gemini CLI"), true),
        ("delta", "antigravity-acp", Some("Google Antigravity"), true),
        ("delta", "kimi-code", Some("Kimi Code"), true),
        ("delta", "gemini-acp", None, true),
        ("other", "codex-acp", None, true),
        ("delta", "codex-acp", None, false),
    ];
    let fixtures: Vec<_> = cases
        .into_iter()
        .enumerate()
        .map(|(index, (source, provider, name, blocked))| {
            let reason = format!(
                "It ran on {provider} in Delta, and Trama has no equivalent agent, so it can't be continued here."
            );
            let mut notice = segment(ACP_SESSION_NOTICE_KEY, Role::Assistant, "", 10);
            notice.content = if blocked {
                acp_notice("This thread is read-only".to_owned(), reason.clone())
            } else {
                acp_notice("Existing session notice".to_owned(), "Keep this warning.".to_owned())
            };
            let mut imported = delta_thread(&env, &index.to_string(), vec![first_turn(), turn(vec![notice], 10)]);
            imported.source = source.to_owned();
            imported.read_only = blocked.then_some(reason);
            for turn in &mut imported.turns {
                turn.model = ModelRef::new(provider, "original-model");
            }
            let id = env.db.import_thread(&imported).unwrap().thread();
            let before = env.db.load_transcript(id).unwrap();
            assert_eq!(env.db.imported_read_only(id).unwrap(), imported.read_only);
            (imported, id, before, provider, name)
        })
        .collect();

    // 0068 changes data only, so the fixture already has the shape of a v67 database.
    rusqlite::Connection::open(env.db_path())
        .unwrap()
        .execute_batch(
            "ALTER TABLE request_usage DROP COLUMN metered_api;
             DELETE FROM schema_migrations WHERE version >= 68; PRAGMA user_version = 67;",
        )
        .unwrap();
    env.reopen();

    for (mut imported, id, mut expected, provider, name) in fixtures {
        if let Some(name) = name {
            let notice = acp_notice(
                format!("{name} hasn't seen this conversation"),
                format!(
                    "This thread was imported from Delta. Your next message starts a new {name} session with the conversation so far."
                ),
            );
            imported.read_only = None;
            imported.turns[1].segments[0].content.clone_from(&notice);
            expected.turns[1].messages[0].content = notice;
        }
        assert_eq!(env.db.imported_read_only(id).unwrap(), imported.read_only);
        assert_eq!(env.db.load_transcript(id).unwrap(), expected);
        let context = env.db.thread_model_context(id).unwrap();
        assert_eq!(context.imported_acp_provider.as_deref(), Some(provider));
        assert_eq!(
            env.db.import_thread(&imported).unwrap(),
            ImportOutcome::Unchanged(id)
        );
    }
}

#[test]
fn upgrading_to_grok_build_unlocks_its_delta_threads_and_turns_on_its_switch_once() {
    let mut env = env();
    let reason = "It ran on grok-build in Delta, and Trama has no equivalent agent, so it can't be continued here.";
    let blocked = |env: &common::Env, key: &str, provider: &str| {
        let notice = segment(ACP_SESSION_NOTICE_KEY, Role::Assistant, "", 10);
        let mut imported = delta_thread(env, key, vec![first_turn(), turn(vec![notice], 10)]);
        imported.turns[1].segments[0].content =
            acp_notice("This thread is read-only".to_owned(), reason.to_owned());
        imported.read_only = Some(reason.to_owned());
        for turn in &mut imported.turns {
            turn.model = ModelRef::new(provider, "original-model");
        }
        imported
    };
    let grok = blocked(&env, "grok", "grok-build");
    let grok_id = env.db.import_thread(&grok).unwrap().thread();
    let mut grok_expected = env.db.load_transcript(grok_id).unwrap();
    let other = blocked(&env, "other", "grok-cli");
    let other_id = env.db.import_thread(&other).unwrap().thread();
    let other_expected = env.db.load_transcript(other_id).unwrap();
    // A v68 database where the first change of the switches already ran.
    env.db
        .finish_settings_migration(trama_db::ENABLE_AGENTS_WITH_THREADS)
        .unwrap();
    env.db
        .finish_settings_migration(trama_db::ENABLE_GROK_BUILD_WITH_THREADS)
        .unwrap();
    rusqlite::Connection::open(env.db_path())
        .unwrap()
        .execute_batch(
            "ALTER TABLE request_usage DROP COLUMN metered_api;
             DELETE FROM schema_migrations WHERE version >= 69; PRAGMA user_version = 68;",
        )
        .unwrap();
    env.reopen();

    let notice = acp_notice(
        "Grok Build hasn't seen this conversation".to_owned(),
        "This thread was imported from Delta. Your next message starts a new Grok Build session with the conversation so far.".to_owned(),
    );
    grok_expected.turns[1].messages[0]
        .content
        .clone_from(&notice);
    assert_eq!(env.db.imported_read_only(grok_id).unwrap(), None);
    assert_eq!(env.db.load_transcript(grok_id).unwrap(), grok_expected);
    assert_eq!(
        env.db.imported_read_only(other_id).unwrap(),
        Some(reason.to_owned())
    );
    assert_eq!(env.db.load_transcript(other_id).unwrap(), other_expected);
    assert!(
        env.db
            .settings_migration_pending(trama_db::ENABLE_GROK_BUILD_WITH_THREADS)
            .unwrap()
    );
    assert!(
        !env.db
            .settings_migration_pending(trama_db::ENABLE_AGENTS_WITH_THREADS)
            .unwrap(),
        "the first change does not come back"
    );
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
            images: 0,
            comments: 0,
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
            segments: 0,
            images: 0,
            comments: 0,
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
fn a_read_only_thread_keeps_why_and_a_later_import_keeps_it() {
    let mut env = env();
    let mut thread = delta_thread(&env, "th-gemini", vec![first_turn()]);
    thread.read_only = Some("no equivalent agent".to_owned());
    let writable = delta_thread(&env, "th-root", vec![first_turn()]);

    let first = env.db.import_thread(&thread).unwrap();
    let other = env.db.import_thread(&writable).unwrap();
    thread.read_only = None;
    let again = env.db.import_thread(&thread).unwrap();

    assert_eq!(again, ImportOutcome::Unchanged(first.thread()));
    assert_eq!(
        env.db
            .imported_read_only(first.thread())
            .unwrap()
            .as_deref(),
        Some("no equivalent agent")
    );
    assert_eq!(env.db.imported_read_only(other.thread()).unwrap(), None);
    let fork = env
        .db
        .fork_thread(first.thread(), None, ForkKind::Plain)
        .unwrap();
    assert_eq!(env.db.imported_read_only(fork.id).unwrap(), None);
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

fn image(asset: &str) -> ImageBlock {
    ImageBlock {
        asset: asset.to_owned(),
        media_type: "image/png".to_owned(),
        data: None,
    }
}

/// The turn of the person with a reference to an image in the middle of the text.
fn turn_with_image() -> ImportedTurn {
    turn(
        vec![
            segment("u1", Role::User, "Veja ![tela](delta-img://1) e diga", 0),
            segment("a1", Role::Assistant, "A tela mostra um erro.", 1),
        ],
        0,
    )
}

fn additions() -> Vec<ImportedAddition> {
    vec![
        ImportedAddition::Image {
            key: "u1#image:delta-img://1".to_owned(),
            segment: "u1".to_owned(),
            reference: "![tela](delta-img://1)".to_owned(),
            image: image("aa.png"),
        },
        ImportedAddition::Image {
            key: "u1#image:delta-img://2".to_owned(),
            segment: "u1".to_owned(),
            reference: "![](delta-img://2)".to_owned(),
            image: image("bb.png"),
        },
        ImportedAddition::Comments {
            key: "comment:c1".to_owned(),
            segment: "u1".to_owned(),
            target: "a1".to_owned(),
            target_role: Role::Assistant,
            group: CommentGroup {
                id: None,
                message: MessageId::new(),
                offset: 2,
                before: "A ".to_owned(),
                quote: "tela".to_owned(),
                after: " mostra um erro.".to_owned(),
                comments: vec![
                    CommentEntry::new("Pessoa", "qual tela?").at(at(5)),
                    CommentEntry::new("agent", "a de login").at(at(6)),
                ],
                file: None,
            },
            comments: 2,
        },
        ImportedAddition::Image {
            key: "x9#image:delta-img://3".to_owned(),
            segment: "x9".to_owned(),
            reference: String::new(),
            image: image("cc.png"),
        },
    ]
}

#[test]
fn the_images_and_the_comments_join_the_messages_of_their_segments() {
    let mut env = env();
    let mut thread = delta_thread(&env, "th-root", vec![turn_with_image()]);
    thread.additions = additions();

    let outcome = env.db.import_thread(&thread).unwrap();

    let ImportOutcome::Created(imported) = outcome else {
        panic!("{outcome:?}");
    };
    assert_eq!((imported.images, imported.comments), (2, 2));
    let transcript = env.db.load_transcript(imported.thread).unwrap();
    let messages = &transcript.turns[0].messages;
    let answer = messages[1].id;
    let ContentBlock::Comments(comments) = &messages[0].content[4] else {
        panic!("{:?}", messages[0].content);
    };
    assert_eq!(comments.groups.len(), 1);
    let group = &comments.groups[0];
    assert_eq!(group.message, answer);
    assert_eq!(group.quote, "tela");
    assert_eq!(group.comments[0].created_at, Some(at(5)));
    assert_eq!(
        messages[0].content[..4],
        [
            ContentBlock::Text {
                text: "Veja ".to_owned()
            },
            ContentBlock::Image(image("aa.png")),
            ContentBlock::Text {
                text: " e diga".to_owned()
            },
            ContentBlock::Image(image("bb.png")),
        ]
    );

    let again = env.db.import_thread(&thread).unwrap();

    assert_eq!(again, ImportOutcome::Unchanged(imported.thread));
}

#[test]
fn a_thread_imported_before_receives_only_its_images_and_comments() {
    let mut env = env();
    let mut thread = delta_thread(&env, "th-root", vec![turn_with_image()]);
    let first = env.db.import_thread(&thread).unwrap();
    thread.additions = additions();

    let outcome = env.db.import_thread(&thread).unwrap();

    assert_eq!(
        outcome,
        ImportOutcome::Updated(Imported {
            thread: first.thread(),
            turns: 0,
            segments: 0,
            images: 2,
            comments: 2,
        })
    );
    let transcript = env.db.load_transcript(first.thread()).unwrap();
    assert_eq!(transcript.turns.len(), 1);
    let messages = &transcript.turns[0].messages;
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[0].content.len(), 5);
    assert_eq!(
        env.db.import_thread(&thread).unwrap(),
        ImportOutcome::Unchanged(first.thread())
    );
}

#[test]
fn a_second_group_joins_the_comments_of_the_message_and_falls_back_to_the_first_target() {
    let mut env = env();
    let mut thread = delta_thread(&env, "th-root", vec![turn_with_image()]);
    let mut additions = additions();
    let ImportedAddition::Comments { group, .. } = additions[2].clone() else {
        unreachable!();
    };
    let mut other = group.clone();
    other.quote = "um texto que não está na resposta".to_owned();
    additions.push(ImportedAddition::Comments {
        key: "comment:c2".to_owned(),
        segment: "u1".to_owned(),
        target: "u1".to_owned(),
        target_role: Role::User,
        group: other,
        comments: 1,
    });
    additions.push(ImportedAddition::Comments {
        key: "comment:c3".to_owned(),
        segment: "u1".to_owned(),
        target: "x9".to_owned(),
        target_role: Role::Assistant,
        group,
        comments: 1,
    });
    thread.additions = additions;

    let outcome = env.db.import_thread(&thread).unwrap();

    let ImportOutcome::Created(imported) = outcome else {
        panic!("{outcome:?}");
    };
    assert_eq!(imported.comments, 3);
    let transcript = env.db.load_transcript(imported.thread).unwrap();
    let person = &transcript.turns[0].messages[0];
    let Some(ContentBlock::Comments(Comments { groups })) = person.content.last() else {
        panic!("{:?}", person.content);
    };
    assert_eq!(groups.len(), 2);
    assert_eq!(groups[1].message, person.id);
}

#[test]
fn a_comment_targets_the_occurrence_in_the_later_suffix_of_a_segment() {
    use trama_core::external::{self, ExternalContent, ExternalEvent, MessageKind};

    let mut env = env();
    let prose = |text: &str| {
        let mut segment = segment("a1", Role::Assistant, "", 1);
        external::apply(
            &mut segment.content,
            ExternalEvent::Message {
                kind: MessageKind::Agent,
                message_id: "a1".to_owned(),
                content: vec![ExternalContent::Text {
                    text: text.to_owned(),
                }],
            },
        );
        segment
    };
    let mut thread = delta_thread(
        &env,
        "th-root",
        vec![turn(
            vec![segment("u1", Role::User, "Veja", 0), prose("OK")],
            0,
        )],
    );
    let id = env.db.import_thread(&thread).unwrap().thread();
    thread.turns[0].segments[1] = prose("OK e OK");
    thread
        .turns
        .push(turn(vec![segment("u2", Role::User, "Obrigado", 12)], 12));
    thread.additions.push(ImportedAddition::Comments {
        key: "comment:c1".to_owned(),
        segment: "u2".to_owned(),
        target: "a1".to_owned(),
        target_role: Role::Assistant,
        group: CommentGroup {
            id: None,
            message: MessageId::new(),
            offset: "OK e ".len(),
            before: "OK e ".to_owned(),
            quote: "OK".to_owned(),
            after: String::new(),
            comments: vec![CommentEntry::new("Pessoa", "Qual OK?")],
            file: None,
        },
        comments: 1,
    });

    env.db.import_thread(&thread).unwrap();

    let transcript = env.db.load_transcript(id).unwrap();
    let target = &transcript.turns[0].messages[2];
    let Some(ContentBlock::Comments(comments)) = transcript.turns[1].messages[0].content.last()
    else {
        panic!("entrega sem comentários");
    };
    assert_eq!(comments.groups[0].message, target.id);
    assert_eq!(comments.groups[0].offset, " e ".len());
}

/// Imports a thread with one turn of one person's message and returns its id in the Trama.
fn imported(env: &mut common::Env, id: &str) -> trama_core::ThreadId {
    let turns = vec![turn(
        vec![segment(&format!("{id}-u"), Role::User, "Oi", 0)],
        0,
    )];
    let thread = delta_thread(env, id, turns);
    env.db.import_thread(&thread).unwrap().thread()
}

#[test]
fn an_imported_child_hangs_below_its_parent_once_as_a_subagent_or_a_fork() {
    use trama_db::{ImportedLink, LinkOutcome, LinkRefusal};
    let mut env = env();
    let parent = imported(&mut env, "th-mae");
    let child = imported(&mut env, "th-filha");
    let fork = imported(&mut env, "th-fork");
    let subagent = ImportedLink::Subagent {
        profile: "worker".to_owned(),
    };

    let linked = env
        .db
        .link_imported_thread(child, parent, &subagent)
        .unwrap();
    let forked = env
        .db
        .link_imported_thread(fork, parent, &ImportedLink::Fork)
        .unwrap();

    assert_eq!((linked, forked), (LinkOutcome::Linked, LinkOutcome::Linked));
    let native = env.db.native_child(child).unwrap().unwrap();
    assert_eq!(
        (native.parent, native.profile.as_str(), native.shared),
        (parent, "worker", false)
    );
    assert_eq!(
        env.db.fork_origin(fork).unwrap(),
        Some((parent, ForkKind::Plain))
    );
    assert_eq!(
        env.db
            .link_imported_thread(child, parent, &subagent)
            .unwrap(),
        LinkOutcome::Unchanged
    );
    assert_eq!(
        env.db
            .link_imported_thread(fork, parent, &ImportedLink::Fork)
            .unwrap(),
        LinkOutcome::Unchanged
    );
    assert_eq!(
        env.db
            .link_imported_thread(child, parent, &ImportedLink::Fork)
            .unwrap(),
        LinkOutcome::Refused(LinkRefusal::OtherParent),
        "a subagent does not also become a fork"
    );
    assert_eq!(
        env.db.link_imported_thread(child, fork, &subagent).unwrap(),
        LinkOutcome::Refused(LinkRefusal::OtherParent)
    );
    assert_eq!(
        env.db
            .link_imported_thread(parent, parent, &subagent)
            .unwrap(),
        LinkOutcome::Refused(LinkRefusal::Cycle)
    );
    assert_eq!(
        env.db
            .link_imported_thread(parent, child, &ImportedLink::Fork)
            .unwrap(),
        LinkOutcome::Refused(LinkRefusal::Cycle),
        "the parent cannot hang below its own child"
    );
    let subagents = env.db.native_subagents(parent).unwrap();
    assert_eq!(subagents.len(), 1);
    assert_eq!(subagents[0].thread, child);
    assert!(!subagents[0].queued);
}

#[test]
fn a_new_segment_before_the_known_ones_of_a_turn_goes_before_its_messages() {
    let mut env = env();
    let answer = || {
        vec![
            segment("a1", Role::Assistant, "Resposta", 1),
            segment("a2", Role::Assistant, "Mais", 2),
        ]
    };
    let first = env
        .db
        .import_thread(&delta_thread(&env, "th-root", vec![turn(answer(), 0)]))
        .unwrap();
    let mut segments = vec![segment("r1", Role::User, "Relatório", 0)];
    segments.extend(answer());
    segments.push(segment("a3", Role::Assistant, "Fim", 3));

    let outcome = env
        .db
        .import_thread(&delta_thread(&env, "th-root", vec![turn(segments, 0)]))
        .unwrap();

    assert!(matches!(outcome, ImportOutcome::Updated(_)), "{outcome:?}");
    let transcript = env.db.load_transcript(first.thread()).unwrap();
    assert_eq!(transcript.turns.len(), 1);
    let messages: Vec<(u32, Role, Vec<ContentBlock>)> = transcript.turns[0]
        .messages
        .iter()
        .map(|message| (message.seq, message.role, message.content.clone()))
        .collect();
    assert_eq!(
        messages,
        [
            (0, Role::User, text("Relatório")),
            (1, Role::Assistant, text("Resposta")),
            (2, Role::Assistant, text("Mais")),
            (3, Role::Assistant, text("Fim")),
        ]
    );
}

#[test]
fn a_tool_call_addition_rewrites_the_card_once() {
    use trama_core::external::{ExternalBlock, ExternalToolCall};
    let mut env = env();
    let card = |output: &str| {
        let mut call = ExternalToolCall::new("call-1");
        call.name = Some("spawn_subagent".to_owned());
        call.raw_output = Some(serde_json::Value::String(output.to_owned()));
        vec![ContentBlock::External(ExternalBlock::ToolCall(call))]
    };
    let tool = ImportedSegment {
        content: card("delta"),
        ..segment("t1", Role::Assistant, "", 1)
    };
    let addition = |id: &str| ImportedAddition::ToolCall {
        key: format!("t1#{id}"),
        segment: "t1".to_owned(),
        tool_call_id: id.to_owned(),
        name: Some("spawn_subthread".to_owned()),
        raw_output: serde_json::Value::String("trama".to_owned()),
    };
    let mut thread = delta_thread(
        &env,
        "th-root",
        vec![turn(vec![segment("u1", Role::User, "Oi", 0), tool], 0)],
    );
    thread.additions = vec![addition("call-1"), addition("call-9")];

    let first = env.db.import_thread(&thread).unwrap();
    let again = env.db.import_thread(&thread).unwrap();

    assert_eq!(again, ImportOutcome::Unchanged(first.thread()));
    let transcript = env.db.load_transcript(first.thread()).unwrap();
    let mut rewritten = card("trama");
    if let ContentBlock::External(ExternalBlock::ToolCall(call)) = &mut rewritten[0] {
        call.name = Some("spawn_subthread".to_owned());
    }
    assert_eq!(transcript.turns[0].messages[1].content, rewritten);
}

#[test]
fn a_spawn_card_rewrite_redacts_the_error_before_storing_it() {
    use serde_json::{Value, json};
    use trama_core::Redactions;
    use trama_core::external::{ExternalBlock, ExternalEvent, ToolCallPatch, apply};

    let mut env = env();
    let secret = "hidden\"tool-secret";
    let redactions = Redactions::new();
    redactions.add_vault("ACME", secret);
    env.db.redact_with(redactions);
    let mut tool = segment("tool-1", Role::Assistant, "", 1);
    apply(
        &mut tool.content,
        ExternalEvent::ToolCall(ToolCallPatch::new("spawn")),
    );
    let mut imported = delta_thread(&env, "th-spawn", vec![turn(vec![tool], 0)]);
    imported.additions.push(ImportedAddition::ToolCall {
        key: "tool-1#subthread".to_owned(),
        segment: "tool-1".to_owned(),
        tool_call_id: "spawn".to_owned(),
        name: Some("spawn_subthread".to_owned()),
        raw_output: Value::String(json!({"status":"start_failed", "error": secret}).to_string()),
    });

    let id = env.db.import_thread(&imported).unwrap().thread();

    let transcript = env.db.load_transcript(id).unwrap();
    let ContentBlock::External(ExternalBlock::ToolCall(card)) =
        &transcript.turns[0].messages[0].content[0]
    else {
        panic!("expected the spawn card");
    };
    let output: Value =
        serde_json::from_str(card.raw_output.as_ref().unwrap().as_str().unwrap()).unwrap();
    assert_eq!(output["status"], "start_failed");
    assert_ne!(output["error"], secret);
}

#[test]
fn a_cancelled_imported_subagent_stays_stopped_after_the_acp_notice() {
    let mut env = env();
    let parent = imported(&mut env, "th-parent");
    let mut stopped = turn(vec![segment("child-u", Role::User, "Oi", 1)], 1);
    stopped.state = TurnState::Cancelled;
    let notice = turn(
        vec![segment(
            trama_db::ACP_SESSION_NOTICE_KEY,
            Role::Assistant,
            "New session",
            2,
        )],
        2,
    );
    let thread = delta_thread(&env, "th-child", vec![stopped, notice]);
    let child = env.db.import_thread(&thread).unwrap().thread();
    env.db
        .link_imported_thread(
            child,
            parent,
            &trama_db::ImportedLink::Subagent {
                profile: "worker".to_owned(),
            },
        )
        .unwrap();

    let subagents = env.db.native_subagents(parent).unwrap();

    assert_eq!(subagents[0].thread, child);
    assert!(subagents[0].stopped);
    assert!(!subagents[0].queued);
}

#[test]
fn an_existing_acp_child_is_not_reported_as_a_plain_fork() {
    let mut env = env();
    let parent = imported(&mut env, "th-parent");
    let version = env.db.thread(parent).unwrap().mutation_version;
    let child = env
        .db
        .child_thread(
            parent,
            &trama_core::external::SessionId::new("external-child"),
            version,
        )
        .unwrap();

    let outcome = env
        .db
        .link_imported_thread(child.id, parent, &trama_db::ImportedLink::Fork)
        .unwrap();

    assert_eq!(
        outcome,
        trama_db::LinkOutcome::Refused(trama_db::LinkRefusal::OtherParent)
    );
    assert!(env.db.fork_origin(child.id).unwrap().is_none());
}
