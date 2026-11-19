//! A listagem de modelos da `OpenAI` (F24) e as capacidades de cada modelo, da tabela fixa e do
//! catálogo do backend do `ChatGPT` (F30).

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

mod common;

use common::openai::{api_error, catalog, catalog_model, listing, provider, with_catalog};
use std::time::Duration;

use common::{Ending, Reply, TestServer};
use serde_json::json;
use trama_core::FailureCategory;
use trama_llm::{Effort, Failure, Model, Provider, ThinkingMode};

#[tokio::test]
async fn the_models_come_from_the_listing_with_the_key() {
    let server = TestServer::start().await;
    let chatgpt = TestServer::start().await;
    server.reply(listing(&["gpt-6-astra", "gpt-6-luna"]));
    chatgpt.reply(catalog(vec![]));

    let models = with_catalog(&server, &chatgpt).models().await;

    assert_eq!(
        models,
        Ok(vec![
            openai_model("gpt-6-astra"),
            openai_model("gpt-6-luna")
        ])
    );
    let requests = server.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].method, "GET");
    assert_eq!(requests[0].path, "/models");
    assert_eq!(
        requests[0].header("authorization"),
        Some("Bearer chave-de-teste")
    );
}

#[tokio::test]
async fn a_failed_listing_is_classified_like_the_stream() {
    let server = TestServer::start().await;
    server.reply(api_error(
        401,
        Some("authentication_error"),
        Some("invalid_api_key"),
        "Incorrect API key provided",
    ));

    let models = provider(&server).models().await;

    assert_eq!(
        models,
        Err(Failure::new(
            FailureCategory::Authentication,
            Some(401),
            "Incorrect API key provided"
        ))
    );
}

#[tokio::test]
async fn an_unreadable_listing_is_an_internal_failure() {
    let server = TestServer::start().await;
    server.reply(Reply::json(200, json!({ "data": "nada" })));

    let models = provider(&server).models().await;

    assert_eq!(
        models.map_err(|failure| failure.category),
        Err(FailureCategory::Internal)
    );
}

#[tokio::test]
async fn a_model_outside_the_fixed_table_takes_its_capabilities_from_the_chatgpt_catalog() {
    let api = TestServer::start().await;
    let chatgpt = TestServer::start().await;
    api.reply(listing(&["gpt-5.3-codex", "gpt-4.1"]));
    chatgpt.reply(catalog(vec![catalog_model(
        "gpt-5.3-codex",
        &["low", "medium", "high", "xhigh"],
        Some("medium"),
        400_000,
    )]));

    let models = with_catalog(&api, &chatgpt).models().await;

    assert_eq!(
        models,
        Ok(vec![
            Model {
                context_window: Some(400_000),
                thinking: ThinkingMode::Adaptive,
                efforts: vec![Effort::Low, Effort::Medium, Effort::High, Effort::XHigh],
                default_effort: Some(Effort::Medium),
                ..openai_model("gpt-5.3-codex")
            },
            openai_model("gpt-4.1"),
        ])
    );
    let requests = chatgpt.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].method, "GET");
    assert_eq!(requests[0].path, "/models?client_version=0.999.0");
    assert_eq!(
        requests[0].header("authorization"),
        Some("Bearer chave-de-teste")
    );
    assert_eq!(requests[0].header("accept"), Some("application/json"));
    assert_eq!(requests[0].header("originator"), Some("trama"));
}

#[tokio::test]
async fn only_the_catalog_models_shown_in_the_picker_and_offered_in_the_api_count() {
    let api = TestServer::start().await;
    let chatgpt = TestServer::start().await;
    api.reply(listing(&["escondido", "so-na-assinatura", "sem-marca"]));
    let mut hidden = catalog_model("escondido", &["low"], Some("low"), 1000);
    hidden["visibility"] = json!("hide");
    let mut subscription = catalog_model("so-na-assinatura", &["low"], Some("low"), 1000);
    subscription["supported_in_api"] = json!(false);
    let mut unmarked = catalog_model("sem-marca", &["low"], Some("low"), 1000);
    unmarked.as_object_mut().unwrap().remove("supported_in_api");
    chatgpt.reply(catalog(vec![hidden, subscription, unmarked]));

    let models = with_catalog(&api, &chatgpt).models().await.unwrap();

    let thinking: Vec<_> = models
        .iter()
        .map(|model| (model.id.as_str(), model.thinking))
        .collect();
    assert_eq!(
        thinking,
        [
            ("escondido", ThinkingMode::None),
            ("so-na-assinatura", ThinkingMode::None),
            ("sem-marca", ThinkingMode::Adaptive),
        ]
    );
}

