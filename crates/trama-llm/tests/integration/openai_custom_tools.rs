//! As tools de input livre na Responses: a tool custom no request, a chamada que chega como texto
//! e o transcript que volta com os itens custom (H12).

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use common::openai::{
    MODEL, ask, catalog, catalog_model, completed, created, custom_tool_call_item,
    custom_tool_call_json, event, listing, message_json, provider, usage, usage_json, with_catalog,
};
use common::{Reply, TestServer, blocks, collect, message};
use serde_json::{Value, json};
use trama_core::{ContentBlock, Role, StopReason};
use trama_llm::{
    CancellationToken, Outcome, Provider, Request, StreamEnd, StreamEvent, ToolDefinition,
};

const PATCH: &str = "*** Begin Patch\n*** Add File: a.txt\n+oi\n*** End Patch\n";

#[tokio::test]
async fn a_custom_tool_call_streams_its_text_input_and_ends_with_tool_use() {
    let server = TestServer::start().await;
    let pieces = [
        "*** Begin Patch\n",
        "*** Add File: a.txt\n+oi\n",
        "*** End Patch\n",
    ];
    server.reply(Reply::sse(
        created("resp_1")
            + &custom_tool_call_item(0, "call_1", "apply_patch", &pieces)
            + &completed(
                "resp_1",
                json!([custom_tool_call_json(
                    "ctc_call_1",
                    "call_1",
                    "apply_patch",
                    PATCH
                )]),
                usage_json(20, 0, 8),
            ),
    ));

    let events = collect(ask(&server, "Crie a.txt")).await;

    let partial = |text: &str| StreamEvent::ToolUseInput {
        index: 0,
        input: Value::String(text.to_owned()),
    };
    let call = ContentBlock::ToolUse {
        id: "call_1".to_owned(),
        name: "apply_patch".to_owned(),
        input: Value::String(PATCH.to_owned()),
    };
    assert_eq!(
        events,
        [
            StreamEvent::MessageStart {
                id: "resp_1".to_owned()
            },
            StreamEvent::ToolUseStart {
                index: 0,
                id: "call_1".to_owned(),
                name: "apply_patch".to_owned()
            },
            partial("*** Begin Patch\n"),
            partial("*** Begin Patch\n*** Add File: a.txt\n+oi\n"),
            partial(PATCH),
            StreamEvent::ToolUseDone {
                index: 0,
                id: "call_1".to_owned(),
                name: "apply_patch".to_owned(),
                input: Value::String(PATCH.to_owned())
            },
            StreamEvent::Usage(usage(20, 8, 0)),
            StreamEvent::End(StreamEnd {
                outcome: Outcome::Completed {
                    stop: StopReason::ToolUse
                },
                content: vec![call],
                usage: Some(usage(20, 8, 0)),
                attempts: vec![usage(20, 8, 0)],
            }),
        ]
    );
}

#[tokio::test]
async fn a_custom_tool_call_without_input_pieces_or_only_in_the_final_output_is_still_called() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(
        created("resp_1")
            + &event(json!({
                "type": "response.output_item.added",
                "output_index": 0,
                "item": {
                    "id": "ctc_1", "type": "custom_tool_call", "status": "in_progress",
                    "call_id": "call_1", "name": "apply_patch", "input": ""
                }
            }))
            + &event(json!({
                "type": "response.output_item.done",
                "output_index": 0,
                "item": custom_tool_call_json("ctc_1", "call_1", "apply_patch", PATCH)
            }))
            + &completed("resp_1", json!([]), usage_json(1, 0, 1)),
    ));
    server.reply(Reply::sse(
        created("resp_2")
            + &completed(
                "resp_2",
                json!([
                    message_json("msg_1", "Já aplico."),
                    custom_tool_call_json("ctc_2", "call_2", "apply_patch", PATCH)
                ]),
                usage_json(1, 0, 1),
            ),
    ));

    let streamed = collect(ask(&server, "Crie a.txt")).await;
    let final_only = collect(ask(&server, "Crie a.txt")).await;

    let call = |id: &str| ContentBlock::ToolUse {
        id: id.to_owned(),
        name: "apply_patch".to_owned(),
        input: Value::String(PATCH.to_owned()),
    };
    assert_eq!(
        ending(&streamed),
        (StopReason::ToolUse, vec![call("call_1")])
    );
    assert_eq!(
        ending(&final_only),
        (StopReason::ToolUse, vec![call("call_2")])
    );
}

