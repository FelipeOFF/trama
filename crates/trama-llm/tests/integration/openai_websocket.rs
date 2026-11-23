//! A Responses da `OpenAI` por WebSocket: o `response.create`, os mesmos eventos do SSE, o fallback
//! para SSE, o reaproveitamento da conexão por thread e quando o WebSocket é pulado (F23).

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::sync::Arc;
use std::time::Duration;

use common::anthropic::{failed, text};
use common::openai::{
    MODEL, api_error, completed, created, event, function_call_item, function_call_json, in_thread,
    message_item, message_json, provider, reasoning_item, reasoning_json, usage, usage_json,
    websocket_provider,
};
use common::{
    Heard, MemoryKey, Reply, TestServer, Unopened, WsEnding, WsFrame, WsReply, collect,
    collect_within, next,
};
use serde_json::json;
use trama_core::{FailureCategory, Purpose, StopReason, ThreadId};
use trama_llm::credentials::Credentials;
use trama_llm::{
    CancellationToken, EventStream, OpenAi, Outcome, Provider, Request, RetryPolicy, StreamEnd,
    StreamEvent,
};

/// O que um caso roteiriza no servidor.
type Script = Box<dyn Fn(&TestServer)>;

/// O que um caso muda no provider.
type Configure = Box<dyn Fn(OpenAi) -> OpenAi>;

/// Uma resposta curta: o texto e o fim.
fn short_answer(id: &str, text: &str) -> String {
    created(id)
        + &message_item(0, "msg_1", &[text])
        + &completed(
            id,
            json!([message_json("msg_1", text)]),
            usage_json(3, 0, 2),
        )
}

/// Os eventos da resposta curta.
fn short_events(id: &str, answer: &str) -> Vec<StreamEvent> {
    vec![
        StreamEvent::MessageStart { id: id.to_owned() },
        StreamEvent::Text {
            index: 0,
            text: answer.to_owned(),
        },
        StreamEvent::Usage(usage(3, 2, 0)),
        StreamEvent::End(StreamEnd {
            outcome: Outcome::Completed {
                stop: StopReason::EndTurn,
            },
            content: vec![text(answer)],
            usage: Some(usage(3, 2, 0)),
            attempts: vec![usage(3, 2, 0)],
        }),
    ]
}

/// Um request de uma mensagem na thread, pelo provider.
fn ask_in(provider: &OpenAi, thread: ThreadId, text: &str) -> EventStream {
    provider.stream(in_thread(thread, text), CancellationToken::new())
}

/// Quantos pedidos de cada transporte chegaram: (WebSocket, SSE).
fn transports(server: &TestServer) -> (usize, usize) {
    let requests = server.requests();
    let websocket = requests
        .iter()
        .filter(|request| request.method == "GET")
        .count();
    (websocket, requests.len() - websocket)
}

#[tokio::test]
async fn in_a_thread_the_request_goes_over_the_websocket_as_response_create_without_stream() {
    let server = TestServer::start().await;
    server.websocket(WsReply::events(
        &(created("resp_1") + &completed("resp_1", json!([]), usage_json(1, 0, 1))),
    ));

    let events = collect(
        websocket_provider(&server)
            .stream(in_thread(ThreadId::new(), "Oi"), CancellationToken::new()),
    )
    .await;

    let Some(StreamEvent::End(end)) = events.last() else {
        panic!("o stream não terminou com o fim: {events:?}");
    };
    assert_eq!(
        end.outcome,
        Outcome::Completed {
            stop: StopReason::EndTurn
        }
    );
    let requests = server.requests();
    assert_eq!(requests.len(), 1, "só o pedido de WebSocket: {requests:?}");
    assert_eq!(requests[0].method, "GET");
    assert_eq!(requests[0].path, "/responses");
    assert_eq!(
        requests[0].header("authorization"),
        Some("Bearer chave-de-teste")
    );
    assert_eq!(
        server.heard(),
        [(
            0,
            Heard::Message(json!({
                "type": "response.create",
                "model": MODEL,
                "input": [{ "type": "message", "role": "user", "content": "Oi" }],
                "max_output_tokens": 1024,
                "store": false,
                "include": ["reasoning.encrypted_content"]
            }))
        )]
    );
}

