//! As skills invocadas em cada thread (I13 do grill do M4b): o turno aberto grava cada invocação,
//! a thread as lê na ordem, e a contagem por nome, somada em todas as threads, é o que a listagem
//! das skills usa para cortar as descrições (I53).

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

mod common;

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use common::{START, env};
use trama_core::{StopReason, ThreadId, TurnState};
use trama_db::{DbError, SkillInvocation};

#[test]
fn the_open_turn_records_each_invocation_and_the_thread_reads_them_in_order() {
    let mut env = env();
    let (thread, turn) = env.streaming();
    let pdf = Path::new("/casa/ana/.agents/skills/pdf/SKILL.md");
    let doc = Path::new("/projeto/.trama/skills/doc/SKILL.md");
    let before = env.version(&thread);

    let first = env
        .db
        .record_skill_invocation(turn.id, "pdf", pdf, env.version(&thread))
        .unwrap();
    env.db
        .record_skill_invocation(turn.id, "doc", doc, env.version(&thread))
        .unwrap();
    env.db
        .record_skill_invocation(turn.id, "pdf", pdf, env.version(&thread))
        .unwrap();
    env.reopen();

    let invocation = |name: &str, path: &Path| SkillInvocation {
        thread_id: thread.id,
        turn_id: turn.id,
        name: name.to_owned(),
        path: path.to_path_buf(),
        invoked_at: START,
    };
    assert_eq!(first, invocation("pdf", pdf));
    assert_eq!(
        env.db.skill_invocations(thread.id).unwrap(),
        [
            invocation("pdf", pdf),
            invocation("doc", doc),
            invocation("pdf", pdf)
        ]
    );
    assert_eq!(env.version(&thread), before.next().next().next());
}

#[test]
fn the_counts_add_up_the_invocations_of_every_thread_by_name() {
    let mut env = env();
    let (one, first) = env.streaming();
    let (other, second) = env.streaming();
    let file = PathBuf::from("/skills/pdf/SKILL.md");
    for (thread, turn, name) in [
        (&one, &first, "pdf"),
        (&other, &second, "pdf"),
        (&other, &second, "doc"),
    ] {
        env.db
            .record_skill_invocation(turn.id, name, &file, env.version(thread))
            .unwrap();
    }

    assert_eq!(
        env.db.skill_invocation_counts().unwrap(),
        HashMap::from([("pdf".to_owned(), 2), ("doc".to_owned(), 1)])
    );
    assert_eq!(env.db.skill_invocations(one.id).unwrap().len(), 1);
}

#[test]
fn a_thread_without_invocations_has_none_and_nothing_is_counted() {
    let mut env = env();
    let thread = env.thread();

    assert_eq!(env.db.skill_invocations(thread.id).unwrap(), []);
    assert_eq!(env.db.skill_invocation_counts().unwrap(), HashMap::new());
}

#[test]
fn a_closed_turn_or_a_stale_version_records_nothing() {
    let mut env = env();
    let (thread, turn) = env.streaming();
    let file = Path::new("/skills/pdf/SKILL.md");
    let stale = env.version(&thread);
    env.db
        .record_skill_invocation(turn.id, "pdf", file, stale)
        .unwrap();

    let conflict = env.db.record_skill_invocation(turn.id, "pdf", file, stale);
    env.db
        .advance_turn(
            turn.id,
            TurnState::Completed {
                stop: StopReason::EndTurn,
            },
            None,
            env.version(&thread),
        )
        .unwrap();
    let closed = env
        .db
        .record_skill_invocation(turn.id, "pdf", file, env.version(&thread));

    assert!(
        matches!(conflict, Err(DbError::Conflict { .. })),
        "{conflict:?}"
    );
    assert!(
        matches!(closed, Err(DbError::TurnClosed { .. })),
        "{closed:?}"
    );
    assert_eq!(env.db.skill_invocations(thread.id).unwrap().len(), 1);
}

#[test]
fn a_thread_that_does_not_exist_has_no_invocations() {
    let env = env();

    let missing = env.db.skill_invocations(ThreadId::new());

    assert!(
        matches!(missing, Err(DbError::NotFound { .. })),
        "{missing:?}"
    );
}

#[test]
fn upgrading_from_version_seventeen_keeps_the_threads_and_starts_without_invocations() {
    let mut env = env();
    let (thread, turn) = env.streaming();
    let before = env.db.load_transcript(thread.id).unwrap();
    let conn = rusqlite::Connection::open(env.db_path()).unwrap();
    conn.execute_batch(
        "DROP TABLE skill_invocations;
         DELETE FROM schema_migrations WHERE version > 17;
         PRAGMA user_version = 17;",
    )
    .unwrap();

    env.reopen();

    assert_eq!(
        env.db.info().unwrap().schema_version,
        trama_db::SCHEMA_VERSION
    );
    assert_eq!(env.db.load_transcript(thread.id).unwrap(), before);
    assert_eq!(env.db.skill_invocations(thread.id).unwrap(), []);
    env.db
        .record_skill_invocation(
            turn.id,
            "pdf",
            Path::new("/skills/pdf/SKILL.md"),
            env.version(&thread),
        )
        .unwrap();
    assert_eq!(
        env.db.skill_invocation_counts().unwrap(),
        HashMap::from([("pdf".to_owned(), 1)])
    );
}
