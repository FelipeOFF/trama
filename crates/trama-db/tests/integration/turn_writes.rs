//! As escritas do turno em andamento: o turno aberto da thread, a mensagem atualizada no lugar e o
//! fechamento do turno com a mensagem final e o estado na mesma transação.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use common::{START, env, text};
use trama_core::{
    ContentBlock, FailureCategory, MessageId, MutationVersion, Role, StopReason, ThreadId,
    TokenUsage, TurnState,
};
use trama_db::{DbError, TurnReply};

const fn completed() -> TurnState {
    TurnState::Completed {
        stop: StopReason::EndTurn,
    }
}

#[test]
fn the_open_turn_of_a_thread_is_found_until_it_reaches_a_final_state() {
    let mut env = env();
    let idle = env.thread();
    let (thread, turn) = env.streaming();

    assert_eq!(env.db.open_turn(idle.id).unwrap(), None);
    assert_eq!(env.db.open_turn(thread.id).unwrap(), Some(turn.clone()));

    let version = env.version(&thread);
    env.db
        .advance_turn(turn.id, completed(), None, version)
        .unwrap();
    assert_eq!(env.db.open_turn(thread.id).unwrap(), None);
    assert!(matches!(
        env.db.open_turn(ThreadId::new()),
        Err(DbError::NotFound {
            entity: "thread",
            ..
        })
    ));
}

#[test]
fn a_message_of_an_open_turn_is_updated_in_place_with_one_version_per_write() {
    let mut env = env();
    let (thread, turn) = env.streaming();
    let version = env.version(&thread);
    let partial = env
        .db
        .append_message(turn.id, Role::Assistant, text("Olá"), version)
        .unwrap();
    env.clock.advance(250);

    let version = env.version(&thread);
    let updated = env
        .db
        .update_message(partial.id, text("Olá, mundo"), version)
        .unwrap();

    assert_eq!(updated.id, partial.id);
    assert_eq!(updated.seq, partial.seq);
    assert_eq!(updated.created_at, START);
    assert_eq!(updated.content, text("Olá, mundo"));
    assert_eq!(env.version(&thread), version.next());
    let transcript = env.db.load_transcript(thread.id).unwrap();
    let messages = &transcript.turns[0].messages;
    assert_eq!(messages.len(), 2, "a atualização não cria mensagem");
    assert_eq!(messages[1], updated);
}

#[test]
fn an_update_on_a_stale_version_a_closed_turn_or_an_unknown_message_writes_nothing() {
    let mut env = env();
    let (thread, turn) = env.streaming();
    let version = env.version(&thread);
    let partial = env
        .db
        .append_message(turn.id, Role::Assistant, text("Olá"), version)
        .unwrap();

    let stale = env.db.update_message(partial.id, text("velho"), version);
    assert!(matches!(stale, Err(DbError::Conflict { .. })), "{stale:?}");
    let unknown = env
        .db
        .update_message(MessageId::new(), text("?"), env.version(&thread));
    assert!(
        matches!(
            unknown,
            Err(DbError::NotFound {
                entity: "mensagem",
                ..
            })
        ),
        "{unknown:?}"
    );
    let version = env.version(&thread);
    env.db
        .advance_turn(turn.id, completed(), None, version)
        .unwrap();
    let closed = env
        .db
        .update_message(partial.id, text("tarde"), env.version(&thread));
    assert!(
        matches!(closed, Err(DbError::TurnClosed { .. })),
        "{closed:?}"
    );

    let transcript = env.db.load_transcript(thread.id).unwrap();
    assert_eq!(transcript.turns[0].messages[1].content, text("Olá"));
    assert_eq!(env.version(&thread), version.next());
}

fn usage() -> TokenUsage {
    TokenUsage {
        input: 12,
        output: 7,
        ..TokenUsage::default()
    }
}

#[test]
fn closing_a_turn_writes_the_final_reply_the_state_and_the_usage_in_one_version() {
    let mut env = env();
    let (thread, turn) = env.streaming();
    let version = env.version(&thread);

    let closed = env
        .db
        .close_turn(
            turn.id,
            Some(TurnReply::Append(text("Olá, mundo"))),
            completed(),
            Some(usage()),
            version,
        )
        .unwrap();

    assert_eq!(closed.state, completed());
    assert_eq!(closed.usage, Some(usage()));
    assert_eq!(closed.finished_at, Some(START));
    assert_eq!(env.version(&thread), version.next());
    let transcript = env.db.load_transcript(thread.id).unwrap();
    let messages = &transcript.turns[0].messages;
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[1].role, Role::Assistant);
    assert_eq!(messages[1].seq, 1);
    assert_eq!(messages[1].content, text("Olá, mundo"));
}

