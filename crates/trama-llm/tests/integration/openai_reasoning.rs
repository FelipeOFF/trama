//! O raciocínio que o request da `OpenAI` pede, pelas capacidades do modelo no catálogo (F30).

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use common::openai::{
    catalog, catalog_model, completed, created, listing, usage_json, with_catalog,
};
use common::{Reply, TestServer, collect, message};
use serde_json::{Value, json};
use trama_core::Role;
use trama_llm::{CancellationToken, Effort, Model, OpenAi, Provider, Request, Thinking};

/// A API e o backend do `ChatGPT`, com o catálogo já lido: o gpt-5.6-sol da tabela fixa, um modelo
/// do catálogo que aceita `none` e um que não aceita.
async fn models() -> (TestServer, OpenAi, Vec<Model>) {
    let api = TestServer::start().await;
    let chatgpt = TestServer::start().await;
    api.reply(listing(&["gpt-5.6-sol", "com-none", "sem-none"]));
    chatgpt.reply(catalog(vec![
        catalog_model(
            "com-none",
            &["none", "low", "medium", "high"],
            Some("high"),
            1000,
        ),
        catalog_model("sem-none", &["low", "medium"], None, 1000),
    ]));
    let provider = with_catalog(&api, &chatgpt);
    let models = provider.models().await.unwrap();
    (api, provider, models)
}

/// O `reasoning` do corpo do request com esse thinking.
async fn reasoning(
    api: &TestServer,
    provider: &OpenAi,
    model: &Model,
    thinking: Thinking,
) -> Value {
    api.reply(Reply::sse(
        created("resp_1") + &completed("resp_1", json!([]), usage_json(1, 0, 1)),
    ));
    let mut request = Request::new(&model.id, vec![message(Role::User, "Oi")], 1024);
    request.thinking = thinking;
    collect(provider.stream(request, CancellationToken::new())).await;
    let body = api.requests().pop().unwrap().json();
    body.get("reasoning").cloned().unwrap_or(Value::Null)
}

#[tokio::test]
async fn with_thinking_the_request_asks_for_the_chosen_effort_or_the_model_default_and_the_summary()
{
    let (api, provider, models) = models().await;
    let [sol, with_none, without_none] = &models[..] else {
        panic!("a listagem mudou: {models:?}");
    };
    let cases = [
        (sol, Some(Effort::Max), "max"),
        (sol, None, "low"),
        // O sol não aceita `minimal`: vale o padrão dele.
        (sol, Some(Effort::Minimal), "low"),
        (with_none, None, "high"),
        (with_none, Some(Effort::Low), "low"),
        (without_none, None, "medium"),
    ];

    for (model, effort, sent) in cases {
        let thinking = model.thinking_with(effort);

        let reasoning = reasoning(&api, &provider, model, thinking).await;

        assert_eq!(
            reasoning,
            json!({ "effort": sent, "summary": "auto" }),
            "{} com {effort:?}",
            model.id
        );
    }
}

#[tokio::test]
async fn with_thinking_off_the_request_asks_for_no_effort_only_when_the_model_accepts_it() {
    let (api, provider, models) = models().await;
    let cases = [
        ("gpt-5.6-sol", Value::Null),
        ("com-none", json!({ "effort": "none" })),
        ("sem-none", Value::Null),
    ];

    for ((id, sent), model) in cases.into_iter().zip(&models) {
        assert_eq!(model.id, id);

        let reasoning = reasoning(&api, &provider, model, model.thinking_off()).await;

        assert_eq!(reasoning, sent, "{id}");
    }
}
