//! A compactação do servidor na Responses API (H18): o request pede a compactação no gatilho, o
//! item `compaction` cifrado chega no stream e volta no request seguinte no lugar dos itens que ele
//! resume.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use common::anthropic::text;
use common::openai::{
    MODEL, compaction_item, compaction_json, completed, created, message_item, message_json,
    provider, usage_json,
};
use common::{Reply, TestServer, collect, message};
use serde_json::{Value, json};
use trama_core::{NativeCompaction, Role};
use trama_llm::{CancellationToken, Provider, Request, StreamEvent};

fn answer(text: &str) -> String {
    created("resp_1")
        + &message_item(0, "msg_1", &[text])
        + &completed(
            "resp_1",
            json!([message_json("msg_1", text)]),
            usage_json(3, 0, 2),
        )
}

/// O corpo do único request que o servidor recebeu para este request.
async fn sent_body(request: Request) -> Value {
    let server = TestServer::start().await;
    server.reply(Reply::sse(answer("Oi")));
    collect(provider(&server).stream(request, CancellationToken::new())).await;
    let requests = server.requests();
    assert_eq!(requests.len(), 1);
    requests[0].json()
}

#[tokio::test]
async fn the_request_asks_for_compaction_at_the_trigger() {
    let mut request = Request::new(MODEL, vec![message(Role::User, "Oi")], 1024);
    request.compact_at = Some(200_000);

    let body = sent_body(request).await;

    assert_eq!(
        body["context_management"],
        json!([{ "type": "compaction", "compact_threshold": 200_000 }])
    );
}

#[tokio::test]
async fn without_the_trigger_the_request_does_not_ask_for_compaction() {
    let request = Request::new(MODEL, vec![message(Role::User, "Oi")], 1024);

    let body = sent_body(request).await;

    assert!(body.get("context_management").is_none(), "{body}");
}

#[tokio::test]
async fn the_compacted_start_is_the_first_input_item() {
    let mut request = Request::new(
        MODEL,
        vec![
            message(Role::Assistant, "Feito."),
            message(Role::User, "E agora?"),
        ],
        1024,
    );
    request.compacted = Some(NativeCompaction::Responses {
        id: Some("cmp_1".to_owned()),
        encrypted_content: "cifrado".to_owned(),
    });

    let body = sent_body(request).await;

    assert_eq!(
        body["input"],
        json!([
            { "type": "compaction", "id": "cmp_1", "encrypted_content": "cifrado" },
            { "type": "message", "role": "assistant", "content": "Feito." },
            { "type": "message", "role": "user", "content": "E agora?" },
        ])
    );
}

#[tokio::test]
async fn a_compaction_item_in_the_stream_arrives_and_stays_out_of_the_content() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(
        created("resp_1")
            + &compaction_item(0, "cmp_1", "cifrado")
            + &message_item(1, "msg_1", &["Continuando."])
            + &completed(
                "resp_1",
                json!([
                    compaction_json("cmp_1", "cifrado"),
                    message_json("msg_1", "Continuando.")
                ]),
                usage_json(3, 0, 2),
            ),
    ));
    let request = Request::new(MODEL, vec![message(Role::User, "Oi")], 1024);

    let events = collect(provider(&server).stream(request, CancellationToken::new())).await;

    let compacted: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            StreamEvent::Compacted { native, .. } => Some(native.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(
        compacted,
        [NativeCompaction::Responses {
            id: Some("cmp_1".to_owned()),
            encrypted_content: "cifrado".to_owned()
        }]
    );
    let Some(StreamEvent::End(end)) = events.last() else {
        panic!("o stream não terminou com o fim: {events:?}");
    };
    assert_eq!(end.content, [text("Continuando.")]);
}