#[tokio::test]
async fn the_websocket_gives_the_same_events_as_the_sse_for_the_same_script() {
    let script = created("resp_1")
        + &reasoning_item(
            0,
            "rs_1",
            &[&["Vou ler", " o README"]],
            Some("gAAAA-cifrado"),
        )
        + &message_item(1, "msg_1", &["Lendo", "…"])
        + &function_call_item(2, "call_1", "read", &["{\"pa", "th\": \"README.md\"}"])
        + &completed(
            "resp_1",
            json!([
                reasoning_json("rs_1", &["Vou ler o README"], Some("gAAAA-cifrado")),
                message_json("msg_1", "Lendo…"),
                function_call_json("fc_call_1", "call_1", "read", "{\"path\": \"README.md\"}")
            ]),
            usage_json(20, 4, 9),
        );
    let server = TestServer::start().await;
    server.reply(Reply::sse(script.clone()));
    server.websocket(WsReply::events(&script));
    let provider = websocket_provider(&server);
    let without_thread = Request {
        thread: None,
        ..in_thread(ThreadId::new(), "Leia o README")
    };

    let over_sse = collect(provider.stream(without_thread, CancellationToken::new())).await;
    let over_websocket = collect(provider.stream(
        in_thread(ThreadId::new(), "Leia o README"),
        CancellationToken::new(),
    ))
    .await;

    assert_eq!(over_websocket, over_sse);
    assert_eq!(
        server.heard().len(),
        1,
        "o segundo request foi pelo WebSocket"
    );
    assert!(
        matches!(
            over_websocket.last(),
            Some(StreamEvent::End(end)) if end.outcome == Outcome::Completed { stop: StopReason::ToolUse }
        ),
        "{over_websocket:?}"
    );
}

#[tokio::test]
async fn a_websocket_failure_before_the_first_event_sends_the_same_request_over_sse() {
    let body = json!({
        "model": MODEL,
        "input": [{ "type": "message", "role": "user", "content": "Oi" }],
        "max_output_tokens": 1024,
        "stream": true,
        "store": false,
        "include": ["reasoning.encrypted_content"]
    });
    let limit = event(json!({
        "type": "error",
        "error": {
            "type": "invalid_request_error",
            "code": "websocket_connection_limit_reached",
            "message": "Too many connections"
        }
    }));
    let cases: Vec<(&str, Script)> = vec![
        (
            "pedido de conexão recusado",
            Box::new(|server| server.refuse_websocket(Reply::text(503, "sem WebSocket"))),
        ),
        (
            "conexão fechada antes do primeiro evento",
            Box::new(|server| server.websocket(WsReply::events("").ending(WsEnding::Close))),
        ),
        (
            "frame binário",
            Box::new(|server| {
                server.websocket(WsReply::events("").then(WsFrame::Binary(vec![1, 2, 3])));
            }),
        ),
        (
            "evento de erro",
            Box::new(move |server| server.websocket(WsReply::events(&limit))),
        ),
    ];
    for (case, script) in cases {
        let server = TestServer::start().await;
        script(&server);
        server.reply(Reply::sse(short_answer("resp_1", "Oi!")));

        let events = collect(ask_in(&websocket_provider(&server), ThreadId::new(), "Oi")).await;

        assert_eq!(events, short_events("resp_1", "Oi!"), "{case}");
        assert_eq!(transports(&server), (1, 1), "{case}");
        let sse = server.requests().pop().unwrap();
        assert_eq!(
            (sse.method.as_str(), sse.path.as_str()),
            ("POST", "/responses"),
            "{case}"
        );
        assert_eq!(sse.json(), body, "{case}");
    }
}

