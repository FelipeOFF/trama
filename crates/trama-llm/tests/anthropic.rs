//! O provider Anthropic pela Messages API em SSE, contra o servidor local de teste.

mod common;

use common::anthropic::{
    MODEL, ask, block_start, block_stop, delta, failed, message_end, message_start, provider, text,
    text_block, usage,
};
use common::{Ending, Reply, TestServer, blocks, collect, message, next, sse};
use serde_json::json;
use trama_core::external::{
    ExternalBlock, ExternalContent, ExternalMessage, ExternalSession, ExternalToolCall,
    MessageKind, ToolCallSection, ToolCallStatus,
};
use trama_core::{ContentBlock, FailureCategory, Reasoning, Role, StopReason, TokenUsage};
use trama_llm::{CancellationToken, Outcome, Provider, Request, StreamEnd, StreamEvent};

#[tokio::test]
async fn a_text_reply_arrives_in_pieces_and_completes_with_the_stop_reason_and_usage() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(
        message_start("msg_1", 12)
            + &text_block(0, &["Olá", ", mundo"])
            + &message_end("end_turn", 7),
    ));

    let events = collect(ask(&server, "Oi")).await;

    assert_eq!(
        events,
        [
            StreamEvent::MessageStart {
                id: "msg_1".to_owned()
            },
            StreamEvent::Usage(usage(12, 1)),
            StreamEvent::Text {
                index: 0,
                text: "Olá".to_owned()
            },
            StreamEvent::Text {
                index: 0,
                text: ", mundo".to_owned()
            },
            StreamEvent::Usage(usage(12, 7)),
            StreamEvent::End(StreamEnd {
                outcome: Outcome::Completed {
                    stop: StopReason::EndTurn
                },
                content: vec![text("Olá, mundo")],
                usage: Some(usage(12, 7)),
            }),
        ]
    );
}

#[tokio::test]
async fn the_request_goes_to_the_base_url_with_the_key_the_version_and_a_streaming_body() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(
        message_start("msg_1", 12) + &message_end("end_turn", 1),
    ));
    let mut request = Request::new(
        MODEL,
        vec![
            message(Role::User, "Oi"),
            message(Role::Assistant, "Olá!"),
            message(Role::System, "Responda em uma linha."),
            message(Role::User, "Tudo bem?"),
        ],
        2048,
    );
    request.system = Some("Você é o Trama.".to_owned());

    collect(provider(&server).stream(request, CancellationToken::new())).await;

    let requests = server.requests();
    assert_eq!(requests.len(), 1);
    let sent = &requests[0];
    assert_eq!(sent.method, "POST");
    assert_eq!(sent.path, "/v1/messages");
    assert_eq!(sent.header("x-api-key"), Some("chave-de-teste"));
    assert_eq!(sent.header("anthropic-version"), Some("2023-06-01"));
    assert_eq!(sent.header("content-type"), Some("application/json"));
    assert_eq!(
        sent.json(),
        json!({
            "model": MODEL,
            "max_tokens": 2048,
            "stream": true,
            "system": "Você é o Trama.\n\nResponda em uma linha.",
            "messages": [
                { "role": "user", "content": [{ "type": "text", "text": "Oi" }] },
                { "role": "assistant", "content": [{ "type": "text", "text": "Olá!" }] },
                { "role": "user", "content": [{ "type": "text", "text": "Tudo bem?" }] },
            ]
        })
    );
}