#[test]
fn closing_over_the_saved_partial_replaces_it_and_an_empty_reply_leaves_no_message() {
    let mut env = env();
    let (thread, turn) = env.streaming();
    let version = env.version(&thread);
    let partial = env
        .db
        .append_message(turn.id, Role::Assistant, text("Olá"), version)
        .unwrap();
    let failed = TurnState::Failed {
        category: FailureCategory::Network,
        message: "a conexão caiu".to_owned(),
        resume_at: None,
    };

    let version = env.version(&thread);
    env.db
        .close_turn(
            turn.id,
            Some(TurnReply::Replace {
                message: partial.id,
                content: text("Olá, mun"),
            }),
            failed.clone(),
            None,
            version,
        )
        .unwrap();

    let transcript = env.db.load_transcript(thread.id).unwrap();
    let record = &transcript.turns[0];
    assert_eq!(record.turn.state, failed);
    assert_eq!(record.messages.len(), 2);
    assert_eq!(record.messages[1].id, partial.id);
    assert_eq!(record.messages[1].content, text("Olá, mun"));

    // O parcial de uma tentativa descartada sem nada depois dela sai do turno.
    let (thread, turn) = env.streaming();
    let version = env.version(&thread);
    let discarded = env
        .db
        .append_message(turn.id, Role::Assistant, text("Ol"), version)
        .unwrap();
    let version = env.version(&thread);
    env.db
        .close_turn(
            turn.id,
            Some(TurnReply::Replace {
                message: discarded.id,
                content: Vec::new(),
            }),
            TurnState::Cancelled,
            None,
            version,
        )
        .unwrap();
    let (other, turn) = env.streaming();
    let version = env.version(&other);
    env.db
        .close_turn(
            turn.id,
            Some(TurnReply::Append(Vec::new())),
            TurnState::Cancelled,
            None,
            version,
        )
        .unwrap();
    for id in [thread.id, other.id] {
        let transcript = env.db.load_transcript(id).unwrap();
        assert_eq!(transcript.turns[0].messages.len(), 1, "só o prompt fica");
        assert_eq!(transcript.turns[0].turn.state, TurnState::Cancelled);
    }
}

#[test]
fn a_refused_close_writes_neither_the_reply_nor_the_state() {
    let mut env = env();
    let (thread, pending) = env.prompted();
    let version = env.version(&thread);
    let reply = || Some(TurnReply::Append(text("cedo demais")));

    let early = env
        .db
        .close_turn(pending.id, reply(), completed(), None, version);
    assert!(
        matches!(early, Err(DbError::InvalidTransition(_))),
        "{early:?}"
    );
    let open = env
        .db
        .close_turn(pending.id, reply(), TurnState::Streaming, None, version);
    assert!(
        matches!(
            open,
            Err(DbError::NotFinal {
                state: "streaming",
                ..
            })
        ),
        "{open:?}"
    );
    let stale = env.db.close_turn(
        pending.id,
        reply(),
        TurnState::Cancelled,
        None,
        MutationVersion::INITIAL,
    );
    assert!(matches!(stale, Err(DbError::Conflict { .. })), "{stale:?}");
    let foreign = {
        let (other, turn) = env.streaming();
        let version = env.version(&other);
        env.db
            .append_message(turn.id, Role::Assistant, text("de outro turno"), version)
            .unwrap()
    };
    let wrong_turn = env.db.close_turn(
        pending.id,
        Some(TurnReply::Replace {
            message: foreign.id,
            content: text("?"),
        }),
        TurnState::Cancelled,
        None,
        version,
    );
    assert!(
        matches!(
            wrong_turn,
            Err(DbError::NotFound {
                entity: "mensagem",
                ..
            })
        ),
        "{wrong_turn:?}"
    );

    let transcript = env.db.load_transcript(thread.id).unwrap();
    assert_eq!(transcript.turns[0].turn.state, TurnState::Pending);
    assert_eq!(transcript.turns[0].messages.len(), 1);
    assert_eq!(env.version(&thread), version);
}

#[test]
fn closing_a_turn_with_queued_messages_opens_the_next_turn_with_them() {
    let mut env = env();
    let (thread, turn) = env.streaming();
    let version = env.version(&thread);
    env.db
        .submit_prompt(thread.id, text("depois"), common::model(), version)
        .unwrap();

    let version = env.version(&thread);
    env.db
        .close_turn(
            turn.id,
            Some(TurnReply::Append(vec![ContentBlock::Text {
                text: "pronto".to_owned(),
            }])),
            completed(),
            None,
            version,
        )
        .unwrap();

    let next = env.db.open_turn(thread.id).unwrap().unwrap();
    assert_eq!(next.index, 1);
    let transcript = env.db.load_transcript(thread.id).unwrap();
    assert_eq!(transcript.turns[1].messages[0].content, text("depois"));
}
