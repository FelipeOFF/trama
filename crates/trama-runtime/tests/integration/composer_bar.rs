//! The composer bar's rules at the runtime's seam (#151): the catalog of the model selector, the
//! use of the context window that the ring shows, with its breakdown, and "Compact Now".

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::fs;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use common::agent::{FakeAgent, Script, model_option};
use common::anthropic::{
    listed, listing, message_end, message_start, message_start_with, text_block,
};
use common::{Env, Reply, TestServer, finish, is_checkout_path, xprotect};
use serde_json::{Value, json};
use tokio::sync::Notify;
use trama_core::{CompactionContent, CompactionMethod, ThreadId};
use trama_runtime::{CompactNowRefusal, ModelSpec, Prompt, RuntimeError};

/// A model of Anthropic without native compaction: "Compact Now" summarizes the thread on it.
const MODEL: &str = "claude-haiku-4-5";

/// An answer of the model with the text and the usage of the request: what it read and what it
/// wrote.
fn answer(text: &str, input: u64, output: u64) -> Reply {
    Reply::sse(
        message_start_with(
            "msg_1",
            json!({ "input_tokens": input, "cache_read_input_tokens": 0, "output_tokens": 1 }),
        ) + &text_block(0, &[text])
            + &message_end("end_turn", output),
    )
}

fn summary(text: &str) -> Reply {
    Reply::sse(message_start("msg_2", 10) + &text_block(0, &[text]) + &message_end("end_turn", 5))
}

/// The thread on [`MODEL`] after a turn answered with the usage.
async fn answered(env: &Env, server: &TestServer, input: u64, output: u64) -> ThreadId {
    server.always(
        "GET",
        "/v1/models",
        listing(vec![
            listed("claude-opus-5-5", 32_000),
            listed(MODEL, 32_000),
        ]),
    );
    server.reply(answer(&"palavra ".repeat(200), input, output));
    let opened = env.runtime.open_workspace(env.project()).await.unwrap();
    let prompt = Prompt::text("Explain the project").with_model(ModelSpec::new("anthropic", MODEL));
    let handle = env
        .runtime
        .start_thread(opened.opened.checkout.id, prompt)
        .await
        .unwrap();
    let thread = handle.thread();
    finish(handle).await;
    thread
}

