//! The context menu of the composer bar at the runtime's seam (#168): the breakdown by what the
//! request carries, with the tool results by tool and the system prompt apart from the tool
//! definitions, "Soft Compaction", and the automatic compaction setting.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::fs;
use std::pin::pin;

use common::anthropic::{listed, listing, message_end, message_start, text_block};
use common::{Env, PATIENCE, Reply, TestServer, finish, tool_use_block};
use serde_json::{Value, json};
use trama_core::external::SessionId;
use trama_core::{CompactionContent, CompactionMethod, ThreadId};
use trama_runtime::{CompactNowRefusal, InstanceEvent, ModelSpec, Prompt, RuntimeError};

const MODEL: &str = "claude-haiku-4-5";

/// The size of the file the model reads, larger than what soft compaction keeps of a result and
/// within a page of `read_file`.
const LONG: usize = 13_000;

fn call(id: &str, tool: &str, input: &Value) -> Reply {
    Reply::sse(
        message_start("msg_1", 10)
            + &tool_use_block(0, id, tool, input)
            + &message_end("tool_use", 5),
    )
}

fn answer(text: &str, input: u64) -> Reply {
    Reply::sse(
        message_start("msg_2", input) + &text_block(0, &[text]) + &message_end("end_turn", 1),
    )
}

/// The conversation requests the server received.
fn conversation(server: &TestServer) -> Vec<Value> {
    server
        .requests()
        .iter()
        .filter(|request| request.method == "POST" && request.path == "/v1/messages")
        .map(common::Recorded::json)
        .collect()
}

/// A thread whose model read a long file `reads` times and then listed the project four times,
/// so the long results are old enough for soft compaction.
async fn worked(env: &Env, server: &TestServer, reads: usize) -> ThreadId {
    worked_and_answered(env, server, reads, "Read it.").await
}

async fn worked_and_answered(env: &Env, server: &TestServer, reads: usize, text: &str) -> ThreadId {
    script_reading(env, server, reads, text);
    let opened = env.runtime.open_workspace(env.project()).await.unwrap();
    let prompt = Prompt::text("Read the big files").with_model(ModelSpec::new("anthropic", MODEL));
    let handle = env
        .runtime
        .start_thread(opened.opened.checkout.id, prompt)
        .await
        .unwrap();
    let thread = handle.thread();
    finish(handle).await;
    thread
}

fn script_reading(env: &Env, server: &TestServer, reads: usize, text: &str) {
    server.always("GET", "/v1/models", listing(vec![listed(MODEL, 32_000)]));
    // Each call differs from the others, or the turn stops the repeated ones.
    let line = format!("{}\n", "x".repeat(99));
    for read in 1..=reads {
        let file = format!("big{read}.txt");
        fs::write(env.project().join(&file), line.repeat(LONG / 100)).unwrap();
        let id = format!("toolu_read_{read}");
        server.reply(call(&id, "read_file", &json!({ "path": file })));
    }
    for list in 1..=4 {
        let folder = format!("folder{list}");
        fs::create_dir_all(env.project().join(&folder)).unwrap();
        let id = format!("toolu_list_{list}");
        server.reply(call(&id, "list_directory", &json!({ "path": folder })));
    }
    server.reply(answer(text, 9_000));
}

