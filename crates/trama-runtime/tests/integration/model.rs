//! O modelo do turno pela API do runtime (H17): o limite de saída e o thinking que o catálogo do
//! provider dá ao modelo, e a recusa de provider e de modelo desconhecidos.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::fs;
use std::path::Path;

use common::anthropic::{listed, listed_thinking, listing, message_end, message_start, text_block};
use common::server::{is_title_request, is_turn_summary_request};
use common::{Env, KEY, Reply, TestServer, finish};
use serde_json::{Value, json};
use trama_core::{ModelRef, StopReason, TurnState};
use trama_runtime::{
    Effort, ModelSource, ModelSpec, ModelSpecError, Prompt, RuntimeError, TurnHandle,
};

fn hello() -> Reply {
    Reply::sse(message_start("msg_1", 12) + &text_block(0, &["Olá"]) + &message_end("end_turn", 7))
}

#[tokio::test(flavor = "multi_thread")]
async fn the_request_asks_for_the_output_limit_of_the_model_in_the_catalog() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    server.always(
        "GET",
        "/v1/models",
        listing(vec![
            listed("claude-opus-5-5", 128_000),
            listed("outro-modelo", 8_000),
        ]),
    );
    // The title and the summary of the turn run beside it, and may reach the server before the
    // test reads it: they go apart, so only the turn's request counts.
    server.side(
        |request| is_title_request(request) || is_turn_summary_request(request),
        hello(),
    );
    server.reply(hello());

    let (_, outcome) = finish(env.start("Oi").await).await;

    assert_eq!(
        outcome.turn.state,
        TurnState::Completed {
            stop: StopReason::EndTurn
        }
    );
    let requests = server.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].json()["max_tokens"], 128_000);
    let catalog = server.fixed_requests();
    assert!(!catalog.is_empty());
    for listing in &catalog {
        assert!(listing.path.starts_with("/v1/models"), "{}", listing.path);
        assert_eq!(listing.header("x-api-key"), Some(KEY));
    }
}

/// Abre o projeto como workspace.
async fn workspace(env: &Env) -> trama_core::WorkspaceId {
    env.runtime
        .open_workspace(env.project())
        .await
        .unwrap()
        .opened
        .workspace
        .id
}

/// Começa uma thread no projeto com o prompt e o modelo pedido.
async fn start_with(env: &Env, model: &str) -> Result<TurnHandle, RuntimeError> {
    let opened = env.runtime.open_workspace(env.project()).await.unwrap();
    env.runtime
        .start_thread(
            opened.opened.checkout.id,
            Prompt::text("Oi").with_model(model.parse().unwrap()),
        )
        .await
}

fn write_settings(file: &Path, settings: &Value) {
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, settings.to_string()).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn an_adaptive_model_thinks_with_the_requested_effort_and_the_turn_records_the_model() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    server.always(
        "GET",
        "/v1/models",
        listing(vec![listed_thinking(
            "claude-opus-5-5",
            64_000,
            &["low", "medium", "high"],
        )]),
    );
    server.reply(hello());

    let handle = start_with(&env, "anthropic/claude-opus-5-5[effort=high]")
        .await
        .unwrap();
    let (_, outcome) = finish(handle).await;

    assert_eq!(
        outcome.turn.model,
        ModelRef {
            provider_id: "anthropic".to_owned(),
            model_id: "claude-opus-5-5".to_owned(),
            effort: Some(Effort::High),
        }
    );
    let body = server.requests()[0].json();
    assert_eq!(body["max_tokens"], 64_000);
    assert_eq!(
        body["thinking"],
        json!({ "type": "adaptive", "display": "summarized" })
    );
    assert_eq!(body["output_config"], json!({ "effort": "high" }));
}

