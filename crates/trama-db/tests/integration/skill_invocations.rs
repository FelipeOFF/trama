//! As skills invocadas em cada thread (I13 do grill do M4b): o turno aberto grava cada invocação,
//! com o bloco `hooks` do frontmatter, a thread as lê na ordem, com os hooks `once` que já saíram,
//! e a contagem por nome, somada em todas as threads, é o que a listagem das skills usa para cortar
//! as descrições (I53).

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use common::{START, env};
use serde_json::json;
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
        .record_skill_invocation(turn.id, "pdf", pdf, None, env.version(&thread))
        .unwrap();
    env.db
        .record_skill_invocation(turn.id, "doc", doc, None, env.version(&thread))
        .unwrap();
    env.db
        .record_skill_invocation(turn.id, "pdf", pdf, None, env.version(&thread))
        .unwrap();
    env.reopen();

    let invocation = |id: i64, name: &str, path: &Path| SkillInvocation {
        id,
        thread_id: thread.id,
        turn_id: turn.id,
        name: name.to_owned(),
        path: path.to_path_buf(),
        hooks: None,
        spent: Vec::new(),
        invoked_at: START,
    };
    assert_eq!(first, invocation(first.id, "pdf", pdf));
    let read = env.db.skill_invocations(thread.id).unwrap();
    let ids: Vec<i64> = read.iter().map(|invocation| invocation.id).collect();
    assert_eq!(
        read,
        [
            invocation(first.id, "pdf", pdf),
            invocation(ids[1], "doc", doc),
            invocation(ids[2], "pdf", pdf)
        ]
    );
    assert!(ids.windows(2).all(|pair| pair[0] < pair[1]), "{ids:?}");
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
            .record_skill_invocation(turn.id, name, &file, None, env.version(thread))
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
        .record_skill_invocation(turn.id, "pdf", file, None, stale)
        .unwrap();

    let conflict = env
        .db
        .record_skill_invocation(turn.id, "pdf", file, None, stale);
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
        .record_skill_invocation(turn.id, "pdf", file, None, env.version(&thread));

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
        "DROP TABLE usage_daily;
         DROP TABLE request_usage;
         DROP TABLE usage_state;
         ALTER TABLE turns DROP COLUMN cache_write_1h_tokens;
         ALTER TABLE turns DROP COLUMN cache_write_5m_tokens;
         DROP TABLE thread_settings;
         DROP TABLE skill_hooks_spent;
         DROP TABLE skill_invocations;
         DROP TABLE tool_environments;
         ALTER TABLE queued_messages DROP COLUMN divergences;
         ALTER TABLE queued_messages DROP COLUMN principal;
         ALTER TABLE queued_messages DROP COLUMN environments;
         DROP TABLE thread_land_results; DROP TABLE thread_forks;
         ALTER TABLE thread_metadata DROP COLUMN title_invalidated_through;
         DROP TABLE no_project_workspaces;
         DROP TABLE thread_attachments; DROP TABLE thread_highlights; DROP TABLE inbox_notifications; DROP TABLE thread_tags; DROP TABLE tags; DROP TABLE thread_marks;
         DROP TABLE thread_reads;
         DROP TABLE thread_state_blocks;
         DROP TABLE external_edit_writes;
         DROP TABLE isolated_checkouts;
         DROP TABLE thread_isolations;
         DROP TABLE external_edit_files;
         DROP TABLE external_edit_roots;
         DROP TABLE external_edit_contents;
         ALTER TABLE threads DROP COLUMN primary_checkout_id;
         DROP INDEX checkouts_member_alias;
         ALTER TABLE checkouts DROP COLUMN member_alias;
         ALTER TABLE workspaces DROP COLUMN kind;
         DROP TABLE turn_checkout_threads;
         DROP TABLE agent_provisional_usage;
         DROP TABLE agent_cost_baselines;
         DROP TABLE agent_turn_costs;
         ALTER TABLE turns DROP COLUMN agent_without_usage;
         DROP TABLE turn_environments;
         DROP TABLE environment_state;
         ALTER TABLE thread_compactions DROP COLUMN without_usage;
         ALTER TABLE turns DROP COLUMN native_report_pending;
         ALTER TABLE turns DROP COLUMN native_stop_by_agent;
         ALTER TABLE queued_messages DROP COLUMN native_report_pending;
         ALTER TABLE turns DROP COLUMN native_start_failed;
         DROP TABLE subagent_queue_parents;
         DROP TABLE subagent_queue;
         ALTER TABLE send_now_requests DROP COLUMN queued_id;
         ALTER TABLE send_now_requests DROP COLUMN prompt_environments;
         ALTER TABLE send_now_requests DROP COLUMN prompt_skill;
         ALTER TABLE queued_messages DROP COLUMN skill_invocation;
         ALTER TABLE queued_messages DROP COLUMN native_edit;
         DROP TABLE imported_segments;
         DROP TABLE imported_threads;
         DROP TABLE subagent_queued_sends;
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
            None,
            env.version(&thread),
        )
        .unwrap();
    assert_eq!(
        env.db.skill_invocation_counts().unwrap(),
        HashMap::from([("pdf".to_owned(), 1)])
    );
}

