//! Tools na Anthropic (F14): as definições no request e as chamadas que o modelo pede no stream.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use common::anthropic::{
    MODEL, block_start, block_stop, delta, failed, message_end, message_start, provider, text,
    text_block, usage,
};
use common::{Ending, Reply, TestServer, blocks, collect, message, next};
use serde_json::{Value, json};
use trama_core::{ContentBlock, FailureCategory, Role, StopReason};
use trama_llm::{
    CancellationToken, EventStream, Outcome, Provider, Request, StreamEnd, StreamEvent, ToolChoice,
    ToolDefinition,
};

fn read_file_tool() -> ToolDefinition {
    ToolDefinition {
        name: "read_file".to_owned(),
        description: "Lê um arquivo do checkout.".to_owned(),
        input_schema: json!({
            "type": "object",
            "properties": { "path": { "type": "string" } },
            "required": ["path"]
        }),
    }
}

/// Um request com a tool `read_file`.
fn ask_with_tools(server: &TestServer) -> EventStream {
    let mut request = Request::new(MODEL, vec![message(Role::User, "Leia o main")], 1024);
    request.tools = vec![read_file_tool()];
    provider(server).stream(request, CancellationToken::new())
}

/// Um bloco `tool_use` inteiro: o início, um `input_json_delta` por pedaço e o fim.
fn tool_use_block(index: usize, id: &str, name: &str, pieces: &[&str]) -> String {
    let mut body = block_start(
        index,
        json!({ "type": "tool_use", "id": id, "name": name, "input": {} }),
    );
    for piece in pieces {
        body += &input_delta(index, piece);
    }
    body + &block_stop(index)
}

fn input_delta(index: usize, piece: &str) -> String {
    delta(
        index,
        json!({ "type": "input_json_delta", "partial_json": piece }),
    )
}

fn tool_use(id: &str, name: &str, input: Value) -> ContentBlock {
    ContentBlock::ToolUse {
        id: id.to_owned(),
        name: name.to_owned(),
        input,
    }
}

#[tokio::test]
async fn the_request_carries_the_tool_definitions_and_the_choice_without_eager_input_streaming() {
    let server = TestServer::start().await;
    for (choice, sent) in [(ToolChoice::Auto, "auto"), (ToolChoice::None, "none")] {
        server.reply(Reply::sse(
            message_start("msg_1", 12) + &message_end("end_turn", 1),
        ));
        let mut request = Request::new(MODEL, vec![message(Role::User, "Leia o main")], 2048);
        request.tools = vec![read_file_tool()];
        request.tool_choice = choice;

        collect(provider(&server).stream(request, CancellationToken::new())).await;

        let requests = server.requests();
        let sent_request = requests.last().expect("nenhum request chegou");
        // Só os betas do modelo: as tools não acrescentam o beta de tool streaming.
        assert_eq!(
            sent_request.header("anthropic-beta"),
            Some("fast-mode-2026-02-01,compact-2026-01-12,thinking-binding-controls-2026-08-01")
        );
        assert_eq!(
            sent_request.json(),
            json!({
                "model": MODEL,
                "max_tokens": 2048,
                "stream": true,
                "messages": [
                    { "role": "user", "content": [{ "type": "text", "text": "Leia o main" }] },
                ],
                "tools": [{
                    "name": "read_file",
                    "description": "Lê um arquivo do checkout.",
                    "input_schema": {
                        "type": "object",
                        "properties": { "path": { "type": "string" } },
                        "required": ["path"]
                    }
                }],
                "tool_choice": { "type": sent },
            }),
            "{choice:?}"
        );
    }
}