#[tokio::test]
async fn after_a_fallback_the_next_request_tries_the_websocket_again() {
    let server = TestServer::start().await;
    let provider = websocket_provider(&server);
    let thread = ThreadId::new();
    server.refuse_websocket(Reply::text(503, "sem WebSocket"));
    server.reply(Reply::sse(short_answer("resp_1", "Oi!")));
    collect(ask_in(&provider, thread, "Oi")).await;
    server.websocket(WsReply::events(&short_answer("resp_2", "De novo!")));

    let events = collect(ask_in(&provider, thread, "De novo")).await;

    assert_eq!(events, short_events("resp_2", "De novo!"));
    assert_eq!(transports(&server), (2, 1));
}

#[tokio::test]
async fn a_credential_refused_by_the_websocket_ends_in_authentication_without_sse() {
    let refusal = api_error(401, Some("authentication_error"), None, "Incorrect API key");
    let rejected = event(json!({
        "type": "error",
        "error": { "type": "authentication_error", "code": null, "message": "Incorrect API key" }
    }));
    let cases: Vec<(&str, Script, Option<u16>)> = vec![
        (
            "pedido de conexão recusado",
            Box::new(move |server| server.refuse_websocket(refusal.clone())),
            Some(401),
        ),
        (
            "evento de erro",
            Box::new(move |server| server.websocket(WsReply::events(&rejected))),
            None,
        ),
    ];
    for (case, script, status) in cases {
        let server = TestServer::start().await;
        script(&server);

        let events = collect(ask_in(&websocket_provider(&server), ThreadId::new(), "Oi")).await;

        let (failure, _) = failed(&events);
        assert_eq!(failure.category, FailureCategory::Authentication, "{case}");
        assert_eq!(failure.status, status, "{case}");
        assert_eq!(failure.message, "Incorrect API key", "{case}");
        assert_eq!(transports(&server), (1, 0), "{case}");
    }
}

#[tokio::test]
async fn without_a_key_the_thread_ends_in_authentication_without_opening_anything() {
    let server = TestServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let provider =
        OpenAi::from_credentials(Arc::new(Credentials::new(dir.path(), MemoryKey::empty())))
            .with_base_url(server.base_url())
            .with_websocket_url(server.ws_url("/responses"));

    let events = collect(ask_in(&provider, ThreadId::new(), "Oi")).await;

    assert_eq!(failed(&events).0.category, FailureCategory::Authentication);
    assert_eq!(transports(&server), (0, 0));
}

/// As conexões em que cada mensagem chegou, na ordem.
fn connections_of_messages(server: &TestServer) -> Vec<usize> {
    server
        .heard()
        .into_iter()
        .filter_map(|(connection, heard)| matches!(heard, Heard::Message(_)).then_some(connection))
        .collect()
}

#[tokio::test]
async fn the_same_thread_reuses_the_connection_and_another_thread_opens_its_own() {
    let server = TestServer::start().await;
    let provider = websocket_provider(&server);
    let (first, second) = (ThreadId::new(), ThreadId::new());
    for id in ["resp_1", "resp_2", "resp_3", "resp_4"] {
        server.websocket(WsReply::events(&short_answer(id, "Oi!")));
    }

    for (thread, id) in [
        (first, "resp_1"),
        (first, "resp_2"),
        (second, "resp_3"),
        (first, "resp_4"),
    ] {
        let events = collect(ask_in(&provider, thread, "Oi")).await;
        assert_eq!(events, short_events(id, "Oi!"));
    }

    assert_eq!(transports(&server), (2, 0));
    assert_eq!(connections_of_messages(&server), [0, 0, 1, 0]);
}

