//! A fila de mensagens e o enviar agora: enfileirar, entregar na pausa, retirar, a sobra que abre
//! o próximo turno e enviar agora.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use common::{Env, env, model, text};
use trama_core::{
    ContentBlock, Message, MutationVersion, QueuedMessage, Role, StopReason, Thread, ThreadStatus,
    TurnId, TurnState,
};
use trama_db::{DbError, TurnEnvironments};

impl Env {
    fn enqueue(&mut self, thread: &Thread, value: &str) -> QueuedMessage {
        let version = self.version(thread);
        self.db
            .submit_prompt(thread.id, text(value), model(), version)
            .unwrap()
            .queued()
            .unwrap()
    }

    /// O texto de cada mensagem da fila da thread, em ordem.
    fn queued_texts(&self, thread: &Thread) -> Vec<String> {
        let queue = self.db.queue(thread.id).unwrap();
        queue
            .iter()
            .map(|queued| only_text(&queued.content))
            .collect()
    }

    /// Termina o turno em `completed`.
    fn complete(&mut self, thread: &Thread, turn: TurnId) {
        let version = self.version(thread);
        self.db
            .advance_turn(
                turn,
                TurnState::Completed {
                    stop: StopReason::EndTurn,
                },
                None,
                version,
            )
            .unwrap();
    }
}

fn only_text(content: &[ContentBlock]) -> String {
    match content {
        [ContentBlock::Text { text }] => text.clone(),
        other => panic!("conteúdo inesperado: {other:?}"),
    }
}

fn texts(messages: &[Message]) -> Vec<String> {
    messages
        .iter()
        .map(|message| only_text(&message.content))
        .collect()
}

#[test]
fn a_prompt_sent_with_an_open_turn_enters_the_queue_in_order_without_opening_a_turn() {
    let mut env = env();
    let (thread, _) = env.streaming();

    let first = env.enqueue(&thread, "corrija o teste");
    let second = env.enqueue(&thread, "e rode o clippy");

    assert_eq!((first.seq, second.seq), (0, 1));
    let queue = env.db.queue(thread.id).unwrap();
    assert_eq!(queue, [first, second]);
    assert_eq!(env.db.load_transcript(thread.id).unwrap().turns.len(), 1);
}

#[test]
fn delivering_at_a_pause_turns_each_queued_message_into_a_user_message_in_queue_order() {
    let mut env = env();
    let (thread, turn) = env.streaming();
    let version = env.version(&thread);
    env.db
        .append_message(turn.id, Role::Assistant, text("lendo"), version)
        .unwrap();
    env.enqueue(&thread, "um");
    env.enqueue(&thread, "dois");

    let version = env.version(&thread);
    let delivered = env.db.deliver_queue(turn.id, version).unwrap();

    assert_eq!(texts(&delivered), ["um", "dois"]);
    assert!(delivered.iter().all(|message| message.role == Role::User));
    assert!(env.db.queue(thread.id).unwrap().is_empty());
    let transcript = env.db.load_transcript(thread.id).unwrap();
    assert_eq!(
        texts(&transcript.turns[0].messages),
        ["primeiro", "lendo", "um", "dois"]
    );
    assert_eq!(env.version(&thread), version.next());

    let empty = env.db.deliver_queue(turn.id, version.next()).unwrap();
    assert!(empty.is_empty());
    assert_eq!(env.version(&thread), version.next(), "fila vazia não grava");
}

#[test]
fn a_message_removed_from_the_queue_before_it_is_read_is_not_delivered() {
    let mut env = env();
    let (thread, turn) = env.streaming();
    let kept = env.enqueue(&thread, "fica");
    let removed = env.enqueue(&thread, "desisti");

    let version = env.version(&thread);
    env.db.remove_queued(removed.id, version).unwrap();
    let version = env.version(&thread);
    let delivered = env.db.deliver_queue(turn.id, version).unwrap();

    assert_eq!(texts(&delivered), ["fica"]);
    assert_eq!(env.db.queue(thread.id).unwrap(), []);
    let version = env.version(&thread);
    assert!(matches!(
        env.db.remove_queued(kept.id, version),
        Err(DbError::NotFound { .. })
    ));
}