fn refusal(error: RuntimeError) -> CompactNowRefusal {
    match error {
        RuntimeError::CompactNow(refusal) => refusal,
        other => panic!("not a refusal of the compaction: {other}"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn thread_created_is_published_with_its_automatic_compaction_already_saved() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let workspace = env.runtime.open_workspace(env.project()).await.unwrap();
    let workspace = workspace.opened.workspace.id;
    let mut events = env.runtime.subscribe();
    let mut creating = pin!(env.runtime.create_thread(workspace));
    let event = tokio::time::timeout(PATIENCE, async {
        tokio::select! {
            biased;
            event = events.recv() => event,
            created = &mut creating => {
                created.unwrap();
                events.recv().await
            }
        }
    })
    .await
    .unwrap()
    .unwrap();
    let InstanceEvent::ThreadCreated { thread, .. } = event else {
        panic!("expected the new thread, received {event:?}");
    };
    // Read through a separate database connection without polling the creator again.
    assert_eq!(
        env.other_connection()
            .compaction_modes(thread)
            .unwrap()
            .automatic,
        Some(true)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_breakdown_splits_the_prompt_and_the_tool_results_by_tool_in_bytes() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let thread = worked(&env, &server, 1).await;

    let usage = env.runtime.context_usage(thread).await.unwrap();

    assert_eq!(usage.compact_at, Some(750_000));
    assert!(usage.automatic);
    let parts = &usage.breakdown;
    let last = conversation(&server).pop().unwrap();
    let system = match &last["system"] {
        Value::String(text) => text.len(),
        blocks => blocks
            .as_array()
            .unwrap()
            .iter()
            .map(|block| block["text"].as_str().unwrap().len())
            .sum(),
    };
    assert_eq!(
        parts.system_prompt, system as u64,
        "the system prompt is the text the last request carried"
    );
    assert!(parts.tool_definitions > 1_000, "{parts:?}");
    assert!(
        parts.user_messages > 0 && parts.assistant_prose > 0,
        "{parts:?}"
    );
    assert!(parts.tool_inputs > 0, "{parts:?}");
    let tools: Vec<&str> = parts
        .tool_outputs
        .iter()
        .map(|(tool, _)| tool.as_str())
        .collect();
    assert_eq!(tools, ["read_file", "list_directory"], "the largest first");
    assert!(parts.tool_outputs[0].1 > LONG as u64, "{parts:?}");
    assert_eq!(
        parts.total(),
        parts.system_prompt
            + parts.tool_definitions
            + parts.user_messages
            + parts.assistant_prose
            + parts.tool_inputs
            + parts.tool_output_bytes()
    );

    let reopened = env.other_runtime(&server, |options| options).await;
    let before_any_request = reopened.context_usage(thread).await.unwrap();
    assert_eq!(before_any_request.breakdown, usage.breakdown);
}

#[tokio::test(flavor = "multi_thread")]
async fn before_the_first_request_the_breakdown_estimates_the_tool_definitions_apart() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    server.always("GET", "/v1/models", listing(vec![listed(MODEL, 32_000)]));
    let opened = env.runtime.open_workspace(env.project()).await.unwrap();
    let thread = env
        .runtime
        .create_thread(opened.opened.workspace.id)
        .await
        .unwrap()
        .id;

    let estimated = env.runtime.context_usage(thread).await.unwrap().breakdown;

    assert_eq!(estimated.system_prompt, 0, "{estimated:?}");
    assert!(estimated.tool_definitions > 1_000, "{estimated:?}");
    // The estimate is what the first request carries: the schemas of the tools the turn offers.
    server.reply(answer("Hello.", 10));
    let prompt = Prompt::text("Hi").with_model(ModelSpec::new("anthropic", MODEL));
    finish(
        env.runtime
            .prompt_thread(thread, prompt)
            .await
            .unwrap()
            .started()
            .unwrap(),
    )
    .await;
    let measured = env.runtime.context_usage(thread).await.unwrap().breakdown;
    assert_eq!(estimated.tool_definitions, measured.tool_definitions);
}

#[tokio::test(flavor = "multi_thread")]
async fn soft_compaction_keeps_results_in_the_subagent_budget_but_trims_the_parent() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let parent = worked(&env, &server, 8).await;
    let child = {
        let mut db = env.other_connection();
        let version = db.thread(parent).unwrap().mutation_version;
        db.child_thread(parent, &SessionId::new("subagent"), version)
            .unwrap()
            .id
    };
    script_reading(&env, &server, 8, "Read it.");
    let prompt = Prompt::text("Read the big files").with_model(ModelSpec::new("anthropic", MODEL));
    let handle = env
        .runtime
        .prompt_thread(child, prompt)
        .await
        .unwrap()
        .started()
        .unwrap();
    let (_, outcome) = finish(handle).await;
    assert!(matches!(
        outcome.turn.state,
        trama_core::TurnState::Completed { .. }
    ));

    assert_eq!(
        env.runtime.soft_compact(parent).await.unwrap(),
        CompactionMethod::Soft
    );
    let child_error = env.runtime.soft_compact(child).await.unwrap_err();
    assert_eq!(refusal(child_error), CompactNowRefusal::NothingToCompact);
}

#[tokio::test(flavor = "multi_thread")]
async fn soft_compaction_trims_old_results_without_a_model_request_and_keeps_the_messages() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let thread = worked(&env, &server, 1).await;
    let before = env.runtime.context_usage(thread).await.unwrap().breakdown;
    let requests = conversation(&server).len();
    // Within the default budget of 64 KiB, as the reference's, the thread has nothing to trim.
    let within = env.runtime.soft_compact(thread).await.unwrap_err();
    assert_eq!(refusal(within), CompactNowRefusal::NothingToCompact);
    // A budget below the long result trims it, and only it (#180).
    fs::write(
        env.runtime.instance().settings(),
        json!({ "compaction": { "soft_max_bytes": 8_000 } }).to_string(),
    )
    .unwrap();

    env.runtime.toggle_soft_compaction(thread).await.unwrap();
    let method = env.runtime.compact_now(thread).await.unwrap();

    assert_eq!(method, CompactionMethod::Soft);
    assert_eq!(conversation(&server).len(), requests, "no model request");
    let transcript = env.runtime.transcript(thread).await.unwrap();
    let markers: Vec<&CompactionContent> = transcript
        .turns
        .iter()
        .flat_map(|record| &record.compactions)
        .map(|marker| &marker.content)
        .collect();
    let [CompactionContent::Soft { truncated }] = markers.as_slice() else {
        panic!("one soft marker: {markers:?}");
    };
    assert_eq!(truncated.len(), 1);
    assert_eq!(
        (
            truncated[0].tool.as_str(),
            truncated[0].tool_use_id.as_str()
        ),
        ("read_file", "toolu_read_1")
    );
    let after = env.runtime.context_usage(thread).await.unwrap().breakdown;
    assert!(
        after.tool_outputs[0].1 < before.tool_outputs[0].1,
        "{after:?}"
    );
    assert_eq!(after.user_messages, before.user_messages);

    let again = env.runtime.soft_compact(thread).await.unwrap_err();
    assert_eq!(refusal(again), CompactNowRefusal::NothingToCompact);

    server.reply(answer("Done.", 12));
    finish(
        env.runtime
            .prompt_thread(thread, Prompt::text("Go on"))
            .await
            .unwrap()
            .started()
            .unwrap(),
    )
    .await;
    let all = conversation(&server);
    let (previous, next) = (&all[all.len() - 2], &all[all.len() - 1]);
    let text = next["messages"].to_string();
    assert!(text.contains("Trimmed by soft compaction"), "{next}");
    assert!(
        text.contains("Read the big files") && text.contains("Go on"),
        "{next}"
    );
    assert!(
        next["messages"].to_string().len() < previous["messages"].to_string().len(),
        "the next request is smaller"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn without_the_automatic_compaction_the_request_does_not_ask_for_it_at_the_trigger() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    server.always(
        "GET",
        "/v1/models",
        listing(vec![listed("claude-opus-5-5", 32_000)]),
    );
    server.reply(answer("First", 12));
    server.reply(answer("Second", 12));
    let first = env.start("Hi").await;
    let thread = first.thread();
    finish(first).await;
    assert!(
        conversation(&server)[0]["context_management"].is_object(),
        "on by default"
    );
    fs::write(
        env.runtime.instance().settings(),
        json!({ "compaction": { "automatic": false } }).to_string(),
    )
    .unwrap();

    let new = env.start("Hello").await;
    let new_thread = new.thread();
    finish(new).await;

    let second = conversation(&server).pop().unwrap();
    assert!(second.get("context_management").is_none(), "{second}");
    assert!(
        !env.runtime
            .context_usage(new_thread)
            .await
            .unwrap()
            .automatic
    );
    // The thread created before the change keeps the default it copied (#181).
    assert!(env.runtime.context_usage(thread).await.unwrap().automatic);
}

#[tokio::test(flavor = "multi_thread")]
async fn soft_compaction_on_in_the_thread_compacts_at_the_trigger_without_a_summary() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let thread = worked(&env, &server, 3).await;
    let tokens = env
        .runtime
        .context_usage(thread)
        .await
        .unwrap()
        .breakdown
        .total()
        / 4;
    // The existing history fits the budget. The new prompt and the history together exceed it.
    env.runtime.toggle_soft_compaction(thread).await.unwrap();
    assert!(env.runtime.context_usage(thread).await.unwrap().soft);
    fs::write(
        env.runtime.instance().settings(),
        json!({ "compaction": { "soft_max_bytes": LONG * 4 } }).to_string(),
    )
    .unwrap();
    // A window the thread no longer fits, and fits once the three long results are trimmed; a
    // runtime of its own reads the catalog with it.
    let mut small = listed(MODEL, 1_000);
    small["max_input_tokens"] = json!(tokens + 4_500);
    server.always("GET", "/v1/models", listing(vec![small]));
    let runtime = env.other_runtime(&server, |options| options).await;
    server.reply(answer("Done.", 12));
    let requests = conversation(&server).len();

    finish(
        runtime
            .prompt_thread(thread, Prompt::text("Go on.".repeat(2 * LONG / 6)))
            .await
            .unwrap()
            .started()
            .unwrap(),
    )
    .await;

    let all = conversation(&server);
    assert_eq!(all.len(), requests + 1, "no summary request");
    assert!(
        all[requests]["messages"]
            .to_string()
            .contains("Trimmed by soft compaction"),
        "{}",
        all[requests]
    );
    let methods: Vec<CompactionMethod> = runtime
        .transcript(thread)
        .await
        .unwrap()
        .turns
        .iter()
        .flat_map(|record| &record.compactions)
        .map(|marker| marker.content.method())
        .collect();
    assert_eq!(methods, [CompactionMethod::Soft]);
}