fn refusal(error: RuntimeError) -> CompactNowRefusal {
    match error {
        RuntimeError::CompactNow(refusal) => refusal,
        other => panic!("not a refusal of Compact Now: {other}"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_catalog_lists_the_models_of_the_providers_and_of_the_agents() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([Script::handshake_with(json!({"session": {"options": {}}}))
        .expect("session/options")
        .reply(json!({"configOptions": [{
            "configId": "model", "name": "Model", "category": "model",
            "type": "select", "currentValue": "default",
            "options": [
                {"value": "default", "name": "Default", "description": "Opus 5.5"},
                {"value": "opus", "name": "Opus"},
            ],
        }]}))]);
    let env = Env::with_agent_and(&server, &fake, |options| {
        options.with_setting("agents.claude-agent.enabled", json!(true))
    })
    .await;
    let thread = answered(&env, &server, 12, 3).await;

    let catalog = env.runtime.model_catalog(thread).await.unwrap();

    let ids: Vec<(&str, bool)> = catalog
        .sources
        .iter()
        .map(|source| (source.id.as_str(), source.agent))
        .collect();
    assert_eq!(ids, [("anthropic", false), ("claude-agent", true)]);
    let anthropic = &catalog.sources[0];
    let models: Vec<String> = anthropic
        .models
        .iter()
        .map(|model| model.spec.to_string())
        .collect();
    assert_eq!(
        models,
        ["anthropic/claude-opus-5-5", "anthropic/claude-haiku-4-5"]
    );
    assert_eq!(anthropic.models[1].name, "Nome de claude-haiku-4-5");
    assert_eq!(anthropic.models[1].context_window, Some(1_000_000));
    let agent: Vec<String> = catalog.sources[1]
        .models
        .iter()
        .map(|model| model.spec.to_string())
        .collect();
    assert_eq!(agent, ["claude-agent/default", "claude-agent/opus"]);
    // The agent's own default says the model it runs on, which the "Default" row shows (L187).
    let descriptions: Vec<_> = catalog.sources[1]
        .models
        .iter()
        .map(|model| model.description.as_deref())
        .collect();
    assert_eq!(descriptions, [Some("Opus 5.5"), None]);
    assert!(
        catalog
            .find(&ModelSpec::new("claude-agent", "opus"))
            .is_some()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_catalog_drops_the_old_listing_when_the_provider_key_changes() {
    let server = TestServer::start().await;
    let changed = Arc::new(AtomicBool::new(false));
    let base_url = server.base_url();
    let env = Env::with(&server, |options| {
        let changed = changed.clone();
        options.with_env(move |name| match name {
            "ANTHROPIC_API_KEY" if changed.load(Ordering::Relaxed) => Some("new-key".into()),
            "ANTHROPIC_API_KEY" => Some("old-key".into()),
            "ANTHROPIC_BASE_URL" => Some(base_url.clone()),
            _ => None,
        })
    })
    .await;
    let thread = answered(&env, &server, 12, 3).await;
    env.runtime.detect_agents().await;

    changed.store(true, Ordering::Relaxed);
    server.always(
        "GET",
        "/v1/models",
        listing(vec![listed("claude-new", 32_000)]),
    );
    let catalog = env.runtime.model_catalog(thread).await.unwrap();

    assert_eq!(catalog.sources[0].models[0].spec.model, "claude-new");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_that_does_not_start_is_listed_with_why_and_a_failed_catalog_too() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let thread = answered(&env, &server, 12, 3).await;
    fs::write(
        env.runtime.instance().settings(),
        json!({ "agents": {
            "claude-agent": { "enabled": true },
            "other": { "command": "/no/such/agent" },
        } })
        .to_string(),
    )
    .unwrap();
    server.always(
        "GET",
        "/v1/models",
        Reply::json(500, json!({"error": "down"})),
    );

    let catalog = env.runtime.model_catalog(thread).await.unwrap();

    let anthropic = &catalog.sources[0];
    assert!(anthropic.models.is_empty());
    assert!(anthropic.failure.is_some());
    let agents: Vec<(&str, bool, bool)> = catalog.sources[1..]
        .iter()
        .map(|source| {
            (
                source.id.as_str(),
                source.models.is_empty(),
                source.failure.is_some(),
            )
        })
        .collect();
    assert_eq!(
        agents,
        [("claude-agent", true, true), ("other", true, true)]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_next_turn_runs_on_the_model_chosen_from_the_catalog() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let thread = answered(&env, &server, 12, 3).await;
    let catalog = env.runtime.model_catalog(thread).await.unwrap();
    let chosen = catalog.sources[0].models[0].spec.clone();
    server.reply(answer("Done.", 12, 3));

    let (_, outcome) = finish(
        env.runtime
            .prompt_thread(thread, Prompt::text("Go on").with_model(chosen))
            .await
            .unwrap()
            .started()
            .unwrap(),
    )
    .await;

    assert_eq!(outcome.turn.model.model_id, "claude-opus-5-5");
    let requests = server.requests();
    assert_eq!(requests.last().unwrap().json()["model"], "claude-opus-5-5");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_use_is_the_last_request_with_its_answer_split_by_what_it_carries() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let before = env.runtime.context_usage(ThreadId::new()).await;
    assert!(before.is_err());
    let thread = answered(&env, &server, 30_000, 2_000).await;

    let usage = env.runtime.context_usage(thread).await.unwrap();

    assert_eq!(usage.used, Some(32_000));
    assert_eq!(usage.window, Some(1_000_000));
    assert_eq!(usage.model.unwrap().model_id, MODEL);
    let parts = usage.breakdown;
    assert!(parts.user_messages > 0, "{parts:?}");
    assert!(parts.assistant_prose > 0, "{parts:?}");
    assert!(parts.system_prompt > 0, "{parts:?}");
    assert_eq!(parts.compaction, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_thread_without_a_measured_request_has_no_use_yet() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    server.reply(Reply::json(
        400,
        json!({"type": "error", "error": {"type": "invalid_request_error", "message": "refused"}}),
    ));
    let handle = env.start("Oi").await;
    let thread = handle.thread();
    finish(handle).await;

    let usage = env.runtime.context_usage(thread).await.unwrap();

    assert_eq!(usage.used, None);
    assert_eq!(usage.window, None);
}

#[tokio::test(flavor = "multi_thread")]
async fn compact_now_summarizes_the_idle_thread_and_the_use_falls() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let thread = answered(&env, &server, 30_000, 2_000).await;
    let before = env
        .runtime
        .context_usage(thread)
        .await
        .unwrap()
        .used
        .unwrap();
    server.reply(summary("<summary>The project was explained.</summary>"));

    let method = env.runtime.compact_now(thread).await.unwrap();

    assert_eq!(method, CompactionMethod::Summary);
    let transcript = env.runtime.transcript(thread).await.unwrap();
    let markers: Vec<&CompactionContent> = transcript
        .turns
        .iter()
        .flat_map(|record| &record.compactions)
        .map(|marker| &marker.content)
        .collect();
    assert_eq!(
        markers,
        [&CompactionContent::Summary {
            text: "The project was explained.".to_owned()
        }]
    );
    let after = env.runtime.context_usage(thread).await.unwrap();
    assert!(after.used.unwrap() < before, "{after:?}");
    assert!(after.breakdown.compaction > 0, "{after:?}");
    assert_eq!(after.breakdown.assistant_prose, 0, "{after:?}");

    server.reply(answer("Done.", 12, 3));
    let reopened = env.other_runtime(&server, |options| options).await;
    finish(
        reopened
            .prompt_thread(thread, Prompt::text("Go on"))
            .await
            .unwrap()
            .started()
            .unwrap(),
    )
    .await;
    let request = server.requests().last().unwrap().json();
    let messages = request["messages"].as_array().unwrap();
    assert!(
        messages[0]
            .to_string()
            .contains("The project was explained."),
        "{request}"
    );
    assert!(
        messages.iter().any(is_checkout_path),
        "the next turn sends the checkout path again: {request}"
    );
    assert!(
        !request.to_string().contains("palavra palavra"),
        "{request}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn compact_now_refuses_what_it_cannot_compact() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let thread = answered(&env, &server, 30_000, 2_000).await;
    server.reply(summary("<summary>Short.</summary>"));
    env.runtime.compact_now(thread).await.unwrap();

    let again = env.runtime.compact_now(thread).await.unwrap_err();
    assert_eq!(refusal(again), CompactNowRefusal::NothingToCompact);

    let release = Arc::new(Notify::new());
    let mut held = answer("Done.", 12, 3);
    held.body
        .insert(0, common::Piece::Wait(Arc::clone(&release)));
    server.reply(held);
    let running = env
        .runtime
        .prompt_thread(thread, Prompt::text("Go on"))
        .await
        .unwrap()
        .started()
        .unwrap();
    let busy = env.runtime.compact_now(thread).await.unwrap_err();
    assert_eq!(refusal(busy), CompactNowRefusal::TurnRunning);
    release.notify_one();
    finish(running).await;

    server.reply(Reply::json(
        400,
        json!({"type": "error", "error": {"type": "invalid_request_error", "message": "refused"}}),
    ));
    let failed = env.runtime.compact_now(thread).await.unwrap_err();
    assert!(
        matches!(refusal(failed), CompactNowRefusal::Failed { .. }),
        "a failed summary is a refusal"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_second_compaction_is_refused_and_an_intervening_turn_invalidates_the_summary() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let thread = answered(&env, &server, 30_000, 2_000).await;
    let release = Arc::new(Notify::new());
    let mut held = summary("<summary>Stale.</summary>");
    held.body
        .insert(0, common::Piece::Wait(Arc::clone(&release)));
    server.reply(held);
    let runtime = env.runtime.clone();
    let compacting = tokio::spawn(async move { runtime.compact_now(thread).await });
    tokio::time::timeout(common::PATIENCE, async {
        while server.requests().len() < 2 {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();

    let duplicate = env.runtime.compact_now(thread).await.unwrap_err();
    assert_eq!(refusal(duplicate), CompactNowRefusal::Compacting);

    server.reply(answer("New answer.", 120, 8));
    finish(
        env.runtime
            .prompt_thread(thread, Prompt::text("Go on"))
            .await
            .unwrap()
            .started()
            .unwrap(),
    )
    .await;
    release.notify_one();
    let stale = compacting.await.unwrap().unwrap_err();
    assert_eq!(refusal(stale), CompactNowRefusal::ThreadChanged);
    assert_eq!(
        env.runtime.context_usage(thread).await.unwrap().used,
        Some(128)
    );
    assert!(
        env.runtime
            .transcript(thread)
            .await
            .unwrap()
            .turns
            .iter()
            .all(|record| record.compactions.is_empty())
    );
}

/// A hook that records its input in `<name>.jsonl` and answers with `answer`, in bash.
fn recording(env: &Env, name: &str, answer: &str) -> Value {
    let script = env.dir.path().join(format!("{name}.sh"));
    let inputs = env.dir.path().join(format!("{name}.jsonl"));
    fs::write(
        &script,
        format!(
            "#!/bin/bash\ninput=$(cat); echo \"$input\" >> '{}'\n{answer}\n",
            inputs.display()
        ),
    )
    .unwrap();
    json!({ "type": "command", "command": xprotect::bash(&script) })
}

fn received(env: &Env, name: &str) -> Vec<Value> {
    fs::read_to_string(env.dir.path().join(format!("{name}.jsonl")))
        .unwrap_or_default()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_compaction_hooks_fire_as_manual_and_a_block_stops_it() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let thread = answered(&env, &server, 30_000, 2_000).await;
    let settings = |pre: &str| {
        json!({ "hooks": {
            "PreCompact": [{ "matcher": "manual", "hooks": [recording(&env, "pre", pre)] }],
            "PostCompact": [{ "matcher": "manual", "hooks": [recording(&env, "post", "")] }],
        }})
        .to_string()
    };
    fs::write(
        env.runtime.instance().settings(),
        settings("echo 'Not now' >&2; exit 2"),
    )
    .unwrap();

    let blocked = env.runtime.compact_now(thread).await.unwrap_err();

    assert_eq!(
        refusal(blocked),
        CompactNowRefusal::Blocked {
            reason: "Not now".to_owned()
        }
    );
    assert!(received(&env, "post").is_empty());

    fs::write(
        env.runtime.instance().settings(),
        settings("echo 'Keep the decisions'"),
    )
    .unwrap();
    server.reply(summary("<summary>Kept.</summary>"));
    env.runtime.compact_now(thread).await.unwrap();

    let pre = received(&env, "pre");
    assert_eq!(pre.len(), 2);
    assert_eq!(pre[1]["trigger"], "manual");
    let request = server.requests().last().unwrap().json();
    assert!(
        request.to_string().contains("Keep the decisions"),
        "{request}"
    );
    let post = received(&env, "post");
    assert_eq!(post.len(), 1);
    assert_eq!(post[0]["trigger"], "manual");
    assert_eq!(post[0]["compact_summary"], "Kept.");
    assert_eq!(post[0]["trama_compaction_method"], "summary");
}

#[tokio::test(flavor = "multi_thread")]
async fn compact_now_leaves_a_thread_of_an_external_agent_to_the_agent() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([Script::handshake()
        .new_session("sess-1", &[model_option("default")])
        .accept_prompt()
        .chunk("sess-1", "msg-1", "Olá")
        .idle("sess-1", "end_turn")]);
    let env = Env::with_agent_and(&server, &fake, |options| {
        options.with_setting("agents.claude-agent.enabled", json!(true))
    })
    .await;
    let opened = env.runtime.open_workspace(env.project()).await.unwrap();
    let handle = env
        .runtime
        .start_thread(
            opened.opened.checkout.id,
            Prompt::text("Oi").with_model(ModelSpec::new("claude-agent", "default")),
        )
        .await
        .unwrap();
    let thread = handle.thread();
    finish(handle).await;

    let refused = env.runtime.compact_now(thread).await.unwrap_err();

    assert_eq!(refusal(refused), CompactNowRefusal::Agent);
    let usage = env.runtime.context_usage(thread).await.unwrap();
    assert_eq!(usage.window, None);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_configured_agent_model_uses_the_session_choice_and_reports_its_context() {
    let server = TestServer::start().await;
    let mut option = model_option("opus");
    option["options"] = json!([{ "value": "opus", "name": "Opus" }]);
    let fake = FakeAgent::new([
        Script::handshake(),
        Script::handshake()
            .new_session("sess-1", &[option])
            .accept_prompt()
            .chunk("sess-1", "msg-1", "Done.")
            .update(
                "sess-1",
                json!({"sessionUpdate": "usage_update", "used": 2_500, "size": 100_000}),
            )
            .idle("sess-1", "end_turn"),
    ]);
    let env = Env::with_agent_and(&server, &fake, |options| {
        options.with_setting("agents.claude-agent.enabled", json!(true))
    })
    .await;
    let thread = answered(&env, &server, 12, 3).await;
    let catalog = env.runtime.model_catalog(thread).await.unwrap();
    let configured = catalog.sources[1].models[0].spec.clone();

    let (_, outcome) = finish(
        env.runtime
            .prompt_thread(thread, Prompt::text("Go on").with_model(configured))
            .await
            .unwrap()
            .started()
            .unwrap(),
    )
    .await;

    assert!(matches!(
        outcome.turn.state,
        trama_core::TurnState::Completed { .. }
    ));
    let usage = env.runtime.context_usage(thread).await.unwrap();
    assert_eq!((usage.used, usage.window), (Some(2_500), Some(100_000)));
    let updated = env.runtime.model_catalog(thread).await.unwrap();
    assert_eq!(updated.sources[1].models[0].spec.model, "opus");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_source_that_does_not_list_its_models_fails_after_the_timeout_and_the_others_arrive_first()
 {
    let server = TestServer::start().await;
    // The agent starts and never answers the options of a new session.
    let stuck =
        || Script::handshake_with(json!({"session": {"options": {}}})).expect("session/options");
    let recovers = Script::handshake_with(json!({"session": {"options": {}}}))
        .expect("session/options")
        .reply(json!({"configOptions": [model_option("opus")]}));
    let fake = FakeAgent::new([
        stuck(),
        Script::default().expect("initialize"),
        Script::handshake(),
        recovers,
    ]);
    let env = Env::with_agent_and(&server, &fake, |options| {
        options
            .with_setting("agents.claude-agent.enabled", json!(true))
            .with_setting("model_picker.load_timeout", json!(1))
    })
    .await;
    let thread = answered(&env, &server, 12, 3).await;
    let (updates, mut arrived) = tokio::sync::mpsc::unbounded_channel();

    let catalog = env
        .runtime
        .watch_model_catalog(thread, None, updates)
        .await
        .unwrap();

    let state = |catalog: &trama_runtime::ModelCatalog| -> Vec<(String, bool, bool)> {
        catalog
            .sources
            .iter()
            .map(|source| (source.id.clone(), source.loading, source.failure.is_some()))
            .collect()
    };
    let mut seen = Vec::new();
    while let Ok(partial) = arrived.try_recv() {
        seen.push(state(&partial));
    }
    let loading = |id: &str, loading: bool, failed: bool| (id.to_owned(), loading, failed);
    assert_eq!(
        seen.first(),
        Some(&vec![
            loading("anthropic", true, false),
            loading("claude-agent", true, false)
        ])
    );
    assert!(
        seen.contains(&vec![
            loading("anthropic", false, false),
            loading("claude-agent", true, false)
        ]),
        "the provider arrives while the agent still loads: {seen:?}"
    );
    assert_eq!(
        state(&catalog),
        [
            loading("anthropic", false, false),
            loading("claude-agent", false, true)
        ]
    );
    assert_eq!(catalog.sources[0].models.len(), 2);
    assert_eq!(
        catalog.sources[1].failure.as_deref(),
        Some("Claude Agent didn't list its models in 1 s.")
    );

    assert_eq!(fake.params("session/options").len(), 1);
    fake.gone(0).await;

    let timed_out_retry = env
        .runtime
        .retry_model_catalog(thread, "claude-agent")
        .await
        .unwrap();
    assert!(timed_out_retry.sources[0].failure.is_some());
    fake.gone(1).await;
    let state = env
        .runtime
        .agent_states()
        .unwrap()
        .into_iter()
        .find(|state| state.id == "claude-agent")
        .unwrap();
    assert_eq!(state.login, trama_runtime::LoginState::Unchecked);

    let recovered = env
        .runtime
        .retry_model_catalog(thread, "claude-agent")
        .await
        .unwrap();
    assert_eq!(recovered.sources.len(), 1);
    let agent = &recovered.sources[0];
    assert!(agent.failure.is_none(), "{agent:?}");
    assert!(agent.models.iter().any(|model| model.spec.model == "opus"));
}
