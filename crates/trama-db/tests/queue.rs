//! A fila de mensagens e o enviar agora: enfileirar, entregar na pausa, retirar, a sobra que abre
//! o próximo turno e enviar agora.

use std::fs;
use std::sync::Arc;

use tempfile::TempDir;
use trama_core::{
    ContentBlock, FixedClock, ModelRef, MutationVersion, Role, StopReason, Thread, ThreadStatus,
    Timestamp, Turn, TurnState,
};
use trama_db::{Db, DbError, Opened};

const START: Timestamp = Timestamp::from_millis(1_763_312_400_000);

struct Env {
    _dir: TempDir,
    db: Db,
    opened: Opened,
}

fn env() -> Env {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(FixedClock::at(START));
    let mut db = Db::open(&dir.path().join("trama.db"), clock).unwrap();
    let root = dir.path().join("projeto");
    fs::create_dir(&root).unwrap();
    let opened = db.open_dir(&root).unwrap();
    Env {
        _dir: dir,
        db,
        opened,
    }
}

impl Env {
    fn version(&self, thread: &Thread) -> MutationVersion {
        self.db.thread(thread.id).unwrap().mutation_version
    }

    /// Uma thread com um turno aberto em `streaming`.
    fn busy_thread(&mut self) -> (Thread, Turn) {
        let thread = self
            .db
            .create_thread(self.opened.checkout.id, Some("Thread"))
            .unwrap();
        let (turn, _) = self
            .db
            .submit_prompt(
                thread.id,
                text("primeiro"),
                model(),
                thread.mutation_version,
            )
            .unwrap()
            .turn()
            .unwrap();
        let version = self.version(&thread);
        let turn = self
            .db
            .advance_turn(turn.id, TurnState::Streaming, None, version)
            .unwrap();
        (thread, turn)
    }

    fn enqueue(&mut self, thread: &Thread, value: &str) -> trama_core::QueuedMessage {
        let version = self.version(thread);
        self.db
            .submit_prompt(thread.id, text(value), model(), version)
            .unwrap()
            .queued()
            .unwrap()
    }
}

fn model() -> ModelRef {
    ModelRef {
        provider_id: "anthropic".to_owned(),
        model_id: "claude-opus-5-5".to_owned(),
    }
}

fn text(value: &str) -> Vec<ContentBlock> {
    vec![ContentBlock::Text {
        text: value.to_owned(),
    }]
}

fn texts(messages: &[trama_core::Message]) -> Vec<String> {
    messages
        .iter()
        .map(|message| match &message.content[..] {
            [ContentBlock::Text { text }] => text.clone(),
            other => panic!("conteúdo inesperado: {other:?}"),
        })
        .collect()
}

#[test]
fn a_prompt_sent_with_an_open_turn_enters_the_queue_in_order_without_opening_a_turn() {
    let mut env = env();
    let (thread, _) = env.busy_thread();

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
    let (thread, turn) = env.busy_thread();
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
    let (thread, turn) = env.busy_thread();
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
fn when_the_turn_ends_the_leftover_queue_opens_the_next_turn_together() {
    let mut env = env();
    let (thread, turn) = env.busy_thread();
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
fn a_turn_that_ends_with_an_empty_queue_opens_nothing() {
    let mut env = env();
    let (thread, turn) = env.busy_thread();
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
    let (thread, turn) = env.busy_thread();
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
    let (thread, turn) = env.busy_thread();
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
