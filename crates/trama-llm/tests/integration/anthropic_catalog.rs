//! O catálogo de modelos da Anthropic, o thinking de cada modelo, os headers por modelo e por
//! workspace e a contagem de tokens, contra o servidor local de teste.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::time::Duration;

use common::{Ending, Reply, TestServer, collect, message, sse};
use serde_json::{Value, json};
use trama_core::{ContentBlock, FailureCategory, Reasoning, Role};
use trama_llm::anthropic::{self, Workspace};
use trama_llm::{
    Anthropic, CancellationToken, Effort, Model, Provider, Request, StreamEvent, Thinking,
    ThinkingMode,
};

fn provider(server: &TestServer) -> Anthropic {
    Anthropic::new("chave-de-teste").with_base_url(server.base_url())
}

/// Um modelo como a listagem da API o descreve.
fn listed(id: &str, capabilities: Value) -> Value {
    json!({
        "type": "model", "id": id, "display_name": format!("Nome de {id}"),
        "created_at": "2026-10-01T00:00:00Z",
        "max_input_tokens": 1_000_000, "max_tokens": 128_000,
        "capabilities": capabilities,
    })
}

/// As capabilities de thinking e de esforço, com os níveis de esforço que o modelo aceita.
fn capabilities(thinking: bool, adaptive: bool, efforts: &[&str]) -> Value {
    let mut effort = json!({ "supported": !efforts.is_empty() });
    for level in ["low", "medium", "high", "xhigh", "max"] {
        effort[level] = json!({ "supported": efforts.contains(&level) });
    }
    json!({
        "image_input": { "supported": true },
        "thinking": {
            "supported": thinking,
            "types": { "enabled": { "supported": thinking && !adaptive }, "adaptive": { "supported": adaptive } }
        },
        "effort": effort,
    })
}

fn page(models: Vec<Value>, has_more: bool) -> Reply {
    let last = models.last().map(|model| model["id"].clone());
    let first = models.first().map(|model| model["id"].clone());
    Reply::json(
        200,
        json!({ "data": models, "has_more": has_more, "first_id": first, "last_id": last }),
    )
}

fn model(id: &str, thinking: ThinkingMode, efforts: Vec<Effort>) -> Model {
    Model {
        display_name: format!("Nome de {id}"),
        context_window: Some(1_000_000),
        max_output_tokens: Some(128_000),
        thinking,
        efforts,
        ..Model::new(id)
    }
}

#[tokio::test]
async fn the_models_come_from_the_listing_with_what_each_one_supports() {
    let server = TestServer::start().await;
    server.reply(page(
        vec![
            listed(
                "modelo-adaptativo",
                capabilities(true, true, &["low", "medium", "high", "xhigh", "max"]),
            ),
            listed("modelo-com-orcamento", capabilities(true, false, &[])),
        ],
        true,
    ));
    server.reply(page(
        vec![
            listed(
                "modelo-sem-thinking",
                capabilities(false, false, &["low", "high"]),
            ),
            json!({ "type": "model", "id": "modelo-antigo", "display_name": "Modelo antigo" }),
        ],
        false,
    ));

    let models = provider(&server).models().await.unwrap();

    assert_eq!(
        models,
        [
            model(
                "modelo-adaptativo",
                ThinkingMode::Adaptive,
                vec![
                    Effort::Low,
                    Effort::Medium,
                    Effort::High,
                    Effort::XHigh,
                    Effort::Max
                ],
            ),
            model(
                "modelo-com-orcamento",
                ThinkingMode::Budget { tokens: 4096 },
                vec![]
            ),
            model(
                "modelo-sem-thinking",
                ThinkingMode::None,
                vec![Effort::Low, Effort::High]
            ),
            Model {
                display_name: "Modelo antigo".to_owned(),
                ..Model::new("modelo-antigo")
            },
        ]
    );
    let requests = server.requests();
    let paths: Vec<_> = requests
        .iter()
        .map(|request| request.path.as_str())
        .collect();
    assert_eq!(
        paths,
        [
            "/v1/models?limit=1000",
            "/v1/models?limit=1000&after_id=modelo-com-orcamento"
        ]
    );
    for request in &requests {
        assert_eq!(request.method, "GET");
        assert_eq!(request.header("x-api-key"), Some("chave-de-teste"));
        assert_eq!(request.header("anthropic-version"), Some("2023-06-01"));
    }
}

const FAST: &str = "fast-mode-2026-02-01";
const COMPACT: &str = "compact-2026-01-12";
const BINDING: &str = "thinking-binding-controls-2026-08-01";