#[test]
fn a_tool_choice_other_than_auto_or_none_is_refused() {
    assert_eq!("auto".parse(), Ok(ToolChoice::Auto));
    assert_eq!("none".parse(), Ok(ToolChoice::None));
    for other in ["any", "tool", "required", "Auto", ""] {
        let refused = other
            .parse::<ToolChoice>()
            .expect_err(&format!("{other:?} foi aceito"));
        assert_eq!(
            refused.to_string(),
            format!("tool_choice `{other}` não é aceito: use `auto` ou `none`")
        );
    }
}

#[tokio::test]
async fn a_tool_use_opens_shows_its_input_repaired_at_each_piece_and_closes_with_the_final_input() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(
        message_start("msg_1", 20)
            + &tool_use_block(
                0,
                "toolu_1",
                "read_file",
                &[
                    "",
                    "{\"path\": \"src/ma",
                    "in.rs\", \"lines\": [1, ",
                    "20]}",
                ],
            )
            + &message_end("tool_use", 15),
    ));

    let events = collect(ask_with_tools(&server)).await;

    let final_input = json!({ "path": "src/main.rs", "lines": [1, 20] });
    assert_eq!(
        events,
        [
            StreamEvent::MessageStart {
                id: "msg_1".to_owned()
            },
            StreamEvent::Usage(usage(20, 1)),
            StreamEvent::ToolUseStart {
                index: 0,
                id: "toolu_1".to_owned(),
                name: "read_file".to_owned()
            },
            StreamEvent::ToolUseInput {
                index: 0,
                input: json!({ "path": "src/ma" })
            },
            StreamEvent::ToolUseInput {
                index: 0,
                input: json!({ "path": "src/main.rs", "lines": [1] })
            },
            StreamEvent::ToolUseInput {
                index: 0,
                input: final_input.clone()
            },
            StreamEvent::ToolUseDone {
                index: 0,
                id: "toolu_1".to_owned(),
                name: "read_file".to_owned(),
                input: final_input.clone()
            },
            StreamEvent::Usage(usage(20, 15)),
            StreamEvent::End(StreamEnd {
                outcome: Outcome::Completed {
                    stop: StopReason::ToolUse
                },
                content: vec![tool_use("toolu_1", "read_file", final_input)],
                usage: Some(usage(20, 15)),
                attempts: vec![usage(20, 15)],
            }),
        ]
    );
}

/// Os inputs parciais que o stream mostrou de uma tool use.
fn partial_inputs(events: &[StreamEvent]) -> Vec<Value> {
    events
        .iter()
        .filter_map(|event| match event {
            StreamEvent::ToolUseInput { input, .. } => Some(input.clone()),
            _ => None,
        })
        .collect()
}