#[test]
fn when_the_turn_ends_the_queue_opens_the_next_turn_together() {
    let mut env = env();
    let (thread, turn) = env.streaming();
    env.enqueue(&thread, "depois um");
    env.enqueue(&thread, "depois dois");

    let version = env.version(&thread);
    env.db
        .advance_turn(
            turn.id,
            TurnState::Completed {
                stop: StopReason::EndTurn,
            },
            None,
            version,
        )
        .unwrap();

    let transcript = env.db.load_transcript(thread.id).unwrap();
    assert_eq!(transcript.turns.len(), 2);
    let next = &transcript.turns[1];
    assert_eq!(next.turn.state, TurnState::Pending);
    assert_eq!(next.turn.model, model());
    assert_eq!(texts(&next.messages), ["depois um", "depois dois"]);
    assert!(
        next.messages
            .iter()
            .all(|message| message.role == Role::User)
    );
    assert!(env.db.queue(thread.id).unwrap().is_empty());
    assert_eq!(
        env.db.thread_status(thread.id).unwrap(),
        ThreadStatus::Running
    );
}

#[test]
fn the_turn_the_queue_opens_takes_the_environments_its_messages_cite_in_queue_order() {
    let mut env = env();
    let (thread, turn) = env.streaming();
    let plain = env.enqueue(&thread, "sem ambiente");
    let first = env.enqueue(&thread, "em @vps e @outra");
    let second = env.enqueue(&thread, "em @dev e @vps");
    let cited = |names: &[&str], divergence: &str| TurnEnvironments {
        environments: names.iter().map(|name| (*name).to_owned()).collect(),
        principal: names[0].to_owned(),
        divergences: vec![divergence.to_owned()],
        block: None,
    };
    env.db
        .record_queued_environments(first.id, &cited(&["vps", "outra"], "vps: outra branch"))
        .unwrap();
    env.db
        .record_queued_environments(second.id, &cited(&["dev", "vps"], "dev: outro commit"))
        .unwrap();
    assert!(
        env.db
            .queue(thread.id)
            .unwrap()
            .iter()
            .any(|queued| queued.id == plain.id)
    );

    env.complete(&thread, turn.id);

    let transcript = env.db.load_transcript(thread.id).unwrap();
    let next = &transcript.turns[1].turn;
    assert_eq!(
        env.db.turn_environments(next.id).unwrap(),
        Some(TurnEnvironments {
            environments: vec!["vps".to_owned(), "outra".to_owned(), "dev".to_owned()],
            principal: "vps".to_owned(),
            divergences: vec![
                "vps: outra branch".to_owned(),
                "dev: outro commit".to_owned()
            ],
            block: None,
        })
    );
}

#[test]
fn a_queue_without_environments_opens_a_turn_without_a_record() {
    let mut env = env();
    let (thread, turn) = env.streaming();
    env.enqueue(&thread, "sem ambiente");

    env.complete(&thread, turn.id);

    let transcript = env.db.load_transcript(thread.id).unwrap();
    let next = &transcript.turns[1].turn;
    assert_eq!(env.db.turn_environments(next.id).unwrap(), None);
}

#[test]
fn a_turn_that_ends_with_an_empty_queue_opens_nothing() {
    let mut env = env();
    let (thread, turn) = env.streaming();
    let version = env.version(&thread);
    env.db
        .advance_turn(turn.id, TurnState::Cancelled, None, version)
        .unwrap();
    assert_eq!(env.db.load_transcript(thread.id).unwrap().turns.len(), 1);
    assert_eq!(env.db.thread_status(thread.id).unwrap(), ThreadStatus::Idle);
}

#[test]
fn send_now_cancels_the_open_turn_keeping_partial_messages_and_opens_one_with_queue_then_new() {
    let mut env = env();
    let (thread, turn) = env.streaming();
    let version = env.version(&thread);
    env.db
        .append_message(turn.id, Role::Assistant, text("resposta parcial"), version)
        .unwrap();
    env.enqueue(&thread, "na fila");

    let version = env.version(&thread);
    let (next, messages) = env
        .db
        .send_now(thread.id, text("pare e faça isto"), model(), version)
        .unwrap();

    assert_eq!(env.db.turn(turn.id).unwrap().state, TurnState::Cancelled);
    assert_eq!(next.state, TurnState::Pending);
    assert_eq!(texts(&messages), ["na fila", "pare e faça isto"]);
    let transcript = env.db.load_transcript(thread.id).unwrap();
    assert_eq!(
        texts(&transcript.turns[0].messages),
        ["primeiro", "resposta parcial"]
    );
    assert_eq!(transcript.turns[1].turn.id, next.id);
    assert!(env.db.queue(thread.id).unwrap().is_empty());
}