#[tokio::test]
async fn a_freeform_tool_goes_as_a_custom_tool_and_its_calls_come_back_as_custom_items() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(
        created("resp_2") + &completed("resp_2", json!([]), usage_json(1, 0, 1)),
    ));
    let transcript = vec![
        message(Role::User, "Crie a.txt e leia b.txt"),
        blocks(
            Role::Assistant,
            vec![
                ContentBlock::ToolUse {
                    id: "call_1".to_owned(),
                    name: "apply_patch".to_owned(),
                    input: Value::String(PATCH.to_owned()),
                },
                ContentBlock::ToolUse {
                    id: "call_2".to_owned(),
                    name: "read_file".to_owned(),
                    input: json!({ "path": "b.txt" }),
                },
            ],
        ),
        blocks(
            Role::User,
            vec![
                ContentBlock::ToolResult {
                    tool_use_id: "call_1".to_owned(),
                    content: "Success.".to_owned(),
                    is_error: false,
                },
                ContentBlock::ToolResult {
                    tool_use_id: "call_2".to_owned(),
                    content: "     1\tb".to_owned(),
                    is_error: false,
                },
            ],
        ),
    ];
    let mut request = Request::new(MODEL, transcript, 512);
    request.tools = vec![
        ToolDefinition::freeform("apply_patch", "Edita arquivos com um patch."),
        ToolDefinition {
            name: "read_file".to_owned(),
            description: "Lê um arquivo.".to_owned(),
            input_schema: json!({ "type": "object" }),
        },
    ];

    collect(provider(&server).stream(request, CancellationToken::new())).await;

    let body = server.requests()[0].json();
    assert_eq!(
        body["tools"],
        json!([
            {
                "type": "custom", "name": "apply_patch",
                "description": "Edita arquivos com um patch."
            },
            {
                "type": "function", "name": "read_file", "description": "Lê um arquivo.",
                "parameters": { "type": "object" }, "strict": false
            }
        ])
    );
    assert_eq!(
        body["input"],
        json!([
            { "type": "message", "role": "user", "content": "Crie a.txt e leia b.txt" },
            {
                "type": "custom_tool_call", "call_id": "call_1", "name": "apply_patch",
                "input": PATCH
            },
            {
                "type": "function_call", "call_id": "call_2", "name": "read_file",
                "arguments": "{\"path\":\"b.txt\"}"
            },
            { "type": "custom_tool_call_output", "call_id": "call_1", "output": "Success." },
            { "type": "function_call_output", "call_id": "call_2", "output": "     1\tb" }
        ])
    );
}

#[tokio::test]
async fn the_models_of_the_openai_take_freeform_tools_with_or_without_the_catalog() {
    let api = TestServer::start().await;
    let chatgpt = TestServer::start().await;
    api.reply(listing(&["gpt-5.5", "gpt-5.3-codex", "gpt-4.1"]));
    chatgpt.reply(catalog(vec![catalog_model(
        "gpt-5.3-codex",
        &["low", "medium"],
        Some("medium"),
        400_000,
    )]));

    let models = with_catalog(&api, &chatgpt).models().await.unwrap();

    let freeform: Vec<_> = models
        .iter()
        .map(|model| (model.id.as_str(), model.freeform_tools))
        .collect();
    assert_eq!(
        freeform,
        [
            ("gpt-5.5", true),
            ("gpt-5.3-codex", true),
            ("gpt-4.1", true)
        ]
    );
}

#[test]
fn only_a_tool_whose_input_is_text_is_freeform() {
    let freeform = ToolDefinition::freeform("apply_patch", "Edita arquivos.");
    let function = ToolDefinition {
        name: "read_file".to_owned(),
        description: "Lê um arquivo.".to_owned(),
        input_schema: json!({ "type": "object" }),
    };

    assert!(freeform.is_freeform());
    assert!(!function.is_freeform());
}

/// O motivo de parada e os blocos de um stream concluído, ou pânico se ele terminou de outro jeito.
fn ending(events: &[StreamEvent]) -> (StopReason, Vec<ContentBlock>) {
    match events.last() {
        Some(StreamEvent::End(StreamEnd {
            outcome: Outcome::Completed { stop },
            content,
            ..
        })) => (*stop, content.clone()),
        _ => panic!("o stream não terminou concluído: {events:?}"),
    }
}