#[tokio::test]
#[allow(
    clippy::too_many_lines,
    reason = "A matriz de eventos e resultados fica junto da asserção que descreve o protocolo."
)]
async fn an_input_cut_anywhere_is_shown_closed_as_valid_json() {
    let cases: Vec<(&[&str], Vec<Value>)> = vec![
        // A chave pela metade, sem `:` ou sem valor, aparece com `null`.
        (
            &[r#"{"pa"#, r#"th""#, ":", r#" "a.rs"}"#],
            vec![
                json!({ "pa": null }),
                json!({ "path": null }),
                json!({ "path": null }),
                json!({ "path": "a.rs" }),
            ],
        ),
        // Um escape partido, inclusive um `\u` pela metade, fica de fora até completar.
        (
            &[
                r#"{"text": "linha\"#,
                r#"n dois \""#,
                r#"x\" \u00"#,
                r#"e9 fim"}"#,
            ],
            vec![
                json!({ "text": "linha" }),
                json!({ "text": "linha\n dois \"" }),
                json!({ "text": "linha\n dois \"x\" " }),
                json!({ "text": "linha\n dois \"x\" é fim" }),
            ],
        ),
        // A primeira metade de um par surrogate espera a segunda.
        (
            &[r#"{"emoji": "fio \ud83e"#, r#"\uddf5"}"#],
            vec![json!({ "emoji": "fio " }), json!({ "emoji": "fio 🧵" })],
        ),
        // Literais pela metade já saem inteiros.
        (
            &[
                r#"{"force": tr"#,
                r#"ue, "dry": f"#,
                r#"alse, "previous": n"#,
                "ull}",
            ],
            vec![
                json!({ "force": true }),
                json!({ "force": true, "dry": false }),
                json!({ "force": true, "dry": false, "previous": null }),
                json!({ "force": true, "dry": false, "previous": null }),
            ],
        ),
        // Um número pela metade sai sem o que ainda não é número.
        (
            &[r#"{"line": -"#, "12", ".", "5", "e", "+2}"],
            vec![
                json!({ "line": null }),
                json!({ "line": -12 }),
                json!({ "line": -12 }),
                json!({ "line": -12.5 }),
                json!({ "line": -12.5 }),
                json!({ "line": -1250.0 }),
            ],
        ),
        // A vírgula que sobra sai; objetos e arrays aninhados fecham na ordem.
        (
            &[
                r#"{"edits": [{"old": "a", "#,
                r#""new": "b"}, "#,
                " {",
                r#""old""#,
                r#": "c"}]}"#,
            ],
            vec![
                json!({ "edits": [{ "old": "a" }] }),
                json!({ "edits": [{ "old": "a", "new": "b" }] }),
                json!({ "edits": [{ "old": "a", "new": "b" }, {}] }),
                json!({ "edits": [{ "old": "a", "new": "b" }, { "old": null }] }),
                json!({ "edits": [{ "old": "a", "new": "b" }, { "old": "c" }] }),
            ],
        ),
        // Espaço entre os tokens não muda nada.
        (
            &[r#"{ "a" "#, ": ", "[", " ]\n}"],
            vec![
                json!({ "a": null }),
                json!({ "a": null }),
                json!({ "a": [] }),
                json!({ "a": [] }),
            ],
        ),
    ];
    let server = TestServer::start().await;

    for (pieces, expected) in cases {
        server.reply(Reply::sse(
            message_start("msg_1", 20)
                + &tool_use_block(0, "toolu_1", "edit", pieces)
                + &message_end("tool_use", 15),
        ));

        let events = collect(ask_with_tools(&server)).await;

        assert_eq!(partial_inputs(&events), expected, "{pieces:?}");
        let Some(StreamEvent::End(end)) = events.last() else {
            panic!("o stream não terminou com o fim: {events:?}");
        };
        assert_eq!(
            end.content,
            [tool_use(
                "toolu_1",
                "edit",
                expected.last().unwrap().clone()
            )],
            "{pieces:?}"
        );
    }
}

#[tokio::test]
async fn every_cut_of_an_input_is_shown_as_valid_json() {
    let input = r#"{
        "path": "src/fio \"da\" meada.rs",
        "escapes": "tab\t barra\\ \u00e9 \ud83e\uddf5 🧵",
        "numbers": [0, -1, 2.5, -3.25e-2, 4E+3, 10],
        "flags": { "force": true, "dry": false, "previous": null },
        "edits": [ { "old": "a", "new": "" }, [], {} ],
        "empty": ""
    }"#;
    let pieces: Vec<String> = input.chars().map(String::from).collect();
    let pieces: Vec<&str> = pieces.iter().map(String::as_str).collect();
    let server = TestServer::start().await;
    server.reply(Reply::sse(
        message_start("msg_1", 20)
            + &tool_use_block(0, "toolu_1", "edit", &pieces)
            + &message_end("tool_use", 15),
    ));

    let events = collect(ask_with_tools(&server)).await;

    let shown = partial_inputs(&events);
    let whole: Value = serde_json::from_str(input).unwrap();
    assert_eq!(shown.len(), pieces.len());
    assert_eq!(shown.last(), Some(&whole));
    assert!(
        events.contains(&StreamEvent::ToolUseDone {
            index: 0,
            id: "toolu_1".to_owned(),
            name: "edit".to_owned(),
            input: whole,
        }),
        "{events:?}"
    );
}

#[tokio::test]
async fn an_input_that_is_not_json_at_the_end_of_the_block_fails_as_internal() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(
        message_start("msg_1", 20)
            + &tool_use_block(0, "toolu_1", "read_file", &[r#"{"path": "a.rs""#, "}}"])
            + &message_end("tool_use", 15),
    ));

    let events = collect(ask_with_tools(&server)).await;

    let (failure, end) = failed(&events);
    assert_eq!(failure.category, FailureCategory::Internal);
    assert_eq!(failure.status, None);
    assert!(
        failure.message.contains("read_file") && failure.message.contains("toolu_1"),
        "{}",
        failure.message
    );
    assert_eq!(
        end.content,
        [tool_use("toolu_1", "read_file", json!({ "path": "a.rs" }))]
    );
}

#[tokio::test]
async fn tool_uses_between_texts_keep_their_order_and_each_its_own_input() {
    let server = TestServer::start().await;
    let open = |index, id: &str, name: &str| {
        block_start(
            index,
            json!({ "type": "tool_use", "id": id, "name": name, "input": {} }),
        )
    };
    server.reply(Reply::sse(
        message_start("msg_1", 20)
            + &text_block(0, &["Vou ler."])
            + &open(1, "toolu_1", "read_file")
            + &input_delta(1, r#"{"path": "a"#)
            + &text_block(2, &["E depois."])
            // Duas chamadas abertas ao mesmo tempo, com os pedaços misturados.
            + &open(3, "toolu_2", "read_file")
            + &input_delta(3, r#"{"path": "b.rs"}"#)
            + &input_delta(1, r#".rs"}"#)
            + &block_stop(3)
            + &block_stop(1)
            // Uma tool sem parâmetros manda o input vazio.
            + &tool_use_block(4, "toolu_3", "list_dir", &[""])
            + &message_end("tool_use", 30),
    ));

    let events = collect(ask_with_tools(&server)).await;

    let start = |index, id: &str, name: &str| StreamEvent::ToolUseStart {
        index,
        id: id.to_owned(),
        name: name.to_owned(),
    };
    let input = |index, input| StreamEvent::ToolUseInput { index, input };
    let done = |index, id: &str, name: &str, input| StreamEvent::ToolUseDone {
        index,
        id: id.to_owned(),
        name: name.to_owned(),
        input,
    };
    assert_eq!(
        events,
        [
            StreamEvent::MessageStart {
                id: "msg_1".to_owned()
            },
            StreamEvent::Usage(usage(20, 1)),
            StreamEvent::Text {
                index: 0,
                text: "Vou ler.".to_owned()
            },
            start(1, "toolu_1", "read_file"),
            input(1, json!({ "path": "a" })),
            StreamEvent::Text {
                index: 2,
                text: "E depois.".to_owned()
            },
            start(3, "toolu_2", "read_file"),
            input(3, json!({ "path": "b.rs" })),
            input(1, json!({ "path": "a.rs" })),
            done(3, "toolu_2", "read_file", json!({ "path": "b.rs" })),
            done(1, "toolu_1", "read_file", json!({ "path": "a.rs" })),
            start(4, "toolu_3", "list_dir"),
            done(4, "toolu_3", "list_dir", json!({})),
            StreamEvent::Usage(usage(20, 30)),
            StreamEvent::End(StreamEnd {
                outcome: Outcome::Completed {
                    stop: StopReason::ToolUse
                },
                content: vec![
                    text("Vou ler."),
                    tool_use("toolu_1", "read_file", json!({ "path": "a.rs" })),
                    text("E depois."),
                    tool_use("toolu_2", "read_file", json!({ "path": "b.rs" })),
                    tool_use("toolu_3", "list_dir", json!({})),
                ],
                usage: Some(usage(20, 30)),
                attempts: vec![usage(20, 30)],
            }),
        ]
    );
}

#[tokio::test]
async fn the_tool_uses_and_results_of_the_transcript_go_with_the_call_id_and_the_error_flag() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(
        message_start("msg_2", 40) + &message_end("end_turn", 1),
    ));
    let result = |id: &str, content: &str, is_error| ContentBlock::ToolResult {
        tool_use_id: id.to_owned(),
        content: content.to_owned(),
        is_error,
    };
    let mut request = Request::new(
        MODEL,
        vec![
            message(Role::User, "Leia os dois"),
            blocks(
                Role::Assistant,
                vec![
                    text("Lendo."),
                    tool_use("toolu_1", "read_file", json!({ "path": "a.rs" })),
                    tool_use("toolu_2", "read_file", json!({ "path": "b.rs" })),
                ],
            ),
            blocks(
                Role::User,
                vec![
                    result("toolu_1", "fn main() {}", false),
                    result("toolu_2", "arquivo não encontrado", true),
                ],
            ),
        ],
        1024,
    );
    request.tools = vec![read_file_tool()];

    collect(provider(&server).stream(request, CancellationToken::new())).await;

    let requests = server.requests();
    assert_eq!(
        requests[0].json()["messages"],
        json!([
            { "role": "user", "content": [{ "type": "text", "text": "Leia os dois" }] },
            {
                "role": "assistant",
                "content": [
                    { "type": "text", "text": "Lendo." },
                    { "type": "tool_use", "id": "toolu_1", "name": "read_file", "input": { "path": "a.rs" } },
                    { "type": "tool_use", "id": "toolu_2", "name": "read_file", "input": { "path": "b.rs" } },
                ]
            },
            {
                "role": "user",
                "content": [
                    { "type": "tool_result", "tool_use_id": "toolu_1", "content": "fn main() {}", "is_error": false },
                    { "type": "tool_result", "tool_use_id": "toolu_2", "content": "arquivo não encontrado", "is_error": true },
                ]
            },
        ])
    );
}

#[tokio::test]
async fn cancelling_with_tool_uses_open_lists_those_calls_in_the_cancelled_end() {
    let server = TestServer::start().await;
    server.reply(
        Reply::sse(
            message_start("msg_1", 20)
                + &tool_use_block(0, "toolu_1", "read_file", &[r#"{"path": "a.rs"}"#])
                + &block_start(
                    1,
                    json!({ "type": "tool_use", "id": "toolu_2", "name": "write_file", "input": {} }),
                )
                + &input_delta(1, r#"{"path": "b.rs", "text": "fn ma"#)
                + &block_start(
                    2,
                    json!({ "type": "tool_use", "id": "toolu_3", "name": "list_dir", "input": {} }),
                ),
        )
        .ending(Ending::Hang),
    );
    let cancel = CancellationToken::new();
    let mut request = Request::new(MODEL, vec![message(Role::User, "Escreva o b")], 1024);
    request.tools = vec![read_file_tool()];
    let mut stream = provider(&server).stream(request, cancel.clone());

    while let Some(event) = next(&mut stream).await {
        if matches!(event, StreamEvent::ToolUseStart { index: 2, .. }) {
            break;
        }
    }
    cancel.cancel();

    assert_eq!(
        next(&mut stream).await,
        Some(StreamEvent::End(StreamEnd {
            outcome: Outcome::Cancelled,
            content: vec![
                tool_use("toolu_1", "read_file", json!({ "path": "a.rs" })),
                tool_use(
                    "toolu_2",
                    "write_file",
                    json!({ "path": "b.rs", "text": "fn ma" })
                ),
                tool_use("toolu_3", "list_dir", json!({})),
            ],
            usage: Some(usage(20, 1)),
            attempts: vec![usage(20, 1)],
        }))
    );
    assert_eq!(next(&mut stream).await, None);
}