#[tokio::test]
async fn the_turn_of_an_external_agent_goes_to_the_api_as_text() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(
        message_start("msg_1", 12) + &message_end("end_turn", 1),
    ));
    let agent_message = |kind, message_id: &str, text: &str| {
        ContentBlock::External(ExternalBlock::Message(ExternalMessage {
            kind,
            message_id: message_id.to_owned(),
            content: vec![ExternalContent::Text {
                text: text.to_owned(),
            }],
        }))
    };
    let card = ExternalToolCall {
        title: Some("Lendo src/main.rs".to_owned()),
        status: ToolCallStatus::Completed,
        raw_input: Some(json!({ "path": "src/main.rs" })),
        sections: vec![ToolCallSection::Content(ExternalContent::Text {
            text: "fn main() {}".to_owned(),
        })],
        ..ExternalToolCall::new("toolu_1")
    };
    let request = Request::new(
        MODEL,
        vec![
            message(Role::User, "Leia o main"),
            blocks(
                Role::Assistant,
                vec![
                    agent_message(MessageKind::Thought, "m1", "Vou abrir o arquivo."),
                    agent_message(MessageKind::Agent, "m1", "Vou ler."),
                    ContentBlock::External(ExternalBlock::ToolCall(card)),
                    ContentBlock::External(ExternalBlock::Session(ExternalSession::default())),
                ],
            ),
            message(Role::User, "E agora?"),
        ],
        1024,
    );

    collect(provider(&server).stream(request, CancellationToken::new())).await;

    assert_eq!(
        server.requests()[0].json()["messages"][1],
        json!({
            "role": "assistant",
            "content": [{
                "type": "text",
                "text": "Vou ler.\n\nTool call: Lendo src/main.rs (concluída)\nEntrada:\n```json\n{\n  \"path\": \"src/main.rs\"\n}\n```\nSaída:\n```\nfn main() {}\n```"
            }]
        })
    );
}

#[tokio::test]
async fn thinking_arrives_in_pieces_and_closes_with_its_signature() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(
        message_start("msg_1", 30)
            + &block_start(0, json!({ "type": "thinking", "thinking": "", "signature": "" }))
            + &delta(0, json!({ "type": "thinking_delta", "thinking": "Penso" }))
            + &delta(0, json!({ "type": "thinking_delta", "thinking": ", logo existo" }))
            + &delta(0, json!({ "type": "signature_delta", "signature": "assinatura-1" }))
            + &block_stop(0)
            + &text_block(1, &["Existo."])
            // Com `display: "omitted"`, o raciocínio vem sem texto, só com a assinatura.
            + &block_start(2, json!({ "type": "thinking", "thinking": "", "signature": "" }))
            + &delta(2, json!({ "type": "thinking_delta", "thinking": "" }))
            + &delta(2, json!({ "type": "signature_delta", "signature": "assinatura-2" }))
            + &block_stop(2)
            + &message_end("end_turn", 40),
    ));

    let events = collect(ask(&server, "Você existe?")).await;

    let signed = |thinking: &str, signature: &str| Reasoning::Anthropic {
        thinking: thinking.to_owned(),
        signature: signature.to_owned(),
    };
    assert_eq!(
        events,
        [
            StreamEvent::MessageStart {
                id: "msg_1".to_owned()
            },
            StreamEvent::Usage(usage(30, 1)),
            StreamEvent::Thinking {
                index: 0,
                text: "Penso".to_owned()
            },
            StreamEvent::Thinking {
                index: 0,
                text: ", logo existo".to_owned()
            },
            StreamEvent::ThinkingDone {
                index: 0,
                reasoning: signed("Penso, logo existo", "assinatura-1")
            },
            StreamEvent::Text {
                index: 1,
                text: "Existo.".to_owned()
            },
            StreamEvent::ThinkingDone {
                index: 2,
                reasoning: signed("", "assinatura-2")
            },
            StreamEvent::Usage(usage(30, 40)),
            StreamEvent::End(StreamEnd {
                outcome: Outcome::Completed {
                    stop: StopReason::EndTurn
                },
                content: vec![
                    ContentBlock::Thinking(signed("Penso, logo existo", "assinatura-1")),
                    text("Existo."),
                    ContentBlock::Thinking(signed("", "assinatura-2")),
                ],
                usage: Some(usage(30, 40)),
            }),
        ]
    );
}