#[tokio::test]
async fn a_reused_connection_that_fails_before_the_first_event_is_replaced_by_a_new_websocket() {
    let rejected = event(json!({
        "type": "error",
        "error": {
            "type": "invalid_request_error",
            "code": "previous_response_not_found",
            "message": "Previous response not found"
        }
    }));
    let cases: Vec<(&str, Script, Vec<usize>)> = vec![
        (
            "evento de erro na conexão reaproveitada",
            Box::new(move |server| {
                server.websocket(WsReply::events(&short_answer("resp_1", "Oi!")));
                server.websocket(WsReply::events(&rejected));
                server.websocket(WsReply::events(&short_answer("resp_2", "De novo!")));
            }),
            vec![0, 0, 1],
        ),
        (
            "conexão reaproveitada que o servidor fechou",
            Box::new(|server| {
                server.websocket(
                    WsReply::events(&short_answer("resp_1", "Oi!")).ending(WsEnding::Close),
                );
                server.websocket(WsReply::events(&short_answer("resp_2", "De novo!")));
            }),
            vec![0, 1],
        ),
    ];
    for (case, script, connections) in cases {
        let server = TestServer::start().await;
        script(&server);
        let provider = websocket_provider(&server);
        let thread = ThreadId::new();
        collect(ask_in(&provider, thread, "Oi")).await;

        let events = collect(ask_in(&provider, thread, "De novo")).await;

        assert_eq!(events, short_events("resp_2", "De novo!"), "{case}");
        assert_eq!(transports(&server), (2, 0), "{case}");
        assert_eq!(connections_of_messages(&server), connections, "{case}");
    }
}

#[tokio::test]
async fn the_websocket_is_skipped_for_summaries_commit_messages_the_variable_and_without_it() {
    let disabled = |value: &'static str| {
        move |name: &str| (name == "TRAMA_DISABLE_OPENAI_WEBSOCKET").then(|| value.to_owned())
    };
    let cases: Vec<(&str, Purpose, Configure)> = vec![
        (
            "resumo",
            Purpose::CompactionSummary,
            Box::new(|provider| provider),
        ),
        (
            "mensagem de commit",
            Purpose::CommitMessage,
            Box::new(|provider| provider),
        ),
        (
            "variável com valor",
            Purpose::Conversation,
            Box::new(move |provider| provider.with_env(disabled("1"))),
        ),
        (
            "variável vazia",
            Purpose::Conversation,
            Box::new(move |provider| provider.with_env(disabled(""))),
        ),
        (
            "provider sem WebSocket",
            Purpose::Conversation,
            Box::new(OpenAi::without_websocket),
        ),
    ];
    for (case, purpose, configure) in cases {
        let server = TestServer::start().await;
        server.reply(Reply::sse(short_answer("resp_1", "Oi!")));
        server.websocket(WsReply::events(&short_answer("resp_ws", "Oi!")));
        let request = Request {
            purpose,
            ..in_thread(ThreadId::new(), "Oi")
        };

        let provider = configure(websocket_provider(&server));
        let events = collect(provider.stream(request, CancellationToken::new())).await;

        assert_eq!(events, short_events("resp_1", "Oi!"), "{case}");
        assert_eq!(transports(&server), (0, 1), "{case}");
    }
}

#[tokio::test]
async fn other_variables_do_not_turn_the_websocket_off() {
    let server = TestServer::start().await;
    server.websocket(WsReply::events(&short_answer("resp_1", "Oi!")));
    let provider = websocket_provider(&server)
        .with_env(|name| (name != "TRAMA_DISABLE_OPENAI_WEBSOCKET").then(|| "1".to_owned()));

    collect(ask_in(&provider, ThreadId::new(), "Oi")).await;

    assert_eq!(transports(&server), (1, 0));
}