#[tokio::test]
async fn without_a_default_level_the_default_effort_is_medium_or_else_the_first_level() {
    let api = TestServer::start().await;
    let chatgpt = TestServer::start().await;
    let cases = [
        (
            "padrao-none",
            &["none", "low", "medium", "high"][..],
            Some("none"),
        ),
        ("sem-padrao", &["low", "high"][..], None),
        ("padrao-desconhecido", &["high", "xhigh"][..], Some("turbo")),
        ("so-o-padrao", &[][..], Some("high")),
        ("padrao-fora-da-lista", &["low"][..], Some("minimal")),
    ];
    api.reply(listing(&cases.map(|(slug, _, _)| slug)));
    chatgpt.reply(catalog(
        cases
            .iter()
            .map(|(slug, levels, default)| catalog_model(slug, levels, *default, 1000))
            .collect(),
    ));

    let models = with_catalog(&api, &chatgpt).models().await.unwrap();

    let efforts: Vec<_> = models
        .iter()
        .map(|model| {
            (
                model.id.as_str(),
                model.efforts.clone(),
                model.default_effort,
            )
        })
        .collect();
    assert_eq!(
        efforts,
        [
            (
                "padrao-none",
                vec![Effort::Low, Effort::Medium, Effort::High],
                Some(Effort::Medium)
            ),
            (
                "sem-padrao",
                vec![Effort::Low, Effort::High],
                Some(Effort::Low)
            ),
            (
                "padrao-desconhecido",
                vec![Effort::High, Effort::XHigh],
                Some(Effort::High)
            ),
            ("so-o-padrao", vec![Effort::High], Some(Effort::High)),
            (
                "padrao-fora-da-lista",
                vec![Effort::Low],
                Some(Effort::Minimal)
            ),
        ]
    );
}

#[tokio::test]
async fn a_catalog_model_without_reasoning_levels_has_no_reasoning() {
    let api = TestServer::start().await;
    let chatgpt = TestServer::start().await;
    api.reply(listing(&["sem-niveis", "so-none"]));
    chatgpt.reply(catalog(vec![
        catalog_model("sem-niveis", &[], None, 1000),
        catalog_model("so-none", &["none"], Some("none"), 1000),
    ]));

    let models = with_catalog(&api, &chatgpt).models().await.unwrap();

    let thinking: Vec<_> = models
        .iter()
        .map(|model| (model.thinking, model.efforts.len(), model.default_effort))
        .collect();
    assert_eq!(
        thinking,
        [(ThinkingMode::None, 0, None), (ThinkingMode::None, 0, None)]
    );
}

#[tokio::test]
async fn the_context_window_is_the_largest_the_catalog_gives_or_272_thousand() {
    let api = TestServer::start().await;
    let chatgpt = TestServer::start().await;
    api.reply(listing(&["com-maximo", "com-janela", "sem-janela"]));
    let mut largest = catalog_model("com-maximo", &["low"], None, 272_000);
    largest["max_context_window"] = json!(1_000_000);
    let mut unknown = catalog_model("sem-janela", &["low"], None, 0);
    unknown.as_object_mut().unwrap().remove("context_window");
    chatgpt.reply(catalog(vec![
        largest,
        catalog_model("com-janela", &["low"], None, 128_000),
        unknown,
    ]));

    let models = with_catalog(&api, &chatgpt).models().await.unwrap();

    let windows: Vec<_> = models.iter().map(|model| model.context_window).collect();
    assert_eq!(windows, [Some(1_000_000), Some(128_000), Some(272_000)]);
}