/// Os betas de cada id de modelo, pela tabela da referência.
const BETAS: &[(&str, &[&str])] = &[
    ("claude-opus-5", &[FAST, COMPACT]),
    ("claude-opus-4-8", &[FAST, COMPACT]),
    ("claude-opus-5-5", &[FAST, COMPACT, BINDING]),
    ("claude-fable-5-2", &[FAST, COMPACT, BINDING]),
    ("claude-mythos-5-2", &[FAST, COMPACT, BINDING]),
    ("claude-fable-5-1", &[COMPACT, BINDING]),
    ("claude-haiku-5-5", &[COMPACT, BINDING]),
    ("claude-sonnet-5-5", &[COMPACT, BINDING]),
    ("claude-fable-5", &[COMPACT]),
    ("claude-mythos-5", &[COMPACT]),
    ("claude-mythos-5-1", &[COMPACT]),
    ("claude-mythos-preview", &[COMPACT]),
    ("claude-opus-4-7", &[COMPACT]),
    ("claude-opus-4-6", &[COMPACT]),
    ("claude-sonnet-5", &[COMPACT]),
    ("claude-sonnet-4-6", &[COMPACT]),
    ("claude-haiku-4-5", &[]),
    ("claude-opus-4-5-20251101", &[]),
];

#[tokio::test]
async fn each_model_in_the_catalog_carries_the_betas_of_its_id() {
    let server = TestServer::start().await;
    let listing = BETAS
        .iter()
        .map(|(id, _)| listed(id, capabilities(true, true, &["high"])))
        .collect();
    server.reply(page(listing, false));

    let models = provider(&server).models().await.unwrap();

    let betas: Vec<(&str, Vec<&str>)> = models
        .iter()
        .map(|model| {
            let betas = model.betas.iter().map(String::as_str).collect();
            (model.id.as_str(), betas)
        })
        .collect();
    let expected: Vec<(&str, Vec<&str>)> = BETAS
        .iter()
        .map(|(id, betas)| (*id, betas.to_vec()))
        .collect();
    assert_eq!(betas, expected);
}

#[tokio::test]
async fn the_request_of_each_model_sends_its_betas_together_in_one_header() {
    let server = TestServer::start().await;

    for (id, betas) in BETAS {
        server.reply(Reply::sse(finished()));
        let request = Request::new(*id, vec![message(Role::User, "Oi")], 8192);
        collect(provider(&server).stream(request, CancellationToken::new())).await;

        let sent = server.requests().pop().unwrap();
        let expected = (!betas.is_empty()).then(|| betas.join(","));
        assert_eq!(sent.header("anthropic-beta"), expected.as_deref(), "{id}");
    }
}

/// Uma resposta mínima e concluída da Messages API, sem conteúdo.
fn finished() -> String {
    sse(
        "message_start",
        json!({
            "type": "message_start",
            "message": { "id": "msg_1", "usage": { "input_tokens": 1, "output_tokens": 1 } }
        }),
    ) + &sse(
        "message_delta",
        json!({ "type": "message_delta", "delta": { "stop_reason": "end_turn" }, "usage": { "output_tokens": 1 } }),
    ) + &sse("message_stop", json!({ "type": "message_stop" }))
}

#[tokio::test]
async fn thinking_follows_the_mode_the_model_announces_with_the_effort_it_accepts() {
    let server = TestServer::start().await;
    server.reply(page(
        vec![
            listed(
                "modelo-adaptativo",
                capabilities(true, true, &["low", "high"]),
            ),
            listed("modelo-com-orcamento", capabilities(true, false, &[])),
            listed("modelo-sem-thinking", capabilities(false, false, &[])),
        ],
        false,
    ));
    let provider = provider(&server);
    let models = provider.models().await.unwrap();
    let cases = [
        (
            &models[0],
            Some(Effort::High),
            json!({ "type": "adaptive", "display": "summarized" }),
            Some(json!({ "effort": "high" })),
        ),
        (
            &models[0],
            Some(Effort::Max),
            json!({ "type": "adaptive", "display": "summarized" }),
            None,
        ),
        (
            &models[0],
            None,
            json!({ "type": "adaptive", "display": "summarized" }),
            None,
        ),
        (
            &models[1],
            Some(Effort::High),
            json!({ "type": "enabled", "budget_tokens": 4096, "display": "summarized" }),
            None,
        ),
        (&models[2], Some(Effort::High), Value::Null, None),
    ];

    for (model, effort, thinking, output_config) in cases {
        server.reply(Reply::sse(finished()));
        let mut request = Request::new(&model.id, vec![message(Role::User, "Oi")], 8192);
        request.thinking = model.thinking_with(effort);
        collect(provider.stream(request, CancellationToken::new())).await;

        let body = server.requests().pop().unwrap().json();
        let case = format!("{} com {effort:?}", model.id);
        assert_eq!(body["thinking"], thinking, "{case}");
        assert_eq!(body.get("output_config"), output_config.as_ref(), "{case}");
        assert_eq!(body["max_tokens"], 8192, "{case}");
    }
}

