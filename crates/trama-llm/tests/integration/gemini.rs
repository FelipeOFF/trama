//! O provider Gemini pelo `streamGenerateContent` em SSE, contra o servidor local de teste.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use common::external::{AGENT_TURN_TEXT, agent_turn};
use common::gemini::{MODEL, ask, chunk, last, parts, provider, usage, usage_metadata};
use common::{Ending, Reply, TestServer, blocks, collect, message, next};
use serde_json::json;
use trama_core::{ContentBlock, FailureCategory, Reasoning, Role, StopReason, TokenUsage};
use trama_llm::{
    CancellationToken, Effort, Failure, Outcome, Provider, Request, StreamEnd, StreamEvent,
    Thinking, ToolChoice, ToolDefinition,
};

fn text(text: &str) -> ContentBlock {
    ContentBlock::Text {
        text: text.to_owned(),
    }
}

#[tokio::test]
async fn a_text_reply_arrives_in_pieces_and_completes_with_the_stop_reason_and_usage() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(
        parts("resp_1", json!([{ "text": "Olá" }]))
            + &last(
                "resp_1",
                json!([{ "text": ", mundo" }]),
                "STOP",
                usage_metadata(12, 7),
            ),
    ));

    let events = collect(ask(&server, "Oi")).await;

    assert_eq!(
        events,
        [
            StreamEvent::MessageStart {
                id: "resp_1".to_owned()
            },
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
                attempts: vec![usage(12, 7)],
            }),
        ]
    );
}

#[tokio::test]
async fn the_request_goes_to_the_model_stream_with_the_key_header_and_the_transcript() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(last(
        "resp_1",
        json!([{ "text": "Bem." }]),
        "STOP",
        usage_metadata(9, 1),
    )));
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
    assert_eq!(
        sent.path,
        format!("/v1beta/models/{MODEL}:streamGenerateContent?alt=sse")
    );
    assert_eq!(sent.header("x-goog-api-key"), Some("chave-de-teste"));
    assert_eq!(sent.header("content-type"), Some("application/json"));
    assert_eq!(
        sent.json(),
        json!({
            "systemInstruction": { "parts": [{ "text": "Você é o Trama." }] },
            "contents": [
                { "role": "user", "parts": [{ "text": "Oi" }] },
                { "role": "model", "parts": [{ "text": "Olá!" }] },
                // Como na referência, a mensagem de sistema do transcript vai como da pessoa.
                { "role": "user", "parts": [{ "text": "Responda em uma linha." }] },
                { "role": "user", "parts": [{ "text": "Tudo bem?" }] },
            ],
            "generationConfig": { "maxOutputTokens": 2048, "candidateCount": 1 },
        })
    );
}

fn gemini_reasoning(thinking: &str, signature: &str) -> Reasoning {
    Reasoning::Gemini {
        thinking: thinking.to_owned(),
        signature: signature.to_owned(),
    }
}

#[tokio::test]
async fn thought_summaries_arrive_as_thinking_and_a_signature_in_an_empty_part_stays_on_its_own() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(
        parts("resp_1", json!([{ "thought": true, "text": "Penso" }]))
            + &parts(
                "resp_1",
                json!([{ "thought": true, "text": ", logo existo" }]),
            )
            + &parts("resp_1", json!([{ "text": "Existo." }]))
            + &last(
                "resp_1",
                json!([{ "text": "", "thoughtSignature": "assinatura-1" }]),
                "STOP",
                usage_metadata(30, 40),
            ),
    ));

    let events = collect(ask(&server, "Você existe?")).await;

    assert_eq!(
        events,
        [
            StreamEvent::MessageStart {
                id: "resp_1".to_owned()
            },
            StreamEvent::Thinking {
                index: 0,
                text: "Penso".to_owned()
            },
            StreamEvent::Thinking {
                index: 0,
                text: ", logo existo".to_owned()
            },
            StreamEvent::Text {
                index: 1,
                text: "Existo.".to_owned()
            },
            StreamEvent::ThinkingDone {
                index: 2,
                reasoning: gemini_reasoning("", "assinatura-1"),
            },
            StreamEvent::Usage(usage(30, 40)),
            StreamEvent::End(StreamEnd {
                outcome: Outcome::Completed {
                    stop: StopReason::EndTurn
                },
                content: vec![
                    ContentBlock::Thinking(Reasoning::Plain {
                        thinking: "Penso, logo existo".to_owned()
                    }),
                    text("Existo."),
                    ContentBlock::Thinking(gemini_reasoning("", "assinatura-1")),
                ],
                usage: Some(usage(30, 40)),
                attempts: vec![usage(30, 40)],
            }),
        ]
    );
}