#[tokio::test]
async fn a_cut_after_the_first_event_fails_the_attempt_without_sse() {
    let server = TestServer::start().await;
    server.websocket(
        WsReply::events(&(created("resp_1") + &message_item(0, "msg_1", &["Começo"])))
            .ending(WsEnding::Close),
    );
    let thread = ThreadId::new();
    let provider = websocket_provider(&server);

    let events = collect(ask_in(&provider, thread, "Oi")).await;

    let (failure, end) = failed(&events);
    assert_eq!(failure.category, FailureCategory::Network);
    assert_eq!(end.content, [text("Começo")]);
    assert_eq!(transports(&server), (1, 0));

    // A conexão da resposta que falhou não volta para a thread.
    server.websocket(WsReply::events(&short_answer("resp_2", "De novo!")));
    let events = collect(ask_in(&provider, thread, "De novo")).await;
    assert_eq!(events, short_events("resp_2", "De novo!"));
    assert_eq!(transports(&server), (2, 0));
}

#[tokio::test]
async fn cancelling_drops_the_connection_and_the_thread_opens_a_new_one() {
    let server = TestServer::start().await;
    server.websocket(WsReply::events(&created("resp_1")));
    let thread = ThreadId::new();
    let provider = websocket_provider(&server);
    let cancel = CancellationToken::new();
    let mut stream = provider.stream(in_thread(thread, "Oi"), cancel.clone());
    assert_eq!(
        next(&mut stream).await,
        Some(StreamEvent::MessageStart {
            id: "resp_1".to_owned()
        })
    );

    cancel.cancel();
    let rest = collect(stream).await;

    assert!(
        matches!(rest.as_slice(), [StreamEvent::End(end)] if end.outcome == Outcome::Cancelled),
        "{rest:?}"
    );
    server.websocket(WsReply::events(&short_answer("resp_2", "De novo!")));
    let events = collect(ask_in(&provider, thread, "De novo")).await;
    assert_eq!(events, short_events("resp_2", "De novo!"));
    assert_eq!(transports(&server), (2, 0));
    assert!(
        server.heard().contains(&(0, Heard::Closed)),
        "{:?}",
        server.heard()
    );
}

/// Passa o relógio do tokio adiante sem esperar; o resto do teste corre no tempo real.
async fn pass(duration: Duration) {
    tokio::time::pause();
    tokio::time::advance(duration).await;
    tokio::time::resume();
}

#[tokio::test]
async fn a_connection_left_unused_for_900_seconds_is_closed_and_not_reused() {
    let server = TestServer::start().await;
    for id in ["resp_1", "resp_2", "resp_3"] {
        server.websocket(WsReply::events(&short_answer(id, "Oi!")));
    }
    let thread = ThreadId::new();
    let provider = websocket_provider(&server);

    collect(ask_in(&provider, thread, "Oi")).await;
    pass(Duration::from_secs(899)).await;
    collect(ask_in(&provider, thread, "Oi")).await;
    pass(Duration::from_secs(900)).await;
    let events = collect(ask_in(&provider, thread, "Oi")).await;

    assert_eq!(events, short_events("resp_3", "Oi!"));
    assert_eq!(connections_of_messages(&server), [0, 0, 1]);
    assert!(
        server.heard().contains(&(0, Heard::Closed)),
        "{:?}",
        server.heard()
    );
}

