//! A fila da thread pela API do runtime (H08, H21, D15): o prompt mandado a uma thread com turno
//! aberto entra na fila, e o runtime dono do turno a lê.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::sync::Arc;
use std::time::Duration;

use common::anthropic::{
    block_start, compaction_block, delta, listed, listed_thinking, listing, message_end,
    message_start, text_block,
};
use common::server::{is_title_request, is_turn_summary_request};
use common::{
    Ending, Env, Piece, Reply, TestServer, eventually, finish, next, reply, text_blocks,
    tool_use_block,
};
use serde_json::{Value, json};
use tokio::sync::Notify;
use trama_core::{
    Clock, ContentBlock, Effort, FailureCategory, LeaseOwnerId, Message, ModelRef, Role,
    StopReason, ThreadId, TurnId, TurnState,
};
use trama_db::{Db, INTERRUPTED};
use trama_runtime::{ModelSpec, Prompt, Sent, TurnEvent, TurnHandle};

/// Uma resposta que manda `text` e para, com a conexão aberta, até o turno desistir dela.
fn hanging(text: &str) -> Reply {
    Reply::sse(
        message_start("msg_1", 12)
            + &block_start(0, json!({ "type": "text", "text": "" }))
            + &delta(0, json!({ "type": "text_delta", "text": text })),
    )
    .ending(Ending::Hang)
}

/// Uma resposta que pede o `list_directory` e espera `release` antes de terminar.
fn listing_after(release: &Arc<Notify>) -> Reply {
    Reply::sse(
        message_start("msg_1", 10)
            + &tool_use_block(0, "toolu_1", "list_directory", &json!({ "path": "." })),
    )
    .then(Piece::Wait(Arc::clone(release)))
    .then(Piece::Bytes(message_end("tool_use", 5).into_bytes()))
}

/// Lê os eventos do turno até a primeira tool começar.
async fn until_tool(handle: &mut TurnHandle) {
    while !matches!(next(handle).await, Some(TurnEvent::ToolStarted { .. })) {}
}

/// O papel e o texto de cada mensagem, com `[tool]` no lugar dos blocos que não são texto.
fn shape<M: std::borrow::Borrow<Message>>(messages: &[M]) -> Vec<(Role, String)> {
    messages
        .iter()
        .map(std::borrow::Borrow::borrow)
        .map(|message: &Message| {
            let text = message
                .content
                .iter()
                .map(|block| match block {
                    ContentBlock::Text { text } => text.clone(),
                    _ => "[tool]".to_owned(),
                })
                .collect::<Vec<_>>()
                .join(" ");
            (message.role, text)
        })
        .collect()
}

/// O papel e o texto de cada mensagem de um request da Messages API, com `[tool]` no lugar dos
/// blocos que não são texto.
fn request_shape(request: &Value) -> Vec<(String, String)> {
    common::messages(request)
        .iter()
        .map(|message| {
            let text = message["content"]
                .as_array()
                .unwrap()
                .iter()
                .map(|block| block["text"].as_str().unwrap_or("[tool]").to_owned())
                .collect::<Vec<_>>()
                .join(" ");
            (message["role"].as_str().unwrap().to_owned(), text)
        })
        .collect()
}

fn pairs(expected: &[(&str, &str)]) -> Vec<(String, String)> {
    expected
        .iter()
        .map(|(role, text)| ((*role).to_owned(), (*text).to_owned()))
        .collect()
}