#[tokio::test]
async fn a_signed_part_becomes_its_own_block_and_is_never_merged_with_its_neighbours() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(
        parts(
            "resp_1",
            json!([{ "thought": true, "text": "Penso", "thoughtSignature": "assinatura-1" }]),
        ) + &parts("resp_1", json!([{ "thought": true, "text": " mais" }]))
            + &parts("resp_1", json!([{ "text": "Exis" }]))
            + &parts(
                "resp_1",
                json!([{ "text": "to.", "thoughtSignature": "assinatura-2" }]),
            )
            + &last(
                "resp_1",
                json!([{ "text": " Fim." }]),
                "STOP",
                usage_metadata(30, 40),
            ),
    ));

    let events = collect(ask(&server, "Você existe?")).await;

    let Some(StreamEvent::End(end)) = events.last() else {
        panic!("o stream não terminou com o fim: {events:?}");
    };
    assert_eq!(
        end.content,
        [
            ContentBlock::Thinking(gemini_reasoning("Penso", "assinatura-1")),
            ContentBlock::Thinking(Reasoning::Plain {
                thinking: " mais".to_owned()
            }),
            text("Exis"),
            ContentBlock::Thinking(gemini_reasoning("", "assinatura-2")),
            text("to."),
            text(" Fim."),
        ]
    );
    assert_eq!(
        events[1..3],
        [
            StreamEvent::Thinking {
                index: 0,
                text: "Penso".to_owned()
            },
            StreamEvent::ThinkingDone {
                index: 0,
                reasoning: gemini_reasoning("Penso", "assinatura-1"),
            },
        ]
    );
}

#[tokio::test]
async fn parallel_function_calls_arrive_whole_and_the_first_keeps_its_signature_before_it() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(
        parts("resp_1", json!([{ "text": "Vou ler os dois." }]))
            + &last(
                "resp_1",
                json!([
                    {
                        "functionCall": { "id": "call_1", "name": "ler", "args": { "caminho": "a.rs" } },
                        "thoughtSignature": "assinatura-1"
                    },
                    { "functionCall": { "id": "call_2", "name": "ler", "args": { "caminho": "b.rs" } } }
                ]),
                "STOP",
                usage_metadata(30, 40),
            ),
    ));

    let events = collect(ask(&server, "Leia a.rs e b.rs")).await;

    let input = |path: &str| json!({ "caminho": path });
    assert_eq!(
        events[1..events.len() - 1],
        [
            StreamEvent::Text {
                index: 0,
                text: "Vou ler os dois.".to_owned()
            },
            StreamEvent::ThinkingDone {
                index: 1,
                reasoning: gemini_reasoning("", "assinatura-1"),
            },
            StreamEvent::ToolUseStart {
                index: 2,
                id: "call_1".to_owned(),
                name: "ler".to_owned()
            },
            StreamEvent::ToolUseInput {
                index: 2,
                input: input("a.rs")
            },
            StreamEvent::ToolUseDone {
                index: 2,
                id: "call_1".to_owned(),
                name: "ler".to_owned(),
                input: input("a.rs")
            },
            StreamEvent::ToolUseStart {
                index: 3,
                id: "call_2".to_owned(),
                name: "ler".to_owned()
            },
            StreamEvent::ToolUseInput {
                index: 3,
                input: input("b.rs")
            },
            StreamEvent::ToolUseDone {
                index: 3,
                id: "call_2".to_owned(),
                name: "ler".to_owned(),
                input: input("b.rs")
            },
            StreamEvent::Usage(usage(30, 40)),
        ]
    );
    let Some(StreamEvent::End(end)) = events.last() else {
        panic!("o stream não terminou com o fim: {events:?}");
    };
    assert_eq!(
        end.outcome,
        Outcome::Completed {
            stop: StopReason::ToolUse
        }
    );
    assert_eq!(
        end.content,
        [
            text("Vou ler os dois."),
            ContentBlock::Thinking(gemini_reasoning("", "assinatura-1")),
            tool_use("call_1", "ler", input("a.rs")),
            tool_use("call_2", "ler", input("b.rs")),
        ]
    );
}

fn tool_use(id: &str, name: &str, input: serde_json::Value) -> ContentBlock {
    ContentBlock::ToolUse {
        id: id.to_owned(),
        name: name.to_owned(),
        input,
    }
}

