//! Os marcadores da compactação da thread (H27): gravados no turno em que ela aconteceu, lidos com
//! o transcript, sem mudar as mensagens guardadas.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use common::{START, env, text};
use trama_core::{
    CompactionContent, MessageId, NativeCompaction, Role, StopReason, TokenUsage, TurnState,
};
use trama_db::{DbError, TurnReply};

fn summary(text: &str) -> CompactionContent {
    CompactionContent::Summary {
        text: text.to_owned(),
    }
}

#[test]
fn a_marker_is_read_with_the_transcript_in_its_turn_after_the_database_is_reopened() {
    let mut env = env();
    let (thread, turn) = env.streaming();
    let prompt = env.db.load_transcript(thread.id).unwrap().turns[0].messages[0].clone();
    let version = env.version(&thread);
    let native = CompactionContent::Native {
        response_prefix: 0,
        native: NativeCompaction::Responses {
            id: Some("cmp_1".to_owned()),
            encrypted_content: "cifrado".to_owned(),
        },
    };

    let recorded = env
        .db
        .record_compaction(turn.id, prompt.id, native.clone(), version)
        .unwrap();
    env.reopen();

    assert_eq!(recorded.thread_id, thread.id);
    assert_eq!(recorded.turn_id, turn.id);
    assert_eq!(recorded.through, prompt.id);
    assert_eq!(recorded.content, native);
    assert_eq!(recorded.created_at, START);
    assert_eq!(env.version(&thread), version.next());
    let transcript = env.db.load_transcript(thread.id).unwrap();
    assert_eq!(transcript.turns[0].compactions, [recorded]);
    assert_eq!(transcript.turns[0].messages, [prompt]);
}

#[test]
fn the_markers_of_a_turn_come_in_the_order_they_were_recorded() {
    let mut env = env();
    let (thread, turn) = env.streaming();
    let prompt = env.db.load_transcript(thread.id).unwrap().turns[0].messages[0].id;
    let version = env.version(&thread);
    let reply = env
        .db
        .append_message(turn.id, Role::Assistant, text("feito"), version)
        .unwrap();
    for (through, label) in [(prompt, "primeiro"), (reply.id, "segundo")] {
        let version = env.version(&thread);
        env.db
            .record_compaction(turn.id, through, summary(label), version)
            .unwrap();
    }

    let transcript = env.db.load_transcript(thread.id).unwrap();

    let contents: Vec<_> = transcript.turns[0]
        .compactions
        .iter()
        .map(|compaction| compaction.content.clone())
        .collect();
    assert_eq!(contents, [summary("primeiro"), summary("segundo")]);
}

#[test]
fn a_marker_can_cover_messages_of_an_earlier_turn() {
    let mut env = env();
    let (thread, first) = env.streaming();
    let version = env.version(&thread);
    env.db
        .close_turn(
            first.id,
            Some(TurnReply::Append(text("feito"))),
            TurnState::Completed {
                stop: StopReason::EndTurn,
            },
            Some(TokenUsage::default()),
            version,
        )
        .unwrap();
    let earlier = env.db.load_transcript(thread.id).unwrap().turns[0].messages[1].id;
    let version = env.version(&thread);
    let (second, _) = env
        .db
        .submit_prompt(thread.id, text("segundo"), common::model(), version)
        .unwrap()
        .turn()
        .unwrap();

    let version = env.version(&thread);
    env.db
        .record_compaction(second.id, earlier, summary("resumo"), version)
        .unwrap();

    let transcript = env.db.load_transcript(thread.id).unwrap();
    assert!(transcript.turns[0].compactions.is_empty());
    assert_eq!(transcript.turns[1].compactions[0].through, earlier);
}

#[test]
fn a_marker_through_a_message_of_another_thread_is_refused() {
    let mut env = env();
    let (other, _) = env.prompted();
    let foreign = env.db.load_transcript(other.id).unwrap().turns[0].messages[0].id;
    let (thread, turn) = env.streaming();
    let version = env.version(&thread);

    let refused = env
        .db
        .record_compaction(turn.id, foreign, summary("resumo"), version);

    assert!(
        matches!(
            refused,
            Err(DbError::NotFound {
                entity: "mensagem",
                ..
            })
        ),
        "{refused:?}"
    );
    let missing = env
        .db
        .record_compaction(turn.id, MessageId::new(), summary("resumo"), version);
    assert!(
        matches!(
            missing,
            Err(DbError::NotFound {
                entity: "mensagem",
                ..
            })
        ),
        "{missing:?}"
    );
    assert!(
        env.db.load_transcript(thread.id).unwrap().turns[0]
            .compactions
            .is_empty()
    );
}