#[test]
fn send_now_without_an_open_turn_just_opens_a_turn() {
    let mut env = env();
    let thread = env.db.create_thread(env.opened.checkout.id, None).unwrap();

    let (turn, messages) = env
        .db
        .send_now(thread.id, text("agora"), model(), thread.mutation_version)
        .unwrap();

    assert_eq!(turn.state, TurnState::Pending);
    assert_eq!(texts(&messages), ["agora"]);
}

#[test]
fn queue_operations_with_a_stale_mutation_version_write_nothing() {
    let mut env = env();
    let (thread, turn) = env.streaming();
    let queued = env.enqueue(&thread, "na fila");
    let stale = MutationVersion::new(0);
    let before = env.db.load_transcript(thread.id).unwrap();

    let results = [
        env.db
            .submit_prompt(thread.id, text("x"), model(), stale)
            .map(|_| ()),
        env.db.deliver_queue(turn.id, stale).map(|_| ()),
        env.db.remove_queued(queued.id, stale),
        env.db
            .send_now(thread.id, text("x"), model(), stale)
            .map(|_| ()),
    ];

    for result in results {
        assert!(matches!(result, Err(DbError::Conflict { .. })));
    }
    assert_eq!(env.db.load_transcript(thread.id).unwrap(), before);
    assert_eq!(env.db.queue(thread.id).unwrap(), [queued]);
}

#[test]
fn a_turn_that_ends_in_an_archived_thread_keeps_the_queue_for_the_next_prompt_after_unarchiving() {
    let mut env = env();
    let (thread, turn) = env.streaming();
    env.enqueue(&thread, "um");
    env.enqueue(&thread, "dois");
    let version = env.version(&thread);
    env.db.set_archived(thread.id, true, version).unwrap();

    env.complete(&thread, turn.id);

    assert_eq!(env.db.load_transcript(thread.id).unwrap().turns.len(), 1);
    assert_eq!(env.queued_texts(&thread), ["um", "dois"]);
    assert_eq!(env.db.thread_status(thread.id).unwrap(), ThreadStatus::Idle);

    let version = env.version(&thread);
    env.db.set_archived(thread.id, false, version).unwrap();
    let version = env.version(&thread);
    let (next, message) = env
        .db
        .submit_prompt(thread.id, text("três"), model(), version)
        .unwrap()
        .turn()
        .unwrap();

    assert_eq!(only_text(&message.content), "três");
    let transcript = env.db.load_transcript(thread.id).unwrap();
    assert_eq!(transcript.turns[1].turn.id, next.id);
    assert_eq!(texts(&transcript.turns[1].messages), ["um", "dois", "três"]);
    assert!(env.queued_texts(&thread).is_empty());
}

#[test]
fn a_turn_that_ends_with_the_checkout_unavailable_keeps_the_queue_until_the_checkout_returns() {
    let mut env = env();
    let (thread, turn) = env.streaming();
    env.enqueue(&thread, "um");
    env.enqueue(&thread, "dois");
    let moved = env.dir.path().join("movido");
    std::fs::rename(&env.opened.checkout.root, &moved).unwrap();

    env.complete(&thread, turn.id);

    assert_eq!(env.db.load_transcript(thread.id).unwrap().turns.len(), 1);
    assert_eq!(env.queued_texts(&thread), ["um", "dois"]);

    env.db.open_workspace(&moved).unwrap();
    let version = env.version(&thread);
    env.db
        .submit_prompt(thread.id, text("três"), model(), version)
        .unwrap()
        .turn()
        .unwrap();

    let transcript = env.db.load_transcript(thread.id).unwrap();
    assert_eq!(texts(&transcript.turns[1].messages), ["um", "dois", "três"]);
    assert!(env.queued_texts(&thread).is_empty());
}