#[tokio::test]
async fn each_signature_goes_back_in_the_same_part_it_came_in() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(last(
        "resp_2",
        json!([{ "text": "Pronto." }]),
        "STOP",
        usage_metadata(9, 1),
    )));
    let thinking = |reasoning| ContentBlock::Thinking(reasoning);
    let request = Request::new(
        MODEL,
        vec![
            message(Role::User, "Você existe?"),
            blocks(
                Role::Assistant,
                vec![
                    thinking(gemini_reasoning("Penso", "assinatura-1")),
                    text("Exis"),
                    thinking(gemini_reasoning("", "assinatura-2")),
                    text("to."),
                    thinking(gemini_reasoning("", "assinatura-3")),
                ],
            ),
            message(Role::User, "Leia a.rs e b.rs"),
            blocks(
                Role::Assistant,
                vec![
                    thinking(gemini_reasoning("", "assinatura-4")),
                    tool_use("call_1", "ler", json!({ "caminho": "a.rs" })),
                    tool_use("call_2", "ler", json!({ "caminho": "b.rs" })),
                ],
            ),
        ],
        1024,
    );

    collect(provider(&server).stream(request, CancellationToken::new())).await;

    let sent = server.requests()[0].json();
    assert_eq!(
        sent["contents"][1],
        json!({
            "role": "model",
            "parts": [
                { "text": "Penso", "thought": true, "thoughtSignature": "assinatura-1" },
                { "text": "Exis" },
                { "text": "to.", "thoughtSignature": "assinatura-2" },
                { "text": "", "thoughtSignature": "assinatura-3" },
            ]
        })
    );
    assert_eq!(
        sent["contents"][3],
        json!({
            "role": "model",
            "parts": [
                {
                    "functionCall": { "id": "call_1", "name": "ler", "args": { "caminho": "a.rs" } },
                    "thoughtSignature": "assinatura-4"
                },
                { "functionCall": { "id": "call_2", "name": "ler", "args": { "caminho": "b.rs" } } },
            ]
        })
    );
}

#[tokio::test]
async fn the_tools_go_as_function_declarations_with_the_calling_mode() {
    let server = TestServer::start().await;
    for _ in 0..3 {
        server.reply(Reply::sse(last(
            "resp_1",
            json!([{ "text": "ok" }]),
            "STOP",
            usage_metadata(9, 1),
        )));
    }
    let schema = json!({
        "type": "object",
        "properties": { "caminho": { "type": "string" } },
        "required": ["caminho"],
    });
    let read = ToolDefinition {
        name: "ler".to_owned(),
        description: "Lê um arquivo.".to_owned(),
        input_schema: schema.clone(),
    };
    let ask_with = |tools: Vec<ToolDefinition>, choice: ToolChoice| {
        let mut request = Request::new(MODEL, vec![message(Role::User, "Leia a.rs")], 1024);
        request.tools = tools;
        request.tool_choice = choice;
        provider(&server).stream(request, CancellationToken::new())
    };

    collect(ask_with(vec![read.clone()], ToolChoice::Auto)).await;
    collect(ask_with(vec![read], ToolChoice::None)).await;
    collect(ask_with(Vec::new(), ToolChoice::Auto)).await;

    let sent: Vec<_> = server
        .requests()
        .iter()
        .map(common::server::Recorded::json)
        .collect();
    let declarations = json!([{
        "functionDeclarations": [{
            "name": "ler",
            "description": "Lê um arquivo.",
            "parametersJsonSchema": schema,
        }]
    }]);
    assert_eq!(sent[0]["tools"], declarations);
    assert_eq!(
        sent[0]["toolConfig"],
        json!({ "functionCallingConfig": { "mode": "AUTO" } })
    );
    assert_eq!(sent[1]["tools"], declarations);
    assert_eq!(
        sent[1]["toolConfig"],
        json!({ "functionCallingConfig": { "mode": "NONE" } })
    );
    assert!(sent[2].get("tools").is_none(), "{}", sent[2]);
    assert!(sent[2].get("toolConfig").is_none(), "{}", sent[2]);
}