#[tokio::test]
async fn events_cut_into_network_pieces_of_any_size_arrive_whole_and_pings_are_skipped() {
    let script = message_start("msg_1", 5)
        + &sse("ping", json!({ "type": "ping" }))
        + &text_block(0, &["Fio 🧵 da ", "meada, ação"])
        + &sse("ping", json!({ "type": "ping" }))
        // Um tipo de evento que a API venha a criar não interrompe o stream.
        + &sse("content_block_flourish", json!({ "type": "content_block_flourish", "index": 0 }))
        + &message_end("end_turn", 3);
    let crlf = script.replace('\n', "\r\n");
    let replies = [
        Reply::sse(script.clone()).in_pieces(1),
        Reply::sse(script.clone()).in_pieces(2),
        Reply::sse(script.clone()).in_pieces(3),
        Reply::sse(script.clone()).in_pieces(7),
        Reply::sse(script.clone()).in_pieces(64),
        Reply::sse(crlf.clone()).in_pieces(1),
        Reply::sse(crlf).in_pieces(5),
    ];
    let server = TestServer::start().await;

    for reply in replies {
        let pieces = reply.body.len();
        server.reply(reply);
        let events = collect(ask(&server, "Oi")).await;

        assert_eq!(
            events,
            [
                StreamEvent::MessageStart {
                    id: "msg_1".to_owned()
                },
                StreamEvent::Usage(usage(5, 1)),
                StreamEvent::Text {
                    index: 0,
                    text: "Fio 🧵 da ".to_owned()
                },
                StreamEvent::Text {
                    index: 0,
                    text: "meada, ação".to_owned()
                },
                StreamEvent::Usage(usage(5, 3)),
                StreamEvent::End(StreamEnd {
                    outcome: Outcome::Completed {
                        stop: StopReason::EndTurn
                    },
                    content: vec![text("Fio 🧵 da meada, ação")],
                    usage: Some(usage(5, 3)),
                }),
            ],
            "{pieces} pedaços"
        );
    }
}

#[tokio::test]
async fn the_five_stop_reasons_pass_through_and_the_other_two_fold_into_them() {
    let cases = [
        ("end_turn", StopReason::EndTurn),
        ("max_tokens", StopReason::MaxTokens),
        ("tool_use", StopReason::ToolUse),
        ("stop_sequence", StopReason::StopSequence),
        ("refusal", StopReason::Refusal),
        ("model_context_window_exceeded", StopReason::MaxTokens),
        ("pause_turn", StopReason::EndTurn),
    ];
    let server = TestServer::start().await;

    for (reason, expected) in cases {
        server.reply(Reply::sse(
            message_start("msg_1", 5) + &text_block(0, &["Oi"]) + &message_end(reason, 2),
        ));
        let events = collect(ask(&server, "Oi")).await;

        let Some(StreamEvent::End(end)) = events.last() else {
            panic!("o stream não terminou com o fim: {events:?}");
        };
        assert_eq!(
            end.outcome,
            Outcome::Completed { stop: expected },
            "{reason}"
        );
    }
}

#[tokio::test]
async fn usage_fills_the_four_fields_and_each_new_value_replaces_the_previous_one() {
    let server = TestServer::start().await;
    let message_delta = |stop_reason: Option<&str>, usage: serde_json::Value| {
        sse(
            "message_delta",
            json!({ "type": "message_delta", "delta": { "stop_reason": stop_reason }, "usage": usage }),
        )
    };
    server.reply(Reply::sse(
        sse(
            "message_start",
            json!({
                "type": "message_start",
                "message": {
                    "id": "msg_1", "type": "message", "role": "assistant", "content": [], "model": MODEL,
                    "usage": {
                        "input_tokens": 100, "output_tokens": 1,
                        "cache_creation_input_tokens": 20, "cache_read_input_tokens": 30
                    }
                }
            }),
        ) + &text_block(0, &["Oi"])
            + &message_delta(None, json!({ "output_tokens": 15 }))
            + &message_delta(
                Some("end_turn"),
                json!({
                    "input_tokens": 110, "output_tokens": 25,
                    "cache_creation_input_tokens": null, "cache_read_input_tokens": 35
                }),
            )
            + &sse("message_stop", json!({ "type": "message_stop" })),
    ));

    let events = collect(ask(&server, "Oi")).await;

    let usage = |input, output, cache_read, cache_write| TokenUsage {
        input,
        output,
        cache_read,
        cache_write,
    };
    let updates: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            StreamEvent::Usage(usage) => Some(*usage),
            _ => None,
        })
        .collect();
    assert_eq!(
        updates,
        [
            usage(100, 1, 30, 20),
            usage(100, 15, 30, 20),
            usage(110, 25, 35, 20),
        ]
    );
    let Some(StreamEvent::End(end)) = events.last() else {
        panic!("o stream não terminou com o fim: {events:?}");
    };
    assert_eq!(end.usage, Some(usage(110, 25, 35, 20)));
}