/// Uma resposta inteira com `text`, que termina o turno.
fn answer(text: &str) -> Reply {
    Reply::sse(message_start("msg_2", 12) + &text_block(0, &[text]) + &message_end("end_turn", 3))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_prompt_to_a_thread_with_an_open_turn_enters_its_queue_without_opening_a_turn() {
    let server = TestServer::start().await;
    server.reply(hanging("Olá"));
    server.reply(answer("Certo"));
    let env = Env::new(&server).await;
    let mut first = env.start("Oi").await;
    let thread = first.thread();
    next(&mut first).await;
    let other = env.other_runtime(&server, |options| options).await;

    let sent = other
        .prompt_thread(thread, Prompt::text("Mais uma coisa"))
        .await
        .unwrap();

    let Sent::Queued(queued) = sent else {
        panic!("o prompt abriu um turno: {sent:?}");
    };
    assert_eq!(queued.thread_id, thread);
    assert_eq!(queued.content, text_blocks("Mais uma coisa"));
    let db = env.other_connection();
    assert_eq!(db.queue(thread).unwrap(), std::slice::from_ref(&queued));
    assert_eq!(env.runtime.queue(thread).await.unwrap(), [queued]);
    let transcript = db.load_transcript(thread).unwrap();
    assert_eq!(transcript.turns.len(), 1);
    assert_eq!(transcript.turns[0].turn.state, TurnState::Streaming);
    assert_eq!(server.requests().len(), 1);
    first.cancel();
    finish(first).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_owner_reads_the_queue_between_rounds_and_each_message_becomes_a_user_message() {
    let server = TestServer::start().await;
    let release = Arc::new(Notify::new());
    server.reply(listing_after(&release));
    server.reply(answer("Feito"));
    let env = Env::new(&server).await;
    let mut first = env.start("Liste o projeto").await;
    let thread = first.thread();
    until_tool(&mut first).await;
    let other = env.other_runtime(&server, |options| options).await;
    for text in ["E leia o README", "Depois resuma"] {
        other
            .prompt_thread(thread, Prompt::text(text))
            .await
            .unwrap()
            .queued()
            .unwrap();
    }

    release.notify_one();
    let (events, outcome) = finish(first).await;

    assert_eq!(
        outcome.turn.state,
        TurnState::Completed {
            stop: StopReason::EndTurn
        }
    );
    let read: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            TurnEvent::QueueRead { messages } => Some(shape(messages)),
            _ => None,
        })
        .collect();
    assert_eq!(
        read,
        [[
            (Role::User, "E leia o README".to_owned()),
            (Role::User, "Depois resuma".to_owned())
        ]]
    );
    assert_eq!(
        request_shape(&server.requests()[1].json()),
        pairs(&[
            ("user", "Liste o projeto"),
            ("assistant", "[tool]"),
            ("user", "[tool]"),
            ("user", "E leia o README"),
            ("user", "Depois resuma"),
        ])
    );
    let db = env.other_connection();
    assert_eq!(db.queue(thread).unwrap(), []);
    let transcript = db.load_transcript(thread).unwrap();
    assert_eq!(transcript.turns.len(), 1);
    assert_eq!(
        shape(&common::conversation(&transcript.turns[0].messages)),
        [
            (Role::User, "Liste o projeto".to_owned()),
            (Role::Assistant, "[tool]".to_owned()),
            (Role::User, "[tool]".to_owned()),
            (Role::User, "E leia o README".to_owned()),
            (Role::User, "Depois resuma".to_owned()),
            (Role::Assistant, "Feito".to_owned()),
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_next_round_keeps_the_queued_message_after_native_compaction() {
    let server = TestServer::start().await;
    let release = Arc::new(Notify::new());
    server.reply(
        Reply::sse(
            message_start("msg_1", 10)
                + &compaction_block(0, Some("Resumo anterior."))
                + &tool_use_block(1, "toolu_1", "list_directory", &json!({ "path": "." })),
        )
        .then(Piece::Wait(Arc::clone(&release)))
        .then(Piece::Bytes(message_end("tool_use", 5).into_bytes())),
    );
    server.reply(answer("Feito"));
    let env = Env::new(&server).await;
    let mut first = env.start("Liste o projeto").await;
    let thread = first.thread();
    until_tool(&mut first).await;
    let other = env.other_runtime(&server, |options| options).await;
    other
        .prompt_thread(thread, Prompt::text("E leia o README"))
        .await
        .unwrap()
        .queued()
        .unwrap();

    release.notify_one();
    let (events, outcome) = finish(first).await;

    assert!(matches!(outcome.turn.state, TurnState::Completed { .. }));
    assert!(
        events
            .iter()
            .any(|event| matches!(event, TurnEvent::Compacted { .. }))
    );
    assert!(
        events
            .iter()
            .any(|event| matches!(event, TurnEvent::QueueRead { .. }))
    );
    let requests = server.requests();
    assert_eq!(requests.len(), 2);
    let second = common::without_checkout_path(&requests[1].json());
    assert_eq!(
        second["messages"][0]["content"][0],
        json!({ "type": "compaction", "content": "Resumo anterior." })
    );
    assert_eq!(
        request_shape(&second),
        pairs(&[
            ("assistant", "[tool] [tool]"),
            ("user", "[tool]"),
            ("user", "E leia o README"),
        ])
    );
    let db = env.other_connection();
    assert!(db.queue(thread).unwrap().is_empty());
    let transcript = db.load_transcript(thread).unwrap();
    assert_eq!(transcript.turns.len(), 1);
    let record = &transcript.turns[0];
    // O marcador vale até a última mensagem antes dele: o bloco `<checkout-path>` do turno (K40).
    assert_eq!(record.compactions[0].through, record.messages[1].id);
    assert_eq!(
        common::conversation(&record.messages)[0].content,
        text_blocks("Liste o projeto")
    );
    assert_eq!(
        common::conversation(&record.messages)[3].content,
        text_blocks("E leia o README")
    );
}

/// Uma resposta que manda `text` e espera `release` antes de terminar o turno.
fn answer_after(text: &str, release: &Arc<Notify>) -> Reply {
    Reply::sse(message_start("msg_1", 12) + &text_block(0, &[text]))
        .then(Piece::Wait(Arc::clone(release)))
        .then(Piece::Bytes(message_end("end_turn", 3).into_bytes()))
}

#[tokio::test(flavor = "multi_thread")]
async fn what_is_left_in_the_queue_opens_the_next_turn_and_the_owner_runs_it() {
    let server = TestServer::start().await;
    let release = Arc::new(Notify::new());
    server.reply(answer_after("Primeira", &release));
    server.reply(answer("Segunda"));
    let env = Env::new(&server).await;
    let mut first = env.start("Oi").await;
    let (thread, opened) = (first.thread(), first.turn());
    next(&mut first).await;
    let other = env.other_runtime(&server, |options| options).await;
    for text in ["Mais uma", "E outra"] {
        other
            .prompt_thread(thread, Prompt::text(text))
            .await
            .unwrap()
            .queued()
            .unwrap();
    }

    release.notify_one();
    let (events, outcome) = finish(first).await;

    let completed = TurnState::Completed {
        stop: StopReason::EndTurn,
    };
    let next_turns: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            TurnEvent::NextTurn { ended, next } => Some((ended.clone(), next.clone())),
            _ => None,
        })
        .collect();
    let [(ended, next)] = next_turns.as_slice() else {
        panic!("a fila não abriu um turno só: {events:?}");
    };
    assert_eq!((ended.id, &ended.state), (opened, &completed));
    assert_eq!(
        shape(&next.messages),
        [
            (Role::User, "Mais uma".to_owned()),
            (Role::User, "E outra".to_owned())
        ]
    );
    assert_eq!(outcome.turn.id, next.turn.id);
    assert_eq!(outcome.turn.state, completed);
    assert_eq!(
        request_shape(&server.requests()[1].json()),
        pairs(&[
            ("user", "Oi"),
            ("assistant", "Primeira"),
            ("user", "Mais uma"),
            ("user", "E outra"),
        ])
    );
    let db = env.other_connection();
    assert_eq!(db.open_turn(thread).unwrap(), None);
    let transcript = db.load_transcript(thread).unwrap();
    assert_eq!(transcript.turns.len(), 2);
    assert_eq!(
        shape(&common::conversation(&transcript.turns[1].messages)),
        [
            (Role::User, "Mais uma".to_owned()),
            (Role::User, "E outra".to_owned()),
            (Role::Assistant, "Segunda".to_owned())
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_queued_turn_on_default_resolves_the_model_when_it_starts() {
    let server = TestServer::start().await;
    let release = Arc::new(Notify::new());
    let env = Env::new(&server).await;
    server.always(
        "GET",
        "/v1/models",
        listing(vec![
            listed("claude-opus-5-5", 32_000),
            listed("claude-haiku-4-5", 32_000),
        ]),
    );
    server.side(
        |request| is_title_request(request) || is_turn_summary_request(request),
        answer("Auxiliar"),
    );
    server.reply(answer_after("Primeira", &release));
    server.reply(answer("Segunda"));
    let mut first = env.start("Oi").await;
    let thread = first.thread();
    next(&mut first).await;
    env.runtime.use_default_model(thread).await.unwrap();
    env.runtime
        .prompt_thread(thread, Prompt::text("Na fila"))
        .await
        .unwrap()
        .queued()
        .unwrap();
    std::fs::write(
        env.runtime.instance().settings(),
        r#"{"model":"anthropic/claude-haiku-4-5"}"#,
    )
    .unwrap();

    release.notify_one();
    let (events, outcome) = finish(first).await;

    let (ended, next) = events
        .iter()
        .find_map(|event| match event {
            TurnEvent::NextTurn { ended, next } => Some((ended, next)),
            _ => None,
        })
        .expect("a fila abre o próximo turno");
    assert_eq!(ended.model.model_id, "claude-opus-5-5");
    assert_eq!(next.turn.model.model_id, "claude-haiku-4-5");
    assert_eq!(outcome.turn.model, next.turn.model);
    let recorded = env.other_connection().turn(next.turn.id).unwrap();
    assert_eq!(recorded.model, next.turn.model);
    assert_eq!(server.requests()[1].json()["model"], "claude-haiku-4-5");
    assert!(
        env.runtime
            .thread_default_model(thread)
            .await
            .unwrap()
            .follows()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_queued_turn_uses_the_new_effort_for_its_explicit_model() {
    let server = TestServer::start().await;
    let release = Arc::new(Notify::new());
    let env = Env::new(&server).await;
    server.always(
        "GET",
        "/v1/models",
        listing(vec![listed_thinking(
            "claude-opus-5-5",
            32_000,
            &["low", "high"],
        )]),
    );
    server.side(
        |request| is_title_request(request) || is_turn_summary_request(request),
        answer("Auxiliar"),
    );
    server.reply(answer_after("Primeira", &release));
    server.reply(answer("Segunda"));
    let opened = env.runtime.open_workspace(env.project()).await.unwrap();
    let model = ModelSpec::new("anthropic", "claude-opus-5-5");
    let mut first = env
        .runtime
        .start_thread(
            opened.opened.checkout.id,
            Prompt::text("Oi")
                .with_model("anthropic/claude-opus-5-5[effort=high]".parse().unwrap()),
        )
        .await
        .unwrap();
    let thread = first.thread();
    next(&mut first).await;
    env.runtime
        .prompt_thread(thread, Prompt::text("Na fila"))
        .await
        .unwrap()
        .queued()
        .unwrap();
    env.runtime
        .set_model_effort(thread, &model, Some(Effort::Low))
        .await
        .unwrap();

    release.notify_one();
    let (_, outcome) = finish(first).await;

    assert_eq!(outcome.turn.model.provider_id, "anthropic");
    assert_eq!(outcome.turn.model.model_id, "claude-opus-5-5");
    assert_eq!(outcome.turn.model.effort, Some(Effort::Low));
    let requests = server.requests();
    assert_eq!(requests[0].json()["output_config"]["effort"], "high");
    assert_eq!(requests[1].json()["output_config"]["effort"], "low");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_invalid_default_fails_the_queued_turn_without_leaving_it_pending() {
    let server = TestServer::start().await;
    let release = Arc::new(Notify::new());
    let env = Env::new(&server).await;
    server.side(
        |request| is_title_request(request) || is_turn_summary_request(request),
        answer("Auxiliar"),
    );
    server.reply(answer_after("Primeira", &release));
    let mut first = env.start("Oi").await;
    let thread = first.thread();
    next(&mut first).await;
    env.runtime.use_default_model(thread).await.unwrap();
    env.runtime
        .prompt_thread(thread, Prompt::text("Na fila"))
        .await
        .unwrap()
        .queued()
        .unwrap();
    std::fs::write(
        env.runtime.instance().settings(),
        r#"{"model":"inexistente/modelo"}"#,
    )
    .unwrap();

    release.notify_one();
    let (_, outcome) = finish(first).await;

    assert!(matches!(outcome.turn.state, TurnState::Failed {
        category: FailureCategory::InvalidRequest, ref message, ..
    } if message.contains("inexistente")));
    let db = env.other_connection();
    assert_eq!(db.open_turn(thread).unwrap(), None);
    let transcript = db.load_transcript(thread).unwrap();
    assert_eq!(
        shape(&transcript.turns[1].messages),
        [(Role::User, "Na fila".to_owned())]
    );
    assert_eq!(server.requests().len(), 1);
}

/// Um ambiente cujo runtime grava o parcial e renova a reserva a cada 20 ms.
async fn brisk(server: &TestServer) -> Env {
    Env::with(server, |options| {
        options
            .with_flush_interval(Duration::from_millis(20))
            .with_turn_lease(Duration::from_secs(30), Duration::from_millis(20))
    })
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn send_now_cancels_the_open_turn_keeping_its_partial_and_opens_one_with_the_queue_and_the_message()
 {
    let server = TestServer::start().await;
    server.reply(hanging("Olá"));
    server.reply(answer("Agora sim"));
    let env = brisk(&server).await;
    let mut first = env.start("Oi").await;
    let (thread, opened) = (first.thread(), first.turn());
    next(&mut first).await;
    let db = env.other_connection();
    eventually(&db, thread, |transcript| reply(transcript).is_some());
    let other = env.other_runtime(&server, |options| options).await;
    other
        .prompt_thread(thread, Prompt::text("Na fila"))
        .await
        .unwrap()
        .queued()
        .unwrap();

    let now = other
        .send_now(thread, Prompt::text("Pare e faça isto"))
        .await
        .unwrap()
        .started()
        .unwrap();
    let (_, outcome) = finish(now).await;
    let (_, cancelled) = finish(first).await;

    assert_ne!(outcome.turn.id, opened);
    assert_eq!(
        outcome.turn.state,
        TurnState::Completed {
            stop: StopReason::EndTurn
        }
    );
    assert_eq!(cancelled.turn.id, opened);
    assert_eq!(cancelled.turn.state, TurnState::Cancelled);
    let transcript = db.load_transcript(thread).unwrap();
    assert_eq!(transcript.turns.len(), 2);
    assert_eq!(
        shape(&common::conversation(&transcript.turns[0].messages)),
        [
            (Role::User, "Oi".to_owned()),
            (Role::Assistant, "Olá".to_owned())
        ]
    );
    assert_eq!(
        shape(&common::conversation(&transcript.turns[1].messages)),
        [
            (Role::User, "Na fila".to_owned()),
            (Role::User, "Pare e faça isto".to_owned()),
            (Role::Assistant, "Agora sim".to_owned())
        ]
    );
    assert_eq!(
        request_shape(&server.requests()[1].json()),
        pairs(&[
            ("user", "Oi"),
            ("assistant", "Olá"),
            ("user", "Na fila"),
            ("user", "Pare e faça isto"),
        ])
    );
    assert_eq!(db.queue(thread).unwrap(), []);
    assert_eq!(db.open_turn(thread).unwrap(), None);
}

#[tokio::test(flavor = "multi_thread")]
async fn send_now_on_an_idle_thread_opens_the_turn_with_the_message() {
    let server = TestServer::start().await;
    server.reply(answer("Primeira"));
    server.reply(answer("Segunda"));
    let env = Env::new(&server).await;
    let first = env.start("Oi").await;
    let thread = first.thread();
    finish(first).await;

    let now = env
        .runtime
        .send_now(thread, Prompt::text("De novo"))
        .await
        .unwrap()
        .started()
        .unwrap();
    let (_, outcome) = finish(now).await;

    assert_eq!(
        outcome.turn.state,
        TurnState::Completed {
            stop: StopReason::EndTurn
        }
    );
    let transcript = env.other_connection().load_transcript(thread).unwrap();
    assert_eq!(transcript.turns.len(), 2);
    assert_eq!(
        shape(&common::conversation(&transcript.turns[1].messages)),
        [
            (Role::User, "De novo".to_owned()),
            (Role::Assistant, "Segunda".to_owned())
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn when_the_owner_dies_the_queue_moves_again_after_its_reservation_expires() {
    let server = TestServer::start().await;
    server.reply(answer("De volta"));
    let env = Env::new(&server).await;
    let (db, thread, dead) = orphan(&env).await;
    env.runtime
        .prompt_thread(thread, Prompt::text("Ainda aí?"))
        .await
        .unwrap()
        .queued()
        .unwrap();

    env.clock.advance(30_001);
    let handle = env
        .runtime
        .prompt_thread(thread, Prompt::text("Alô?"))
        .await
        .unwrap()
        .started()
        .unwrap();
    let (events, outcome) = finish(handle).await;

    assert_eq!(
        outcome.turn.state,
        TurnState::Completed {
            stop: StopReason::EndTurn
        }
    );
    assert!(
        events.iter().any(|event| matches!(
            event,
            TurnEvent::QueueRead { messages } if shape(messages) == [(Role::User, "Alô?".to_owned())]
        )),
        "{events:?}"
    );
    let transcript = db.load_transcript(thread).unwrap();
    assert_eq!(transcript.turns.len(), 2);
    assert_eq!(transcript.turns[0].turn.id, dead);
    assert!(
        matches!(
            &transcript.turns[0].turn.state,
            TurnState::Failed { message, .. } if message == INTERRUPTED
        ),
        "{:?}",
        transcript.turns[0].turn.state
    );
    assert_eq!(transcript.turns[1].turn.id, outcome.turn.id);
    assert_eq!(
        shape(&common::conversation(&transcript.turns[1].messages)),
        [
            (Role::User, "Ainda aí?".to_owned()),
            (Role::User, "Alô?".to_owned()),
            (Role::Assistant, "De volta".to_owned())
        ]
    );
    assert_eq!(
        request_shape(&server.requests()[0].json()),
        pairs(&[
            ("user", "Oi"),
            ("assistant", "Olá"),
            ("user", "Ainda aí?"),
            ("user", "Alô?"),
        ])
    );
    assert_eq!(db.open_turn(thread).unwrap(), None);
}

/// Uma thread com um turno que um processo morto deixou aberto: reservado por outro dono até
/// 30 s depois do início, com "Olá" já gravado na resposta.
async fn orphan(env: &Env) -> (Db, ThreadId, TurnId) {
    let opened = env.runtime.open_workspace(env.project()).await.unwrap();
    let mut db = Db::open(&env.runtime.instance().database(), Arc::clone(&env.clock)).unwrap();
    let thread = db.create_thread(opened.opened.checkout.id, None).unwrap();
    let model = ModelRef {
        provider_id: "anthropic".to_owned(),
        model_id: "claude-opus-5-5".to_owned(),
        effort: None,
    };
    let (turn, _) = db
        .submit_prompt(thread.id, text_blocks("Oi"), model, thread.mutation_version)
        .unwrap()
        .turn()
        .unwrap();
    db.claim_turn(turn.id, LeaseOwnerId::new(), Duration::from_secs(30))
        .unwrap();
    let version = db.thread(thread.id).unwrap().mutation_version;
    db.append_message(turn.id, Role::Assistant, text_blocks("Olá"), version)
        .unwrap();
    (db, thread.id, turn.id)
}

#[tokio::test(flavor = "multi_thread")]
async fn cancelling_a_turn_leaves_the_queue_to_the_next_turn_and_cancelling_again_stops_that_one() {
    let server = TestServer::start().await;
    server.reply(hanging("Olá"));
    server.reply(hanging("Certo"));
    let env = Env::new(&server).await;
    let mut first = env.start("Oi").await;
    let (thread, opened) = (first.thread(), first.turn());
    next(&mut first).await;
    let other = env.other_runtime(&server, |options| options).await;
    other
        .prompt_thread(thread, Prompt::text("Depois disto"))
        .await
        .unwrap()
        .queued()
        .unwrap();

    first.cancel();
    let ended = loop {
        if let Some(TurnEvent::NextTurn { ended, .. }) = next(&mut first).await {
            break ended;
        }
    };
    assert_eq!(
        next(&mut first).await,
        Some(TurnEvent::Text {
            index: 0,
            text: "Certo".to_owned()
        })
    );
    first.cancel();
    let (_, outcome) = finish(first).await;

    assert_eq!((ended.id, ended.state), (opened, TurnState::Cancelled));
    assert_ne!(outcome.turn.id, opened);
    assert_eq!(outcome.turn.state, TurnState::Cancelled);
    let transcript = env.other_connection().load_transcript(thread).unwrap();
    assert_eq!(
        shape(&common::conversation(&transcript.turns[1].messages)),
        [
            (Role::User, "Depois disto".to_owned()),
            (Role::Assistant, "Certo".to_owned())
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn send_now_in_the_same_runtime_does_not_give_its_turn_to_the_previous_handle() {
    let server = TestServer::start().await;
    server.reply(hanging("Primeiro"));
    server.reply(hanging("Substituto"));
    let env = brisk(&server).await;
    let mut first = env.start("Oi").await;
    let thread = first.thread();
    next(&mut first).await;
    let mut now = env
        .runtime
        .send_now(thread, Prompt::text("Agora"))
        .await
        .unwrap()
        .started()
        .unwrap();
    next(&mut now).await;

    let (events, cancelled) = finish(first).await;

    assert_eq!(cancelled.turn.state, TurnState::Cancelled);
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, TurnEvent::NextTurn { .. }))
    );
    assert_eq!(
        env.other_connection()
            .open_turn(thread)
            .unwrap()
            .unwrap()
            .id,
        now.turn()
    );
    assert_eq!(server.requests().len(), 2);
    now.cancel();
    finish(now).await;
}
#[tokio::test(flavor = "multi_thread")]
async fn send_now_keeps_the_partial_that_has_not_reached_the_database_yet() {
    let server = TestServer::start().await;
    server.reply(hanging("Ainda no lote"));
    server.reply(answer("Novo turno"));
    let env = Env::with(&server, |options| {
        options
            .with_flush_interval(Duration::from_secs(3_600))
            .with_turn_lease(Duration::from_secs(30), Duration::from_millis(20))
    })
    .await;
    let mut first = env.start("Oi").await;
    let thread = first.thread();
    assert!(matches!(
        next(&mut first).await,
        Some(TurnEvent::Text { .. })
    ));
    assert!(reply(&env.other_connection().load_transcript(thread).unwrap()).is_none());
    let other = env.other_runtime(&server, |options| options).await;

    let now = other
        .send_now(thread, Prompt::text("Agora"))
        .await
        .unwrap()
        .started()
        .unwrap();
    finish(now).await;
    let (_, cancelled) = finish(first).await;

    assert_eq!(cancelled.turn.state, TurnState::Cancelled);
    let transcript = env.other_connection().load_transcript(thread).unwrap();
    assert_eq!(
        shape(&common::conversation(&transcript.turns[0].messages)),
        [
            (Role::User, "Oi".to_owned()),
            (Role::Assistant, "Ainda no lote".to_owned())
        ]
    );
    assert_eq!(
        request_shape(&server.requests()[1].json()),
        pairs(&[
            ("user", "Oi"),
            ("assistant", "Ainda no lote"),
            ("user", "Agora")
        ])
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_adopted_turn_stays_reserved_while_its_model_is_prepared() {
    let server = TestServer::start().await;
    server.reply(answer("De volta"));
    let env = Env::new(&server).await;
    let (mut db, thread, _dead) = orphan(&env).await;
    env.runtime.use_default_model(thread).await.unwrap();
    std::fs::write(
        env.runtime.instance().settings(),
        r#"{"model":"anthropic/claude-haiku-4-5"}"#,
    )
    .unwrap();
    // Uma mensagem na fila do turno órfão: encerrá-lo abre o sucessor, que quem encerra assume.
    let version = db.thread(thread).unwrap().mutation_version;
    let model = ModelRef {
        provider_id: "anthropic".to_owned(),
        model_id: "claude-opus-5-5".to_owned(),
        effort: None,
    };
    db.submit_prompt(thread, text_blocks("Ainda aí?"), model, version)
        .unwrap()
        .queued()
        .unwrap();
    // O catálogo fica suspenso: preparar o modelo do sucessor leva mais que o prazo da reserva.
    let release = Arc::new(Notify::new());
    let mut catalog = listing(vec![listed("claude-haiku-4-5", 32_000)]);
    catalog.body.insert(0, Piece::Wait(Arc::clone(&release)));
    server.always("GET", "/v1/models", catalog);
    env.clock.advance(30_001);
    let taker = env
        .other_runtime(&server, |options| {
            options.with_turn_lease(Duration::from_secs(30), Duration::from_millis(20))
        })
        .await;

    let adopt = tokio::spawn({
        let taker = taker.clone();
        async move { taker.prompt_thread(thread, Prompt::text("Alô?")).await }
    });
    tokio::time::timeout(common::PATIENCE, async {
        while server.fixed_requests().is_empty() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("o trama não pediu o catálogo");
    env.clock.advance(30_001);
    let successor = db.open_turn(thread).unwrap().unwrap();
    // Sem a reserva segurada durante a preparação, ela vence aqui e outro processo encerra o
    // turno; com ela, a renovação o mantém vivo até a preparação terminar.
    let kept = tokio::time::timeout(common::PATIENCE, async {
        loop {
            let lease = db.turn_lease(successor.id).unwrap().unwrap();
            if lease.expires_at > env.clock.now() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    assert!(
        kept.is_ok(),
        "a reserva do sucessor assumido venceu durante a preparação do modelo"
    );
    assert!(
        env.runtime
            .close_expired_turn(thread)
            .await
            .unwrap()
            .is_none(),
        "outro processo encerrou o sucessor assumido"
    );

    release.notify_one();
    let sent = adopt.await.unwrap().unwrap();
    let (_, outcome) = finish(sent.started().unwrap()).await;

    assert_eq!(outcome.turn.id, successor.id);
    assert_eq!(outcome.turn.model.model_id, "claude-haiku-4-5");
    assert_eq!(server.requests()[0].json()["model"], "claude-haiku-4-5");
    assert_eq!(
        outcome.turn.state,
        TurnState::Completed {
            stop: StopReason::EndTurn
        }
    );
    let transcript = db.load_transcript(thread).unwrap();
    assert_eq!(
        shape(&common::conversation(&transcript.turns[1].messages)),
        [
            (Role::User, "Ainda aí?".to_owned()),
            (Role::User, "Alô?".to_owned()),
            (Role::Assistant, "De volta".to_owned())
        ]
    );
}