#[tokio::test]
async fn a_body_that_ends_before_the_finish_reason_fails_as_network_with_the_partial_reply() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(parts("resp_1", json!([{ "text": "Olá" }]))));

    let events = collect(ask(&server, "Oi")).await;

    let Some(StreamEvent::End(end)) = events.last() else {
        panic!("o stream não terminou com o fim: {events:?}");
    };
    assert_eq!(
        end.outcome,
        Outcome::Failed(Failure::new(
            FailureCategory::Network,
            None,
            "a resposta do Gemini terminou antes do motivo de parada",
        ))
    );
    assert_eq!(end.content, [text("Olá")]);
}

#[tokio::test]
async fn cancelling_mid_stream_ends_at_once_as_cancelled_with_what_arrived() {
    let server = TestServer::start().await;
    server.reply(
        Reply::sse(chunk(json!({
            "candidates": [{ "content": { "role": "model", "parts": [{ "text": "Começo" }] } }],
            "usageMetadata": usage_metadata(9, 1),
            "responseId": "resp_1",
        })))
        .ending(Ending::Hang),
    );
    let cancel = CancellationToken::new();
    let request = Request::new(MODEL, vec![message(Role::User, "Oi")], 1024);
    let mut stream = provider(&server).stream(request, cancel.clone());

    while let Some(event) = next(&mut stream).await {
        if matches!(event, StreamEvent::Usage(_)) {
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
            attempts: vec![usage(9, 1)],
        }))
    );
    assert_eq!(next(&mut stream).await, None);
}

#[tokio::test]
async fn tool_results_go_back_as_function_responses_with_the_name_of_their_call() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(last(
        "resp_2",
        json!([{ "text": "Pronto." }]),
        "STOP",
        usage_metadata(9, 1),
    )));
    let result = |id: &str, content: &str, is_error: bool| ContentBlock::ToolResult {
        tool_use_id: id.to_owned(),
        content: content.to_owned(),
        is_error,
    };
    let request = Request::new(
        MODEL,
        vec![
            message(Role::User, "Leia a.rs e b.rs"),
            blocks(
                Role::Assistant,
                vec![
                    ContentBlock::Thinking(gemini_reasoning("", "assinatura-1")),
                    tool_use("call_1", "ler", json!({ "caminho": "a.rs" })),
                    tool_use("call_2", "listar", json!({ "caminho": "b.rs" })),
                ],
            ),
            blocks(
                Role::User,
                vec![
                    result("call_1", "fn main() {}", false),
                    result("call_2", "b.rs não existe", true),
                ],
            ),
        ],
        1024,
    );

    collect(provider(&server).stream(request, CancellationToken::new())).await;

    let sent = server.requests()[0].json();
    assert_eq!(
        sent["contents"][2],
        json!({
            "role": "user",
            "parts": [
                {
                    "functionResponse": {
                        "id": "call_1",
                        "name": "ler",
                        "response": { "output": "fn main() {}" }
                    }
                },
                {
                    "functionResponse": {
                        "id": "call_2",
                        "name": "listar",
                        "response": { "error": "b.rs não existe" }
                    }
                },
            ]
        })
    );
}

/// O motivo de parada de um stream, ou pânico se ele não terminou concluído.
fn stop_of(events: &[StreamEvent]) -> StopReason {
    match events.last() {
        Some(StreamEvent::End(StreamEnd {
            outcome: Outcome::Completed { stop },
            ..
        })) => *stop,
        _ => panic!("o stream não terminou concluído: {events:?}"),
    }
}

#[tokio::test]
async fn each_finish_reason_becomes_the_stop_reason_of_the_reference() {
    use StopReason::{EndTurn, MaxTokens, Refusal};
    let table = [
        ("STOP", EndTurn),
        ("MAX_TOKENS", MaxTokens),
        ("SAFETY", Refusal),
        ("RECITATION", Refusal),
        ("LANGUAGE", Refusal),
        ("OTHER", Refusal),
        ("BLOCKLIST", Refusal),
        ("PROHIBITED_CONTENT", Refusal),
        ("SPII", Refusal),
        ("MALFORMED_FUNCTION_CALL", Refusal),
        ("IMAGE_SAFETY", Refusal),
        ("IMAGE_PROHIBITED_CONTENT", Refusal),
        ("IMAGE_OTHER", Refusal),
        ("NO_IMAGE", Refusal),
        ("IMAGE_RECITATION", Refusal),
        ("UNEXPECTED_TOOL_CALL", Refusal),
        ("TOO_MANY_TOOL_CALLS", Refusal),
        ("MISSING_THOUGHT_SIGNATURE", Refusal),
        ("MALFORMED_RESPONSE", Refusal),
        // Os que a referência não conhece fecham como fim natural.
        ("FINISH_REASON_UNSPECIFIED", EndTurn),
        ("CONTINUATION", EndTurn),
        ("UM_MOTIVO_NOVO", EndTurn),
    ];
    for (finish_reason, expected) in table {
        let server = TestServer::start().await;
        server.reply(Reply::sse(last(
            "resp_1",
            json!([{ "text": "Texto." }]),
            finish_reason,
            usage_metadata(9, 1),
        )));

        let events = collect(ask(&server, "Oi")).await;

        assert_eq!(stop_of(&events), expected, "{finish_reason}");
    }
}