#[tokio::test(flavor = "multi_thread")]
async fn an_effort_the_model_does_not_accept_and_a_budget_model_follow_the_model() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    server.always(
        "GET",
        "/v1/models",
        listing(vec![
            listed_thinking("adaptativo", 64_000, &["low", "medium"]),
            listed_thinking("com-orcamento", 16_000, &[]),
        ]),
    );
    server.reply(hello());
    server.reply(hello());

    for model in [
        "anthropic/adaptativo[effort=max]",
        "anthropic/com-orcamento[effort=high]",
    ] {
        finish(start_with(&env, model).await.unwrap()).await;
    }

    let requests = server.requests();
    assert_eq!(
        requests[0].json()["thinking"],
        json!({ "type": "adaptive", "display": "summarized" })
    );
    assert!(requests[0].json().get("output_config").is_none());
    assert_eq!(
        requests[1].json()["thinking"],
        json!({ "type": "enabled", "budget_tokens": 4096, "display": "summarized" })
    );
    assert_eq!(requests[1].json()["max_tokens"], 16_000);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unknown_provider_or_model_is_refused_before_the_thread_is_created() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let workspace = workspace(&env).await;

    let provider = start_with(&env, "nao-existe/modelo").await;
    let model = start_with(&env, "anthropic/modelo-que-nao-existe").await;

    match provider {
        Err(error @ RuntimeError::UnknownProvider { .. }) => {
            assert!(error.is_usage());
            assert!(error.to_string().contains("`nao-existe`"), "{error}");
        }
        other => panic!("o provider foi aceito: {other:?}"),
    }
    match model {
        Err(error @ RuntimeError::UnknownModel { .. }) => {
            assert!(error.is_usage());
            assert!(
                error.to_string().contains("`modelo-que-nao-existe`"),
                "{error}"
            );
        }
        other => panic!("o modelo foi aceito: {other:?}"),
    }
    let db = env.other_connection();
    assert!(db.list_threads(workspace, true).unwrap().is_empty());
    assert!(server.requests().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_thread_uses_the_model_of_the_settings_and_the_workspace_one_wins() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    server.always(
        "GET",
        "/v1/models",
        listing(vec![
            listed("da-instancia", 10_000),
            listed_thinking("do-workspace", 20_000, &["low", "medium"]),
        ]),
    );
    for _ in 0..2 {
        server.reply(hello());
    }
    write_settings(
        &env.runtime.instance().settings(),
        &json!({ "model": "anthropic/da-instancia" }),
    );

    let (_, instance) = finish(env.start("Oi").await).await;
    write_settings(
        &env.project().join(".trama").join("settings.json"),
        &json!({ "model": "anthropic/do-workspace[effort=low]" }),
    );
    let (_, workspace) = finish(env.start("Oi").await).await;

    assert_eq!(instance.turn.model.model_id, "da-instancia");
    assert_eq!(workspace.turn.model.model_id, "do-workspace");
    let requests = server.requests();
    assert_eq!(requests[0].json()["max_tokens"], 10_000);
    assert_eq!(
        requests[1].json()["output_config"],
        json!({ "effort": "low" })
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_requested_model_comes_first_then_the_thread_then_the_settings_then_the_default() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    server.always(
        "GET",
        "/v1/models",
        listing(vec![listed("da-thread", 10_000)]),
    );
    server.reply(hello());
    let workspace = workspace(&env).await;
    let thread = finish(start_with(&env, "anthropic/da-thread").await.unwrap())
        .await
        .1
        .turn
        .thread_id;
    let choose = |thread, requested: Option<&str>| {
        let requested = requested.map(|model| model.parse().unwrap());
        env.runtime.choose_model(workspace, thread, requested)
    };

    let without_settings = [
        choose(Some(thread), Some("openai/pedido[effort=low]"))
            .await
            .unwrap(),
        choose(Some(thread), None).await.unwrap(),
        choose(None, None).await.unwrap(),
    ];
    write_settings(
        &env.runtime.instance().settings(),
        &json!({ "model": "anthropic/da-thread[effort=max]" }),
    );
    let thread_with_settings = choose(Some(thread), None).await.unwrap();
    let with_settings = choose(None, None).await.unwrap();

    let chosen: Vec<_> = without_settings
        .iter()
        .chain([&thread_with_settings, &with_settings])
        .map(|chosen| (chosen.spec.to_string(), chosen.source))
        .collect();
    assert_eq!(
        chosen,
        [
            ("openai/pedido[effort=low]".to_owned(), ModelSource::Prompt),
            ("anthropic/da-thread".to_owned(), ModelSource::Thread),
            ("anthropic/da-thread".to_owned(), ModelSource::Default),
            ("anthropic/da-thread".to_owned(), ModelSource::Thread),
            (
                "anthropic/da-thread[effort=max]".to_owned(),
                ModelSource::Settings
            ),
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_model_in_the_settings_that_is_not_a_model_is_refused_with_the_key() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let workspace = workspace(&env).await;
    write_settings(
        &env.runtime.instance().settings(),
        &json!({ "model": "sem-provider" }),
    );

    let refused = env.runtime.choose_model(workspace, None, None).await;

    let error = refused.unwrap_err();
    assert!(error.is_usage(), "{error:?}");
    assert!(error.to_string().contains("`model`"), "{error}");
    assert!(error.to_string().contains("provider/model-id"), "{error}");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_invalid_default_does_not_override_a_requested_or_persisted_model() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let workspace = workspace(&env).await;
    write_settings(
        &env.runtime.instance().settings(),
        &json!({ "model": "sem-provider" }),
    );
    server.reply(hello());

    let handle = start_with(&env, "anthropic/claude-opus-5-5").await.unwrap();
    let thread = handle.thread();
    finish(handle).await;

    let chosen = env
        .runtime
        .choose_model(workspace, Some(thread), None)
        .await
        .unwrap();
    assert_eq!(chosen.source, ModelSource::Thread);
    assert_eq!(chosen.spec.to_string(), "anthropic/claude-opus-5-5");
    assert!(
        env.runtime
            .choose_model(workspace, None, None)
            .await
            .unwrap_err()
            .is_usage()
    );
}

#[test]
fn a_model_is_read_and_written_as_provider_slash_model_with_the_optional_effort() {
    let read = |text: &str| text.parse::<ModelSpec>();

    let plain = read("openai/gpt-5.5").unwrap();
    let nested = read("openrouter/anthropic/claude-opus-5.5[effort=xhigh]").unwrap();

    assert_eq!(plain, ModelSpec::new("openai", "gpt-5.5"));
    assert_eq!(nested.provider, "openrouter");
    assert_eq!(nested.model, "anthropic/claude-opus-5.5");
    assert_eq!(nested.effort, Some(Effort::XHigh));
    for text in [
        "openai/gpt-5.5",
        "openrouter/anthropic/claude-opus-5.5[effort=xhigh]",
    ] {
        assert_eq!(read(text).unwrap().to_string(), text);
    }
    for (level, effort) in [
        ("minimal", Effort::Minimal),
        ("low", Effort::Low),
        ("medium", Effort::Medium),
        ("high", Effort::High),
        ("max", Effort::Max),
    ] {
        let spec = read(&format!("a/b[effort={level}]")).unwrap();
        assert_eq!(spec.effort, Some(effort));
    }
    for malformed in [
        "gpt-5.5",
        "/gpt-5.5",
        "openai/",
        "openai/g[pt",
        "openai/gpt-5.5]",
        " openai/gpt-5.5",
        "openai/gpt-5.5 ",
    ] {
        assert_eq!(
            read(malformed),
            Err(ModelSpecError::Malformed(malformed.to_owned())),
            "{malformed}"
        );
    }
    assert_eq!(
        read("openai/gpt-5.5[effort=enorme]"),
        Err(ModelSpecError::Effort("enorme".to_owned()))
    );
    assert_eq!(
        read("openai/gpt-5.5[speed=fast]"),
        Err(ModelSpecError::Option("speed=fast".to_owned()))
    );
}

/// The next turn of the thread, without a model asked, to the end; the model it ran on.
async fn next_turn(env: &Env, thread: trama_core::ThreadId, prompt: Prompt) -> ModelRef {
    let handle = env
        .runtime
        .prompt_thread(thread, prompt)
        .await
        .unwrap()
        .started()
        .unwrap();
    finish(handle).await.1.turn.model
}

#[tokio::test(flavor = "multi_thread")]
async fn a_thread_on_the_default_model_follows_the_model_setting_until_it_asks_for_a_model() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    server.always(
        "GET",
        "/v1/models",
        listing(vec![
            listed("claude-opus-5-5", 32_000),
            listed("claude-haiku-4-5", 32_000),
            listed("claude-sonnet-5", 32_000),
        ]),
    );
    server.side(
        |request| is_title_request(request) || is_turn_summary_request(request),
        hello(),
    );
    for _ in 0..5 {
        server.reply(hello());
    }
    let settings = env.runtime.instance().settings();
    let handle = start_with(&env, "anthropic/claude-opus-5-5").await.unwrap();
    let thread = handle.thread();
    finish(handle).await;
    write_settings(&settings, &json!({ "model": "anthropic/claude-haiku-4-5" }));

    let before = env.runtime.thread_default_model(thread).await.unwrap();
    env.runtime.use_default_model(thread).await.unwrap();
    let after = env.runtime.thread_default_model(thread).await.unwrap();
    let chosen = env
        .runtime
        .choose_model(workspace(&env).await, Some(thread), None)
        .await
        .unwrap();
    let on_default = next_turn(&env, thread, Prompt::text("De novo")).await;
    write_settings(&settings, &json!({ "model": "anthropic/claude-sonnet-5" }));
    let followed = next_turn(&env, thread, Prompt::text("E agora")).await;
    let asked = next_turn(
        &env,
        thread,
        Prompt::text("No Opus").with_model("anthropic/claude-opus-5-5".parse().unwrap()),
    )
    .await;
    let kept = next_turn(&env, thread, Prompt::text("Continua")).await;

    assert!(!before.follows());
    assert!(after.follows());
    assert_eq!(chosen.source, ModelSource::Settings);
    assert_eq!(
        after.model.map(|spec| spec.to_string()).as_deref(),
        Some("anthropic/claude-haiku-4-5")
    );
    let models: Vec<_> = [on_default, followed, asked, kept]
        .into_iter()
        .map(|model| model.model_id)
        .collect();
    assert_eq!(
        models,
        [
            "claude-haiku-4-5",
            "claude-sonnet-5",
            "claude-opus-5-5",
            "claude-opus-5-5"
        ]
    );
    assert!(
        !env.runtime
            .thread_default_model(thread)
            .await
            .unwrap()
            .follows()
    );
    let sent: Vec<_> = server
        .requests()
        .iter()
        .map(|request| request.json()["model"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(
        sent,
        [
            "claude-opus-5-5",
            "claude-haiku-4-5",
            "claude-sonnet-5",
            "claude-opus-5-5",
            "claude-opus-5-5"
        ]
    );
}

/// Whether the thread is on the default model now.
async fn follows(env: &Env, thread: trama_core::ThreadId) -> bool {
    env.runtime
        .thread_default_model(thread)
        .await
        .unwrap()
        .follows()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_thread_without_a_model_asked_follows_the_default_until_a_model_is_asked() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    server.always(
        "GET",
        "/v1/models",
        listing(vec![
            listed("claude-opus-5-5", 32_000),
            listed("claude-haiku-4-5", 32_000),
            listed("claude-sonnet-5", 32_000),
        ]),
    );
    server.side(
        |request| is_title_request(request) || is_turn_summary_request(request),
        hello(),
    );
    for _ in 0..6 {
        server.reply(hello());
    }
    let settings = env.runtime.instance().settings();
    write_settings(&settings, &json!({ "model": "anthropic/claude-haiku-4-5" }));
    let workspace = workspace(&env).await;

    let (_, born) = finish(env.start("Oi").await).await;
    let thread = born.turn.thread_id;
    let asked = finish(start_with(&env, "anthropic/claude-opus-5-5").await.unwrap())
        .await
        .1
        .turn
        .thread_id;
    let empty = env.runtime.create_thread(workspace).await.unwrap().id;
    let without_project = env
        .runtime
        .create_thread_without_project()
        .await
        .unwrap()
        .id;
    write_settings(&settings, &json!({ "model": "anthropic/claude-sonnet-5" }));
    let followed = next_turn(&env, thread, Prompt::text("De novo")).await;
    let kept = next_turn(&env, asked, Prompt::text("De novo")).await;
    let left = next_turn(
        &env,
        thread,
        Prompt::text("No Opus").with_model("anthropic/claude-opus-5-5".parse().unwrap()),
    )
    .await;
    write_settings(&settings, &json!({ "model": "anthropic/claude-haiku-4-5" }));
    let after = next_turn(&env, thread, Prompt::text("Continua")).await;

    assert_eq!(born.turn.model.model_id, "claude-haiku-4-5");
    assert!(follows(&env, empty).await);
    assert!(follows(&env, without_project).await);
    assert!(!follows(&env, asked).await);
    assert!(!follows(&env, thread).await);
    let models: Vec<_> = [followed, kept, left, after]
        .into_iter()
        .map(|model| model.model_id)
        .collect();
    assert_eq!(
        models,
        [
            "claude-sonnet-5",
            "claude-opus-5-5",
            "claude-opus-5-5",
            "claude-opus-5-5"
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_effort_chosen_on_the_default_holds_for_the_model_the_default_resolves_to() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    server.always(
        "GET",
        "/v1/models",
        listing(vec![
            listed_thinking("claude-opus-5-5", 32_000, &["low", "medium", "high", "max"]),
            listed_thinking("claude-haiku-4-5", 32_000, &["low", "medium", "high"]),
            listed_thinking("claude-sonnet-5", 32_000, &["low", "high", "max"]),
        ]),
    );
    server.side(
        |request| is_title_request(request) || is_turn_summary_request(request),
        hello(),
    );
    for _ in 0..5 {
        server.reply(hello());
    }
    let settings = env.runtime.instance().settings();
    write_settings(&settings, &json!({ "model": "anthropic/claude-opus-5-5" }));
    let thread = finish(env.start("Oi").await).await.1.turn.thread_id;

    env.runtime
        .set_model_effort(
            thread,
            &ModelSpec::new("anthropic", "claude-opus-5-5"),
            Some(Effort::Max),
        )
        .await
        .unwrap();
    let shown = env.runtime.thread_default_model(thread).await.unwrap();
    let on_opus = next_turn(&env, thread, Prompt::text("No padrão")).await;
    write_settings(&settings, &json!({ "model": "anthropic/claude-haiku-4-5" }));
    let without_level = env.runtime.thread_default_model(thread).await.unwrap();
    let on_haiku = next_turn(&env, thread, Prompt::text("Sem o nível")).await;
    write_settings(
        &settings,
        &json!({ "model": "anthropic/claude-sonnet-5[effort=low]" }),
    );
    let on_sonnet = next_turn(&env, thread, Prompt::text("No padrão do Sonnet")).await;

    write_settings(&settings, &json!({ "model": "anthropic/claude-opus-5-5" }));
    let back_on_opus = next_turn(&env, thread, Prompt::text("Volta ao Opus")).await;

    assert!(shown.follows());
    assert_eq!(
        shown.effort_for(shown.model.as_ref().unwrap(), &[Effort::Max]),
        Some(Effort::Max)
    );
    assert_eq!(
        without_level.model.map(|spec| spec.to_string()).as_deref(),
        Some("anthropic/claude-haiku-4-5")
    );
    assert_eq!(on_opus.effort, Some(Effort::Max));
    assert_eq!(on_haiku.effort, None);
    assert_eq!(on_sonnet.effort, Some(Effort::Low));
    assert_eq!(back_on_opus.effort, Some(Effort::Max));
    assert!(follows(&env, thread).await);
    let requests = server.requests();
    let sent: Vec<_> = requests[1..]
        .iter()
        .map(|request| {
            let body = request.json();
            (
                body["model"].as_str().unwrap().to_owned(),
                body.get("output_config").cloned(),
            )
        })
        .collect();
    assert_eq!(
        sent,
        [
            (
                "claude-opus-5-5".to_owned(),
                Some(json!({ "effort": "max" }))
            ),
            ("claude-haiku-4-5".to_owned(), None),
            (
                "claude-sonnet-5".to_owned(),
                Some(json!({ "effort": "low" }))
            ),
            (
                "claude-opus-5-5".to_owned(),
                Some(json!({ "effort": "max" }))
            ),
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_model_asked_for_without_an_effort_uses_its_saved_level_then_its_setting() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    server.always(
        "GET",
        "/v1/models",
        listing(vec![
            listed_thinking("claude-opus-5-5", 32_000, &["low", "medium", "high"]),
            listed_thinking("claude-sonnet-5", 32_000, &["low", "medium", "high"]),
        ]),
    );
    server.side(
        |request| is_title_request(request) || is_turn_summary_request(request),
        hello(),
    );
    for _ in 0..6 {
        server.reply(hello());
    }
    let settings = env.runtime.instance().settings();
    write_settings(
        &settings,
        &json!({ "model": "anthropic/claude-opus-5-5[effort=low]" }),
    );
    let handle = start_with(&env, "anthropic/claude-opus-5-5").await.unwrap();
    let thread = handle.thread();
    let initially = finish(handle).await.1.turn.model;
    write_settings(
        &settings,
        &json!({ "model": "anthropic/claude-opus-5-5[effort=medium]" }),
    );
    let changed = next_turn(&env, thread, Prompt::text("Nova configuração")).await;
    let asked = next_turn(
        &env,
        thread,
        Prompt::text("Opus com esforço alto")
            .with_model("anthropic/claude-opus-5-5[effort=high]".parse().unwrap()),
    )
    .await;
    let sonnet = next_turn(
        &env,
        thread,
        Prompt::text("No Sonnet").with_model(ModelSpec::new("anthropic", "claude-sonnet-5")),
    )
    .await;
    let opus = ModelSpec::new("anthropic", "claude-opus-5-5");
    let returned = next_turn(
        &env,
        thread,
        Prompt::text("De volta ao Opus").with_model(opus.clone()),
    )
    .await;
    env.runtime
        .set_model_effort(thread, &opus, None)
        .await
        .unwrap();
    let reset = next_turn(&env, thread, Prompt::text("Esforço do padrão")).await;

    assert_eq!(initially.effort, Some(Effort::Low));
    assert_eq!(changed.effort, Some(Effort::Medium));
    assert_eq!(asked.effort, Some(Effort::High));
    assert_eq!(sonnet.effort, None);
    assert_eq!(returned.effort, Some(Effort::High));
    assert_eq!(reset.effort, Some(Effort::Medium));
    let efforts: Vec<_> = server
        .requests()
        .iter()
        .map(|request| request.json()["output_config"]["effort"].clone())
        .collect();
    assert_eq!(
        efforts,
        json!(["low", "medium", "high", null, "high", "medium"])
            .as_array()
            .unwrap()
            .as_slice()
    );
}