#[test]
fn an_invocation_keeps_the_hooks_of_the_skill_and_the_once_hooks_that_left() {
    let mut env = env();
    let (thread, turn) = env.streaming();
    let (other, other_turn) = env.streaming();
    let hooks = json!({ "PreToolUse": [{ "matcher": "Bash", "hooks": [
        { "type": "command", "command": "um", "once": true },
        { "type": "command", "command": "dois", "once": true },
    ] }] });
    let file = Path::new("/skills/guarda/SKILL.md");
    let invoked = env
        .db
        .record_skill_invocation(turn.id, "guarda", file, Some(&hooks), env.version(&thread))
        .unwrap();
    let elsewhere = env
        .db
        .record_skill_invocation(
            other_turn.id,
            "guarda",
            file,
            Some(&hooks),
            env.version(&other),
        )
        .unwrap();
    let before = env.version(&thread);

    env.db
        .spend_skill_hook(invoked.id, 1, env.version(&thread))
        .unwrap();
    env.db
        .spend_skill_hook(invoked.id, 1, env.version(&thread))
        .unwrap();
    env.reopen();

    let read = env.db.skill_invocations(thread.id).unwrap();
    assert_eq!(read.len(), 1);
    assert_eq!(read[0].hooks, Some(hooks.clone()));
    assert_eq!(read[0].spent, [1]);
    assert_eq!(env.version(&thread), before.next().next());
    let untouched = env.db.skill_invocations(other.id).unwrap();
    assert_eq!(untouched[0].id, elsewhere.id);
    assert_eq!(untouched[0].spent, Vec::<usize>::new());
}

#[test]
fn spending_needs_an_invocation_that_exists_and_the_current_version() {
    let mut env = env();
    let (thread, turn) = env.streaming();
    let invoked = env
        .db
        .record_skill_invocation(
            turn.id,
            "guarda",
            Path::new("/skills/guarda/SKILL.md"),
            None,
            env.version(&thread),
        )
        .unwrap();
    let stale = env.version(&thread);
    env.db.spend_skill_hook(invoked.id, 0, stale).unwrap();

    let conflict = env.db.spend_skill_hook(invoked.id, 1, stale);
    let missing = env
        .db
        .spend_skill_hook(invoked.id + 1, 0, env.version(&thread));

    assert!(
        matches!(conflict, Err(DbError::Conflict { .. })),
        "{conflict:?}"
    );
    assert!(
        matches!(missing, Err(DbError::NotFound { .. })),
        "{missing:?}"
    );
    assert_eq!(env.db.skill_invocations(thread.id).unwrap()[0].spent, [0]);
}

#[test]
fn hooks_that_are_no_json_are_an_unknown_value() {
    let mut env = env();
    let (thread, turn) = env.streaming();
    env.db
        .record_skill_invocation(
            turn.id,
            "guarda",
            Path::new("/skills/guarda/SKILL.md"),
            None,
            env.version(&thread),
        )
        .unwrap();
    let conn = rusqlite::Connection::open(env.db_path()).unwrap();
    conn.execute("UPDATE skill_invocations SET hooks = '{quebrado'", [])
        .unwrap();

    let read = env.db.skill_invocations(thread.id);

    assert!(
        matches!(
            read,
            Err(DbError::UnknownValue {
                column: "skill_invocations.hooks",
                ..
            })
        ),
        "{read:?}"
    );
}