#[tokio::test]
async fn a_function_call_makes_it_tool_use_even_with_another_finish_reason_or_none() {
    let call = json!({ "functionCall": { "id": "call_1", "name": "ler", "args": {} } });
    let server = TestServer::start().await;
    server.reply(Reply::sse(last(
        "resp_1",
        json!([call]),
        "SAFETY",
        usage_metadata(9, 1),
    )));
    server.reply(Reply::sse(
        parts("resp_2", json!([call])) + &last("resp_2", json!([]), "STOP", usage_metadata(9, 1)),
    ));

    let refused_call = collect(ask(&server, "Leia")).await;
    let call_then_stop = collect(ask(&server, "Leia")).await;

    assert_eq!(stop_of(&refused_call), StopReason::ToolUse);
    assert_eq!(stop_of(&call_then_stop), StopReason::ToolUse);
}

#[tokio::test]
async fn a_blocked_prompt_is_a_refusal_and_its_candidates_are_ignored() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(chunk(json!({
        "candidates": [{ "content": { "role": "model", "parts": [{ "text": "Não devia." }] } }],
        "promptFeedback": { "blockReason": "PROHIBITED_CONTENT" },
        "usageMetadata": usage_metadata(9, 0),
        "responseId": "resp_1",
    }))));

    let events = collect(ask(&server, "Algo proibido")).await;

    let Some(StreamEvent::End(end)) = events.last() else {
        panic!("o stream não terminou com o fim: {events:?}");
    };
    assert_eq!(
        end.outcome,
        Outcome::Completed {
            stop: StopReason::Refusal
        }
    );
    assert_eq!(end.content, []);
}

#[tokio::test]
async fn the_usage_splits_the_cached_prompt_and_leaves_the_thoughts_out_like_the_reference() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(
        chunk(json!({
            "candidates": [{ "content": { "role": "model", "parts": [{ "text": "Oi" }] } }],
            "usageMetadata": { "promptTokenCount": 100, "cachedContentTokenCount": 40 },
            "responseId": "resp_1",
        })) + &chunk(json!({
            // Sem o prompt, a referência não informa o uso.
            "candidates": [{ "content": { "role": "model", "parts": [{ "text": "," }] } }],
            "usageMetadata": { "candidatesTokenCount": 3 },
            "responseId": "resp_1",
        })) + &last(
            "resp_1",
            json!([{ "text": "!" }]),
            "STOP",
            json!({
                "promptTokenCount": 100,
                "cachedContentTokenCount": 40,
                "candidatesTokenCount": 10,
                "thoughtsTokenCount": 5,
                "totalTokenCount": 115,
            }),
        ),
    ));

    let events = collect(ask(&server, "Oi")).await;

    let usages: Vec<TokenUsage> = events
        .iter()
        .filter_map(|event| match event {
            StreamEvent::Usage(usage) => Some(*usage),
            _ => None,
        })
        .collect();
    let cached = |output| TokenUsage {
        input: 60,
        output,
        cache_read: 40,
        cache_write: 0,
        cache_write_split: None,
    };
    assert_eq!(usages, [cached(0), cached(3), cached(10)]);
}