#[tokio::test]
async fn without_a_readable_catalog_the_listing_comes_without_reasoning() {
    let failures = [
        api_error(401, Some("invalid_request_error"), None, "Unauthorized"),
        Reply::json(200, json!({ "modelos": [] })),
        Reply::text(200, "não é JSON"),
    ];
    for failure in failures {
        let api = TestServer::start().await;
        let chatgpt = TestServer::start().await;
        api.reply(listing(&["gpt-5.3-codex"]));
        chatgpt.reply(failure);

        let models = with_catalog(&api, &chatgpt).models().await;

        assert_eq!(models, Ok(vec![openai_model("gpt-5.3-codex")]));
        assert_eq!(chatgpt.requests().len(), 1);
    }
}

#[tokio::test]
async fn a_catalog_that_takes_5_seconds_is_left_out() {
    let api = TestServer::start().await;
    let chatgpt = TestServer::start().await;
    api.reply(listing(&["gpt-5.3-codex"]));
    chatgpt.reply(
        catalog(vec![catalog_model("gpt-5.3-codex", &["low"], None, 1000)]).ending(Ending::Hang),
    );
    let provider = with_catalog(&api, &chatgpt);
    let listing = tokio::spawn(async move { provider.models().await });
    while chatgpt.requests().is_empty() {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }

    pass(Duration::from_millis(4_900)).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(!listing.is_finished(), "desistiu do catálogo antes de 5 s");
    pass(Duration::from_millis(100)).await;
    let models = tokio::time::timeout(Duration::from_secs(10), listing)
        .await
        .expect("a listagem não terminou depois de 5 s")
        .unwrap();

    assert_eq!(models, Ok(vec![openai_model("gpt-5.3-codex")]));
}

/// Passa `duration` no relógio do tokio de uma vez; o resto do teste corre em tempo real, com
/// os sockets de verdade.
async fn pass(duration: Duration) {
    tokio::time::pause();
    tokio::time::advance(duration).await;
    tokio::time::resume();
}

/// As capacidades da tabela fixa da referência.
fn fixed(id: &str, efforts: Vec<Effort>, default: Effort, context: u64) -> Model {
    Model {
        context_window: Some(context),
        thinking: ThinkingMode::Adaptive,
        efforts,
        default_effort: Some(default),
        ..openai_model(id)
    }
}

#[tokio::test]
async fn the_reference_models_take_their_capabilities_from_the_fixed_table_with_or_without_the_catalog()
 {
    let up_to_max = vec![
        Effort::Low,
        Effort::Medium,
        Effort::High,
        Effort::XHigh,
        Effort::Max,
    ];
    let up_to_xhigh = vec![Effort::Low, Effort::Medium, Effort::High, Effort::XHigh];
    let expected = vec![
        fixed("gpt-5.6-sol", up_to_max.clone(), Effort::Low, 372_000),
        fixed("gpt-5.6-terra", up_to_max.clone(), Effort::Medium, 372_000),
        fixed("gpt-5.6-luna", up_to_max, Effort::Medium, 372_000),
        fixed("gpt-5.5", up_to_xhigh.clone(), Effort::Medium, 272_000),
        fixed("gpt-5.4", up_to_xhigh.clone(), Effort::Medium, 272_000),
        fixed("gpt-5.4-mini", up_to_xhigh, Effort::Medium, 272_000),
    ];
    let ids = expected
        .iter()
        .map(|model| model.id.as_str())
        .collect::<Vec<_>>();
    let other = catalog(vec![catalog_model(
        "gpt-5.5",
        &["none", "low"],
        Some("low"),
        1000,
    )]);
    let unavailable = api_error(503, Some("server_error"), None, "indisponível");

    for reply in [other, unavailable] {
        let api = TestServer::start().await;
        let chatgpt = TestServer::start().await;
        api.reply(listing(&ids));
        chatgpt.reply(reply);

        let models = with_catalog(&api, &chatgpt).models().await;

        assert_eq!(models.as_ref(), Ok(&expected));
    }
}

/// Um modelo da `OpenAI` sem nada além do id: como todo modelo dela, aceita tool call livre.
fn openai_model(id: &str) -> Model {
    Model {
        freeform_tools: true,
        ..Model::new(id)
    }
}
