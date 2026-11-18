//! O provider Gemini pelo `streamGenerateContent` em SSE, contra o servidor local de teste.

mod common;

use common::gemini::{MODEL, ask, last, parts, provider, usage, usage_metadata};
use common::{Reply, TestServer, blocks, collect, message};
use serde_json::json;
use trama_core::{ContentBlock, Reasoning, Role, StopReason};
use trama_llm::{
    CancellationToken, Outcome, Provider, Request, StreamEnd, StreamEvent, ToolChoice,
    ToolDefinition,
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
                { "role": "user", "parts": [{ "text": "Tudo bem?" }] },
            ],
            "generationConfig": { "maxOutputTokens": 2048 },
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

    let sent: Vec<_> = server.requests().iter().map(|sent| sent.json()).collect();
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