#[tokio::test(flavor = "multi_thread")]
async fn soft_compaction_falls_back_if_it_cannot_get_below_the_long_context_limit() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let thread = worked_and_answered(&env, &server, 1, &"Prior response. ".repeat(1_000)).await;
    let before = env.runtime.context_usage(thread).await.unwrap().breakdown;
    let threshold = (before.total() - before.tool_outputs[0].1) / 4 - 1_500;
    fs::write(
        env.runtime.instance().settings(),
        json!({
            "compaction": { "method": "soft", "avoid_long_context": true, "soft_max_bytes": 4_000 },
            "models": {
                format!("anthropic/{MODEL}"): {
                    "pricing": { "input": 1, "output": 2, "long_context_threshold": threshold }
                }
            }
        })
        .to_string(),
    )
    .unwrap();
    let usage = env.runtime.context_usage(thread).await.unwrap();
    assert_eq!(usage.compact_at, Some(threshold));
    server.reply(answer(
        "<summary>Already read the requested file.</summary>",
        12,
    ));
    server.reply(answer("Done.", 12));
    let sent = conversation(&server).len();
    finish(
        env.runtime
            .prompt_thread(thread, Prompt::text("Go on"))
            .await
            .unwrap()
            .started()
            .unwrap(),
    )
    .await;
    let transcript = env.runtime.transcript(thread).await.unwrap();
    let methods: Vec<_> = transcript
        .turns
        .last()
        .unwrap()
        .compactions
        .iter()
        .map(|marker| marker.content.method())
        .collect();
    assert_eq!(methods, [CompactionMethod::Soft, CompactionMethod::Summary]);
    let requests = conversation(&server);
    assert_eq!(requests.len(), sent + 2);
    assert!(
        requests[sent + 1]["messages"]
            .to_string()
            .contains("Already read the requested file.")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn automatic_compaction_is_a_mode_of_each_thread_and_the_setting_gives_its_default() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    server.always(
        "GET",
        "/v1/models",
        listing(vec![listed("claude-opus-5-5", 32_000)]),
    );
    for text in ["One", "Two", "Three", "Four", "Five"] {
        server.reply(answer(text, 12));
    }
    let off = env.start("Hi").await;
    let off_thread = off.thread();
    finish(off).await;
    let on = env.start("Hello").await;
    let on_thread = on.thread();
    finish(on).await;

    // "Automatic Compaction" off in one thread (#180) leaves the other on.
    env.runtime
        .toggle_automatic_compaction(off_thread)
        .await
        .unwrap();
    assert!(
        !env.runtime
            .context_usage(off_thread)
            .await
            .unwrap()
            .automatic
    );
    assert!(
        env.runtime
            .context_usage(on_thread)
            .await
            .unwrap()
            .automatic
    );
    for thread in [off_thread, on_thread] {
        finish(
            env.runtime
                .prompt_thread(thread, Prompt::text("Again"))
                .await
                .unwrap()
                .started()
                .unwrap(),
        )
        .await;
    }
    let sent = conversation(&server);
    let (off_request, on_request) = (&sent[sent.len() - 2], &sent[sent.len() - 1]);
    assert!(
        off_request.get("context_management").is_none(),
        "{off_request}"
    );
    assert!(on_request["context_management"].is_object(), "{on_request}");

    // A thread copies the setting when it is created (#181), as the reference's
    // `initialize_new_thread_settings`: a change of the setting reaches only the new threads.
    fs::write(
        env.runtime.instance().settings(),
        json!({ "compaction": { "automatic": false } }).to_string(),
    )
    .unwrap();
    env.runtime
        .toggle_automatic_compaction(off_thread)
        .await
        .unwrap();
    assert!(
        env.runtime
            .context_usage(off_thread)
            .await
            .unwrap()
            .automatic
    );
    assert!(
        env.runtime
            .context_usage(on_thread)
            .await
            .unwrap()
            .automatic
    );
    let new = env.start("New").await;
    let new_thread = new.thread();
    finish(new).await;
    assert!(
        !env.runtime
            .context_usage(new_thread)
            .await
            .unwrap()
            .automatic
    );
    assert!(!env.runtime.context_usage(new_thread).await.unwrap().soft);
}