#[test]
fn upgrading_from_version_eighteen_keeps_the_invocations_without_hooks() {
    let mut env = env();
    let (thread, turn) = env.streaming();
    let file = Path::new("/skills/pdf/SKILL.md");
    env.db
        .record_skill_invocation(turn.id, "pdf", file, None, env.version(&thread))
        .unwrap();
    let conn = rusqlite::Connection::open(env.db_path()).unwrap();
    conn.execute_batch(
        "DROP TABLE usage_daily;
         DROP TABLE request_usage;
         DROP TABLE usage_state;
         ALTER TABLE turns DROP COLUMN cache_write_1h_tokens;
         ALTER TABLE turns DROP COLUMN cache_write_5m_tokens;
         DROP TABLE thread_settings;
         DROP TABLE skill_hooks_spent;
         ALTER TABLE skill_invocations DROP COLUMN hooks;
         DROP TABLE tool_environments;
         ALTER TABLE queued_messages DROP COLUMN divergences;
         ALTER TABLE queued_messages DROP COLUMN principal;
         ALTER TABLE queued_messages DROP COLUMN environments;
         DROP TABLE thread_land_results; DROP TABLE thread_forks;
         ALTER TABLE thread_metadata DROP COLUMN title_invalidated_through;
         DROP TABLE no_project_workspaces;
         DROP TABLE thread_attachments; DROP TABLE thread_highlights; DROP TABLE inbox_notifications; DROP TABLE thread_tags; DROP TABLE tags; DROP TABLE thread_marks;
         DROP TABLE thread_reads;
         DROP TABLE thread_state_blocks;
         DROP TABLE external_edit_writes;
         DROP TABLE isolated_checkouts;
         DROP TABLE thread_isolations;
         DROP TABLE external_edit_files;
         DROP TABLE external_edit_roots;
         DROP TABLE external_edit_contents;
         ALTER TABLE threads DROP COLUMN primary_checkout_id;
         DROP INDEX checkouts_member_alias;
         ALTER TABLE checkouts DROP COLUMN member_alias;
         ALTER TABLE workspaces DROP COLUMN kind;
         DROP TABLE turn_checkout_threads;
         DROP TABLE agent_provisional_usage;
         DROP TABLE agent_cost_baselines;
         DROP TABLE agent_turn_costs;
         ALTER TABLE turns DROP COLUMN agent_without_usage;
         DROP TABLE turn_environments;
         DROP TABLE environment_state;
         ALTER TABLE thread_compactions DROP COLUMN without_usage;
         ALTER TABLE turns DROP COLUMN native_report_pending;
         ALTER TABLE turns DROP COLUMN native_stop_by_agent;
         ALTER TABLE queued_messages DROP COLUMN native_report_pending;
         ALTER TABLE turns DROP COLUMN native_start_failed;
         DROP TABLE subagent_queue_parents;
         DROP TABLE subagent_queue;
         ALTER TABLE send_now_requests DROP COLUMN queued_id;
         ALTER TABLE send_now_requests DROP COLUMN prompt_environments;
         ALTER TABLE send_now_requests DROP COLUMN prompt_skill;
         ALTER TABLE queued_messages DROP COLUMN skill_invocation;
         ALTER TABLE queued_messages DROP COLUMN native_edit;
         DROP TABLE imported_segments;
         DROP TABLE imported_threads;
         DROP TABLE subagent_queued_sends;
         DELETE FROM schema_migrations WHERE version > 18;
         PRAGMA user_version = 18;",
    )
    .unwrap();

    env.reopen();

    assert_eq!(
        env.db.info().unwrap().schema_version,
        trama_db::SCHEMA_VERSION
    );
    let read = env.db.skill_invocations(thread.id).unwrap();
    assert_eq!(read.len(), 1);
    assert_eq!(
        (read[0].name.as_str(), read[0].hooks.as_ref()),
        ("pdf", None)
    );
    env.db
        .spend_skill_hook(read[0].id, 0, env.version(&thread))
        .unwrap();
    assert_eq!(env.db.skill_invocations(thread.id).unwrap()[0].spent, [0]);
}