#[tokio::test]
async fn a_request_with_thinking_asks_for_the_summary_and_it_arrives_as_thinking_text() {
    let server = TestServer::start().await;
    let block = |index: usize, kind: &str, delta: Value| {
        sse(
            kind,
            json!({ "type": kind, "index": index, "delta": delta, "content_block": delta }),
        )
    };
    server.reply(Reply::sse(
        sse(
            "message_start",
            json!({
                "type": "message_start",
                "message": { "id": "msg_1", "usage": { "input_tokens": 1, "output_tokens": 1 } }
            }),
        ) + &block(
            0,
            "content_block_start",
            json!({ "type": "thinking", "thinking": "", "signature": "" }),
        ) + &block(
            0,
            "content_block_delta",
            json!({ "type": "thinking_delta", "thinking": "Resumo: a pessoa " }),
        ) + &block(
            0,
            "content_block_delta",
            json!({ "type": "thinking_delta", "thinking": "quer um oi." }),
        ) + &block(
            0,
            "content_block_delta",
            json!({ "type": "signature_delta", "signature": "c2lnbmF0dXJh" }),
        ) + &sse(
            "content_block_stop",
            json!({ "type": "content_block_stop", "index": 0 }),
        ) + &sse(
            "message_delta",
            json!({ "type": "message_delta", "delta": { "stop_reason": "end_turn" }, "usage": { "output_tokens": 9 } }),
        ) + &sse("message_stop", json!({ "type": "message_stop" })),
    ));
    let mut request = Request::new("claude-opus-5-5", vec![message(Role::User, "Oi")], 8192);
    request.thinking = Thinking::Adaptive { effort: None };

    let events = collect(provider(&server).stream(request, CancellationToken::new())).await;

    let body = server.requests().pop().unwrap().json();
    assert_eq!(
        body["thinking"],
        json!({ "type": "adaptive", "display": "summarized" })
    );
    let summary: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            StreamEvent::Thinking { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(summary, ["Resumo: a pessoa ", "quer um oi."]);
    let Some(StreamEvent::End(end)) = events.last() else {
        panic!("o stream não terminou com o fim: {events:?}");
    };
    assert_eq!(
        end.content,
        [ContentBlock::Thinking(Reasoning::Anthropic {
            thinking: "Resumo: a pessoa quer um oi.".to_owned(),
            signature: "c2lnbmF0dXJh".to_owned(),
        })]
    );
}

#[tokio::test]
async fn thinking_and_redacted_thinking_go_back_in_the_next_request_intact_and_in_order() {
    let server = TestServer::start().await;
    let block_start = |index: usize, block: Value| {
        sse(
            "content_block_start",
            json!({ "type": "content_block_start", "index": index, "content_block": block }),
        )
    };
    let delta = |index: usize, delta: Value| {
        sse(
            "content_block_delta",
            json!({ "type": "content_block_delta", "index": index, "delta": delta }),
        )
    };
    let block_stop = |index: usize| {
        sse(
            "content_block_stop",
            json!({ "type": "content_block_stop", "index": index }),
        )
    };
    let start = sse(
        "message_start",
        json!({
            "type": "message_start",
            "message": { "id": "msg_1", "usage": { "input_tokens": 1, "output_tokens": 1 } }
        }),
    );
    let end = sse(
        "message_delta",
        json!({ "type": "message_delta", "delta": { "stop_reason": "end_turn" }, "usage": { "output_tokens": 9 } }),
    ) + &sse("message_stop", json!({ "type": "message_stop" }));
    server.reply(Reply::sse(
        start
            // Com `display: "omitted"`, o thinking chega sem texto, só com a assinatura.
            + &block_start(0, json!({ "type": "thinking", "thinking": "", "signature": "" }))
            + &delta(0, json!({ "type": "signature_delta", "signature": "c2lnbmF0dXJh/+==" }))
            + &block_stop(0)
            + &block_start(1, json!({ "type": "redacted_thinking", "data": "RW5jcnlwdGVk/+==" }))
            + &block_stop(1)
            + &block_start(2, json!({ "type": "thinking", "thinking": "", "signature": "" }))
            + &delta(2, json!({ "type": "thinking_delta", "thinking": "Penso " }))
            + &delta(2, json!({ "type": "thinking_delta", "thinking": "  com espaços\n" }))
            + &delta(2, json!({ "type": "signature_delta", "signature": "b3V0cmE=" }))
            + &block_stop(2)
            + &block_start(3, json!({ "type": "text", "text": "" }))
            + &delta(3, json!({ "type": "text_delta", "text": "Pronto." }))
            + &block_stop(3)
            + &end,
    ));
    let provider = provider(&server);
    let first = vec![message(Role::User, "Oi")];
    let events = collect(provider.stream(
        Request::new("claude-opus-5-5", first.clone(), 8192),
        CancellationToken::new(),
    ))
    .await;
    let Some(StreamEvent::End(end)) = events.last() else {
        panic!("o stream não terminou com o fim: {events:?}");
    };
    assert_eq!(
        end.content,
        [
            ContentBlock::Thinking(Reasoning::Anthropic {
                thinking: String::new(),
                signature: "c2lnbmF0dXJh/+==".to_owned(),
            }),
            ContentBlock::Thinking(Reasoning::AnthropicRedacted {
                data: "RW5jcnlwdGVk/+==".to_owned(),
            }),
            ContentBlock::Thinking(Reasoning::Anthropic {
                thinking: "Penso   com espaços\n".to_owned(),
                signature: "b3V0cmE=".to_owned(),
            }),
            ContentBlock::Text {
                text: "Pronto.".to_owned()
            },
        ]
    );

    let mut answer = message(Role::Assistant, "");
    answer.content = end.content.clone();
    let mut transcript = first;
    transcript.push(answer);
    transcript.push(message(Role::User, "E agora?"));
    server.reply(Reply::sse(finished()));
    collect(provider.stream(
        Request::new("claude-opus-5-5", transcript, 8192),
        CancellationToken::new(),
    ))
    .await;

    let body = server.requests().pop().unwrap().json();
    assert_eq!(
        body["messages"][1],
        json!({
            "role": "assistant",
            "content": [
                { "type": "thinking", "thinking": "", "signature": "c2lnbmF0dXJh/+==" },
                { "type": "redacted_thinking", "data": "RW5jcnlwdGVk/+==" },
                { "type": "thinking", "thinking": "Penso   com espaços\n", "signature": "b3V0cmE=" },
                { "type": "text", "text": "Pronto." },
            ]
        })
    );
}

fn api_error(status: u16, kind: &str, message: &str) -> Reply {
    Reply::json(
        status,
        json!({ "type": "error", "error": { "type": kind, "message": message } }),
    )
}

fn workspace(id: &str, name: &str) -> Value {
    json!({
        "type": "workspace", "id": id, "name": name, "display_color": "#6C5BB9",
        "created_at": "2026-01-01T00:00:00Z", "archived_at": null
    })
}

#[tokio::test]
async fn a_key_that_requires_a_workspace_lists_them_and_the_chosen_one_goes_in_every_request() {
    let server = TestServer::start().await;
    server.reply(api_error(
        400,
        "invalid_request_error",
        "This API key is not scoped to a workspace. Set the `anthropic-workspace-id` header.",
    ));
    server.reply(Reply::json(
        200,
        json!({
            "data": [workspace("wrkspc_01", "Produção")],
            "has_more": true, "first_id": "wrkspc_01", "last_id": "wrkspc_01"
        }),
    ));
    server.reply(Reply::json(
        200,
        json!({
            "data": [workspace("wrkspc_02", "Testes")],
            "has_more": false, "first_id": "wrkspc_02", "last_id": "wrkspc_02"
        }),
    ));
    server.reply(page(
        vec![listed(
            "claude-opus-5-5",
            capabilities(true, true, &["high"]),
        )],
        false,
    ));
    server.reply(Reply::sse(finished()));
    let provider = provider(&server);

    let failure = provider.models().await.unwrap_err();
    assert!(anthropic::needs_workspace(&failure), "{failure:?}");
    let workspaces = provider.workspaces().await.unwrap();
    assert_eq!(
        workspaces,
        [
            Workspace {
                id: "wrkspc_01".to_owned(),
                name: "Produção".to_owned()
            },
            Workspace {
                id: "wrkspc_02".to_owned(),
                name: "Testes".to_owned()
            },
        ]
    );
    let provider = provider.with_workspace(&workspaces[1].id);
    let models = provider.models().await.unwrap();
    let request = Request::new(&models[0].id, vec![message(Role::User, "Oi")], 8192);
    collect(provider.stream(request, CancellationToken::new())).await;

    let requests = server.requests();
    let sent: Vec<_> = requests
        .iter()
        .map(|request| {
            (
                request.method.as_str(),
                request.path.as_str(),
                request.header("x-api-key"),
                request.header("anthropic-workspace-id"),
            )
        })
        .collect();
    let key = Some("chave-de-teste");
    assert_eq!(
        sent,
        [
            ("GET", "/v1/models?limit=1000", key, None),
            ("GET", "/v1/organizations/workspaces?limit=100", key, None),
            (
                "GET",
                "/v1/organizations/workspaces?limit=100&after_id=wrkspc_01",
                key,
                None
            ),
            ("GET", "/v1/models?limit=1000", key, Some("wrkspc_02")),
            ("POST", "/v1/messages", key, Some("wrkspc_02")),
        ]
    );
}

#[tokio::test]
async fn only_the_failures_about_the_workspace_ask_to_choose_one() {
    let server = TestServer::start().await;
    let cases = [
        (
            api_error(
                400,
                "invalid_request_error",
                "This API key is not scoped to a workspace. Set the `anthropic-workspace-id` header.",
            ),
            true,
        ),
        (
            api_error(404, "not_found_error", "Workspace `wrkspc_99` not found."),
            true,
        ),
        (
            api_error(401, "authentication_error", "invalid x-api-key"),
            false,
        ),
        (
            api_error(404, "not_found_error", "model: claude-inexistente"),
            false,
        ),
    ];

    for (reply, expected) in cases {
        server.reply(reply);
        let failure = provider(&server).models().await.unwrap_err();
        assert_eq!(
            anthropic::needs_workspace(&failure),
            expected,
            "{failure:?}"
        );
    }
}

#[tokio::test]
async fn the_remote_count_sends_the_request_as_the_stream_would_without_the_output_settings() {
    let server = TestServer::start().await;
    server.reply(Reply::json(200, json!({ "input_tokens": 1234 })));
    let provider = provider(&server).with_workspace("wrkspc_01");
    let mut request = Request::new(
        "claude-opus-5-5",
        vec![
            message(Role::User, "Oi"),
            message(Role::Assistant, "Olá!"),
            message(Role::User, "Conte os tokens."),
        ],
        8192,
    );
    request.system = Some("Você é o Trama.".to_owned());
    request.thinking = Thinking::Adaptive {
        effort: Some(Effort::High),
    };

    let tokens = provider.count_tokens(&request).await.unwrap();

    assert_eq!(tokens, 1234);
    let requests = server.requests();
    assert_eq!(requests.len(), 1);
    let sent = &requests[0];
    assert_eq!(sent.method, "POST");
    assert_eq!(sent.path, "/v1/messages/count_tokens");
    assert_eq!(sent.header("x-api-key"), Some("chave-de-teste"));
    assert_eq!(sent.header("anthropic-version"), Some("2023-06-01"));
    assert_eq!(sent.header("content-type"), Some("application/json"));
    assert_eq!(
        sent.header("anthropic-beta"),
        Some("fast-mode-2026-02-01,compact-2026-01-12,thinking-binding-controls-2026-08-01")
    );
    assert_eq!(sent.header("anthropic-workspace-id"), Some("wrkspc_01"));
    assert_eq!(
        sent.json(),
        json!({
            "model": "claude-opus-5-5",
            "system": "Você é o Trama.",
            "thinking": { "type": "adaptive", "display": "summarized" },
            "messages": [
                { "role": "user", "content": [{ "type": "text", "text": "Oi" }] },
                { "role": "assistant", "content": [{ "type": "text", "text": "Olá!" }] },
                { "role": "user", "content": [{ "type": "text", "text": "Conte os tokens." }] },
            ]
        })
    );
}

#[tokio::test(start_paused = true)]
async fn the_remote_count_gives_up_after_20_seconds_as_a_timeout() {
    let server = TestServer::start().await;
    server.reply(Reply::json(200, json!({ "input_tokens": 1 })).ending(Ending::Hang));
    let request = Request::new("claude-opus-5-5", vec![message(Role::User, "Oi")], 8192);
    let started = tokio::time::Instant::now();
    // Com o relógio parado, o tempo pula para o próximo timer enquanto a conexão abre: o timeout
    // de conexão, de 10 s, dispararia antes do da contagem.
    let provider = provider(&server).with_connect_timeout(Duration::from_secs(60));

    let failure = provider.count_tokens(&request).await.unwrap_err();

    assert_eq!(failure.category, FailureCategory::Timeout);
    assert_eq!(failure.status, None);
    let waited = started.elapsed();
    assert!(
        (Duration::from_secs(20)..Duration::from_secs(21)).contains(&waited),
        "{waited:?}"
    );
}