#[tokio::test]
async fn cancelling_mid_stream_ends_at_once_as_cancelled_with_what_arrived() {
    let server = TestServer::start().await;
    server.reply(
        Reply::sse(
            message_start("msg_1", 9)
                + &block_start(0, json!({ "type": "text", "text": "" }))
                + &delta(0, json!({ "type": "text_delta", "text": "Começo" })),
        )
        .ending(Ending::Hang),
    );
    let cancel = CancellationToken::new();
    let request = Request::new(MODEL, vec![message(Role::User, "Oi")], 1024);
    let mut stream = provider(&server).stream(request, cancel.clone());

    while let Some(event) = next(&mut stream).await {
        if matches!(event, StreamEvent::Text { .. }) {
            break;
        }
    }
    cancel.cancel();

    assert_eq!(
        next(&mut stream).await,
        Some(StreamEvent::End(StreamEnd {
            outcome: Outcome::Cancelled,
            content: vec![text("Começo")],
            usage: Some(usage(9, 1)),
        }))
    );
    assert_eq!(next(&mut stream).await, None);
}

#[tokio::test]
async fn a_body_that_ends_before_message_stop_fails_as_network_keeping_what_arrived() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(
        message_start("msg_1", 9)
            + &block_start(0, json!({ "type": "text", "text": "" }))
            + &delta(0, json!({ "type": "text_delta", "text": "Meio" })),
    ));

    let events = collect(ask(&server, "Oi")).await;

    let (failure, end) = failed(&events);
    assert_eq!(failure.category, FailureCategory::Network);
    assert_eq!(failure.status, None);
    assert_eq!(end.content, [text("Meio")]);
    assert_eq!(end.usage, Some(usage(9, 1)));
}

#[tokio::test]
async fn an_error_event_ends_the_stream_as_failed_with_the_provider_message() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(
        message_start("msg_1", 9)
            + &block_start(0, json!({ "type": "text", "text": "" }))
            + &delta(0, json!({ "type": "text_delta", "text": "Meio" }))
            + &sse(
                "error",
                json!({ "type": "error", "error": { "type": "overloaded_error", "message": "Overloaded" } }),
            ),
    ));

    let events = collect(ask(&server, "Oi")).await;

    let (failure, end) = failed(&events);
    assert_eq!(failure.message, "Overloaded");
    assert_eq!(failure.status, None);
    assert_eq!(end.content, [text("Meio")]);
}

#[tokio::test]
async fn a_status_other_than_success_ends_as_failed_with_the_status() {
    let server = TestServer::start().await;
    server.reply(Reply::json(
        401,
        json!({
            "type": "error",
            "error": { "type": "authentication_error", "message": "invalid x-api-key" }
        }),
    ));

    let events = collect(ask(&server, "Oi")).await;

    let (failure, end) = failed(&events);
    assert_eq!(failure.status, Some(401));
    assert!(
        failure.message.contains("invalid x-api-key"),
        "{}",
        failure.message
    );
    assert_eq!(end.content, []);
    assert_eq!(end.usage, None);
}

#[tokio::test]
async fn an_unreadable_event_fails_as_internal() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(
        message_start("msg_1", 9)
            + "event: content_block_delta\ndata: {\"type\": \"content_block_delta\", \"index\n\n",
    ));

    let events = collect(ask(&server, "Oi")).await;

    let (failure, _) = failed(&events);
    assert_eq!(failure.category, FailureCategory::Internal);
}