#[tokio::test]
async fn the_thinking_of_the_request_goes_in_the_thinking_config_with_the_summaries() {
    let server = TestServer::start().await;
    let cases = [
        (Thinking::Unrequested, None),
        // O Gemini não tem pedido para não pensar: vale como sem thinking.
        (Thinking::Disabled, None),
        (
            Thinking::Budget { tokens: 8192 },
            Some(json!({ "includeThoughts": true, "thinkingBudget": 8192 })),
        ),
        (
            Thinking::Adaptive { effort: None },
            Some(json!({ "includeThoughts": true })),
        ),
        (
            Thinking::Adaptive {
                effort: Some(Effort::Minimal),
            },
            Some(json!({ "includeThoughts": true, "thinkingLevel": "minimal" })),
        ),
        (
            Thinking::Adaptive {
                effort: Some(Effort::High),
            },
            Some(json!({ "includeThoughts": true, "thinkingLevel": "high" })),
        ),
    ];
    for (thinking, _) in &cases {
        server.reply(Reply::sse(last(
            "resp_1",
            json!([{ "text": "ok" }]),
            "STOP",
            usage_metadata(9, 1),
        )));
        let mut request = Request::new(MODEL, vec![message(Role::User, "Pense")], 1024);
        request.thinking = *thinking;
        collect(provider(&server).stream(request, CancellationToken::new())).await;
    }

    let sent = server.requests();
    for ((thinking, expected), sent) in cases.iter().zip(&sent) {
        let config = &sent.json()["generationConfig"];
        assert_eq!(config["maxOutputTokens"], 1024, "{thinking:?}");
        assert_eq!(
            config.get("thinkingConfig"),
            expected.as_ref(),
            "{thinking:?}"
        );
    }
}

#[tokio::test]
async fn a_call_without_an_id_gets_one_that_does_not_repeat_across_replies() {
    let call = json!({ "functionCall": { "name": "ler", "args": {} } });
    let server = TestServer::start().await;
    for response_id in ["resp_a", "resp_b"] {
        server.reply(Reply::sse(last(
            response_id,
            json!([call, call]),
            "STOP",
            usage_metadata(9, 1),
        )));
    }
    let mut no_response_id = chunk(json!({
        "candidates": [{
            "content": { "role": "model", "parts": [call] },
            "finishReason": "STOP"
        }],
    }));
    no_response_id.push_str(&no_response_id.clone());
    server.reply(Reply::sse(no_response_id));

    let mut ids = Vec::new();
    for _ in 0..3 {
        let events = collect(ask(&server, "Leia")).await;
        let Some(StreamEvent::End(end)) = events.last() else {
            panic!("o stream não terminou com o fim: {events:?}");
        };
        ids.extend(end.content.iter().filter_map(|block| match block {
            ContentBlock::ToolUse { id, .. } => Some(id.clone()),
            _ => None,
        }));
    }

    assert_eq!(ids[..4], ["resp_a-0", "resp_a-1", "resp_b-0", "resp_b-1"]);
    assert_eq!(ids.len(), 6);
    assert_ne!(ids[4], ids[5]);
    assert!(
        ids[4..]
            .iter()
            .all(|id| !id.is_empty() && !ids[..4].contains(id))
    );
}

#[tokio::test]
async fn a_message_left_without_parts_does_not_go() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(last(
        "resp_1",
        json!([{ "text": "ok" }]),
        "STOP",
        usage_metadata(9, 1),
    )));
    let other_api = ContentBlock::Thinking(Reasoning::Anthropic {
        thinking: "Penso".to_owned(),
        signature: "assinatura-anthropic".to_owned(),
    });
    let unsigned = ContentBlock::Thinking(Reasoning::Plain {
        thinking: "Penso".to_owned(),
    });
    let request = Request::new(
        MODEL,
        vec![
            message(Role::User, "Oi"),
            blocks(Role::Assistant, vec![other_api, unsigned]),
            message(Role::User, "Tudo bem?"),
        ],
        1024,
    );

    collect(provider(&server).stream(request, CancellationToken::new())).await;

    assert_eq!(
        server.requests()[0].json()["contents"],
        json!([
            { "role": "user", "parts": [{ "text": "Oi" }] },
            { "role": "user", "parts": [{ "text": "Tudo bem?" }] },
        ])
    );
}

#[tokio::test]
async fn the_turn_of_an_external_agent_goes_to_the_api_as_text() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(last(
        "resp_1",
        json!([{ "text": "ok" }]),
        "STOP",
        usage_metadata(9, 1),
    )));
    let request = Request::new(
        MODEL,
        vec![
            message(Role::User, "Leia o main"),
            agent_turn(),
            message(Role::User, "E agora?"),
        ],
        1024,
    );

    collect(provider(&server).stream(request, CancellationToken::new())).await;

    assert_eq!(
        server.requests()[0].json()["contents"],
        json!([
            { "role": "user", "parts": [{ "text": "Leia o main" }] },
            { "role": "model", "parts": [{ "text": AGENT_TURN_TEXT }] },
            { "role": "user", "parts": [{ "text": "E agora?" }] },
        ])
    );
}