#[tokio::test]
async fn the_expired_connection_of_a_thread_that_went_quiet_is_closed_by_the_next_answer() {
    let server = TestServer::start().await;
    for id in ["resp_1", "resp_2"] {
        server.websocket(WsReply::events(&short_answer(id, "Oi!")));
    }
    let provider = websocket_provider(&server);

    collect(ask_in(&provider, ThreadId::new(), "Oi")).await;
    pass(Duration::from_secs(900)).await;
    collect(ask_in(&provider, ThreadId::new(), "Oi")).await;

    let closed = || server.heard().contains(&(0, Heard::Closed));
    tokio::time::timeout(common::PATIENCE, async {
        while !closed() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("a conexão vencida não fechou: {:?}", server.heard()));
}

/// Espera, no tempo real, o servidor ouvir o heartbeat.
async fn heartbeat_heard(server: &TestServer) {
    let pinged = || server.heard().contains(&(0, Heard::Ping));
    tokio::time::timeout(common::PATIENCE, async {
        while !pinged() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("o heartbeat não chegou: {:?}", server.heard()));
}

#[tokio::test]
async fn after_180_seconds_without_traffic_a_heartbeat_goes_and_the_answer_keeps_the_stream() {
    let server = TestServer::start().await;
    let rest = message_item(0, "msg_1", &["Oi!"])
        + &completed(
            "resp_1",
            json!([message_json("msg_1", "Oi!")]),
            usage_json(3, 0, 2),
        );
    let mut reply = WsReply::events(&created("resp_1")).then(WsFrame::AwaitPing);
    reply.frames.extend(WsReply::events(&rest).frames);
    server.websocket(reply);
    let mut stream = ask_in(&websocket_provider(&server), ThreadId::new(), "Oi");
    assert_eq!(
        next(&mut stream).await,
        Some(StreamEvent::MessageStart {
            id: "resp_1".to_owned()
        })
    );

    pass(Duration::from_secs(179)).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(
        !server.heard().contains(&(0, Heard::Ping)),
        "heartbeat antes da hora"
    );
    pass(Duration::from_secs(1)).await;
    heartbeat_heard(&server).await;
    let rest = collect(stream).await;

    assert_eq!(rest, short_events("resp_1", "Oi!")[1..]);
}

#[tokio::test]
async fn a_heartbeat_without_an_answer_in_15_seconds_fails_the_attempt() {
    let server = TestServer::start().await;
    server.websocket(WsReply::events(&created("resp_1")).ending(WsEnding::IgnorePing));
    let mut stream = ask_in(&websocket_provider(&server), ThreadId::new(), "Oi");
    next(&mut stream).await;

    pass(Duration::from_secs(180)).await;
    heartbeat_heard(&server).await;
    pass(Duration::from_secs(14)).await;
    let early = tokio::time::timeout(Duration::from_millis(50), stream.next()).await;
    assert!(
        early.is_err(),
        "o stream terminou antes do prazo: {early:?}"
    );
    pass(Duration::from_secs(1)).await;
    let rest = collect(stream).await;

    let (failure, _) = failed(&rest);
    assert_eq!(failure.category, FailureCategory::Network);
    assert_eq!(
        failure.message,
        "o WebSocket da OpenAI não respondeu ao heartbeat em 15 s, depois de 180 s sem tráfego"
    );
    assert_eq!(transports(&server), (1, 0));
}

#[tokio::test]
async fn a_websocket_that_does_not_connect_in_time_falls_back_to_sse() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(short_answer("resp_1", "Oi!")));
    let unopened = Unopened::start().await;
    let provider = provider(&server)
        .with_connect_timeout(Duration::from_millis(300))
        .without_websocket()
        .with_websocket_url(format!("ws://{}/responses", unopened.addr))
        .with_env(|_| None);

    let events = collect_within(ask_in(&provider, ThreadId::new(), "Oi"), common::PATIENCE).await;

    assert_eq!(events, short_events("resp_1", "Oi!"));
    assert_eq!(transports(&server), (0, 1));
}

#[tokio::test]
async fn a_retry_after_a_cut_in_the_middle_goes_over_the_websocket_again() {
    let server = TestServer::start().await;
    server.websocket(WsReply::events(&created("resp_1")).ending(WsEnding::Close));
    server.websocket(WsReply::events(&short_answer("resp_2", "Oi!")));
    let provider = websocket_provider(&server).with_retry(RetryPolicy {
        network_delay: Duration::from_millis(1),
        jitter: 0.0,
        ..RetryPolicy::default()
    });

    let events = collect(ask_in(&provider, ThreadId::new(), "Oi")).await;

    assert!(
        matches!(
            &events[..2],
            [
                StreamEvent::MessageStart { .. },
                StreamEvent::Retrying { attempt: 1, .. }
            ]
        ),
        "{events:?}"
    );
    assert_eq!(events[2..], short_events("resp_2", "Oi!"));
    assert_eq!(transports(&server), (2, 0));
}