#[test]
fn a_finished_turn_takes_no_marker() {
    let mut env = env();
    let (thread, turn) = env.streaming();
    let prompt = env.db.load_transcript(thread.id).unwrap().turns[0].messages[0].id;
    let version = env.version(&thread);
    env.db
        .close_turn(turn.id, None, TurnState::Cancelled, None, version)
        .unwrap();

    let version = env.version(&thread);
    let refused = env
        .db
        .record_compaction(turn.id, prompt, summary("resumo"), version);

    assert!(
        matches!(refused, Err(DbError::TurnClosed { .. })),
        "{refused:?}"
    );
}

#[test]
fn old_markers_are_rewritten_without_changing_the_mutation_version() {
    let mut env = env();
    let (thread, turn) = env.streaming();
    let prompt = env.db.load_transcript(thread.id).unwrap().turns[0].messages[0].id;
    let content = CompactionContent::Native {
        native: NativeCompaction::Anthropic {
            content: "Resumo.".to_owned(),
        },
        response_prefix: 0,
    };
    let marker = env
        .db
        .record_compaction(turn.id, prompt, content, env.version(&thread))
        .unwrap();
    let conn = rusqlite::Connection::open(env.db_path()).unwrap();
    conn.execute(
        "UPDATE thread_compactions SET content_version = 1,
        content_json = json_remove(content_json, '$.response_prefix')",
        [],
    )
    .unwrap();
    let version = env.version(&thread);

    env.reopen();
    let transcript = env.db.load_transcript(thread.id).unwrap();

    assert_eq!(transcript.turns[0].compactions, [marker]);
    assert_eq!(env.version(&thread), version);
    let (stored, content): (u32, String) = conn
        .query_row(
            "SELECT content_version, content_json FROM thread_compactions",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(stored, 3);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&content).unwrap()["response_prefix"],
        0
    );
}

#[test]
fn a_marker_from_a_newer_binary_leaves_all_older_payloads_untouched() {
    let mut env = env();
    let (thread, turn) = env.streaming();
    let prompt = env.db.load_transcript(thread.id).unwrap().turns[0].messages[0].id;
    let older = env
        .db
        .record_compaction(turn.id, prompt, summary("antigo"), env.version(&thread))
        .unwrap();
    let newer = env
        .db
        .record_compaction(turn.id, prompt, summary("novo"), env.version(&thread))
        .unwrap();
    let conn = rusqlite::Connection::open(env.db_path()).unwrap();
    conn.execute(
        "UPDATE thread_compactions SET content_version = 1 WHERE id = ?1",
        [older.id.as_bytes()],
    )
    .unwrap();
    conn.execute(
        "UPDATE thread_compactions SET content_version = 99 WHERE id = ?1",
        [newer.id.as_bytes()],
    )
    .unwrap();
    let version = env.version(&thread);

    let loaded = env.db.load_transcript(thread.id);

    assert!(matches!(
        loaded,
        Err(DbError::Content(trama_core::EvolutionError::TooNew { .. }))
    ));
    assert_eq!(env.version(&thread), version);
    assert_eq!(
        conn.query_row(
            "SELECT content_version FROM thread_compactions WHERE id = ?1",
            [older.id.as_bytes()],
            |row| row.get::<_, u32>(0)
        )
        .unwrap(),
        1
    );
}

const fn jev() -> CompactionContent {
    CompactionContent::Jev {
        removed: Vec::new(),
        truncated: Vec::new(),
    }
}

#[test]
fn a_jev_compaction_without_usage_is_counted_from_the_start_of_the_period() {
    let mut env = env();
    let (thread, turn) = env.streaming();
    let prompt = env.db.load_transcript(thread.id).unwrap().turns[0].messages[0].id;

    let version = env.version(&thread);
    env.db
        .record_compaction_without_usage(turn.id, prompt, jev(), version)
        .unwrap();
    let version = env.version(&thread);
    env.db
        .record_compaction(turn.id, prompt, jev(), version)
        .unwrap();

    assert_eq!(env.db.compactions_without_usage(START).unwrap(), 1);
    assert_eq!(
        env.db
            .compactions_without_usage(trama_core::Timestamp::from_millis(START.as_millis() + 1))
            .unwrap(),
        0,
        "a compactação antes do começo do período fica de fora"
    );
    let markers = &env.db.load_transcript(thread.id).unwrap().turns[0].compactions;
    assert_eq!(markers.len(), 2, "as duas viram marcador");
}
