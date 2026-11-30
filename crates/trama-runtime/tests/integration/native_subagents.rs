//! The native subagents of the Trama agent (#184, L103, L105, L108, L112): `spawn_subthread`
//! shows by the delegation setting, creates a child thread in an isolated copy of the parent's
//! checkout and returns at once with its id, link and status; the child's last message reaches
//! the parent as a `<subagent-completion>`, waking an idle parent or joining its turn between
//! rounds; and `merge_checkout` naming the child brings its changes back.
//!
//! The child's requests, the turns its report opens and the title requests go to the server's
//! side queue, which answers each with the same reply, so the order they come in does not matter.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::sync::Arc;

use serde_json::{Value, json};
use tokio::sync::Notify;
use trama_core::{ContentBlock, Role, ThreadId};
use trama_runtime::{
    AUTOMATIC_POLICY, ChildKind, MachineSample, NO_FINAL_MESSAGE, ON_REQUEST_POLICY, Prompt,
    STOPPED_BY_USER, SpawnRequest, ThreadSummary, subagent_update,
};

use crate::common::anthropic::{listed, listing, message_end, message_start, text_block};
use crate::common::machine::FakeMachine;
use crate::common::server::{Piece, is_title_request};
use crate::common::{Recorded, Reply, finish, system_text, wait_until};
use crate::isolation::{Scene, done, git, repository, tool_call};

/// The child's answer, which every request of the side queue gets.
pub const CHILD_ANSWER: &str = "Audited the retries: all three paths back off.";

pub fn answer(text: &str) -> Reply {
    Reply::sse(message_start("msg_9", 10) + &text_block(0, &[text]) + &message_end("end_turn", 1))
}

/// Whether the request is a child's, by the section only a subthread's system prompt has.
pub fn is_child(request: &Recorded) -> bool {
    String::from_utf8_lossy(&request.body).contains("## Subthread")
}

/// Whether the request is the first of a turn a child's report opened: its last message is the
/// report.
pub fn has_report(request: &Recorded) -> bool {
    let body: Value = serde_json::from_slice(&request.body).unwrap_or_default();
    body["messages"]
        .as_array()
        .and_then(|messages| messages.last())
        .is_some_and(|last| {
            last["role"] == "user"
                && last["content"].as_array().is_some_and(|blocks| {
                    blocks.iter().any(|block| {
                        block["text"]
                            .as_str()
                            .is_some_and(|text| text.starts_with("<subagent-completion"))
                    })
                })
        })
}

/// A scene whose side queue answers the titles, the child and the turns the reports open.
pub async fn scene(settings: Value, side: Reply) -> Scene {
    let scene = Scene::new(settings).await;
    repository(&scene.project());
    scene.server.side(
        |request| is_title_request(request) || is_child(request) || has_report(request),
        side,
    );
    scene
}

async fn paused_scene() -> (Scene, Arc<Notify>) {
    let release = Arc::new(Notify::new());
    let mut blocked = answer(CHILD_ANSWER);
    blocked.body.insert(0, Piece::Wait(Arc::clone(&release)));
    (scene(json!({}), blocked).await, release)
}

async fn release_child(scene: &Scene, release: &Notify, child: ThreadId) {
    scene.server.side(
        |request| is_title_request(request) || is_child(request) || has_report(request),
        answer(CHILD_ANSWER),
    );
    wait_until("the child finishing after the idle parent", async || {
        release.notify_waiters();
        let transcript = scene.env.runtime.transcript(child).await.ok()?;
        transcript.turns.last()?.turn.state.is_final().then_some(())
    })
    .await;
}

pub fn spawn(input: &Value) -> Reply {
    tool_call("spawn_subthread", input)
}

/// The tool definition the request offers with the name, if it does.
pub fn offered<'a>(request: &'a Value, name: &str) -> Option<&'a Value> {
    request["tools"]
        .as_array()?
        .iter()
        .find(|tool| tool["name"] == name)
}

/// The result of the request's call `toolu_1`.
pub fn spawn_result(request: &Value) -> Value {
    let block = request["messages"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|message| message["content"].as_array().cloned().unwrap_or_default())
        .rfind(|block| block["type"] == "tool_result" && block["tool_use_id"] == "toolu_1")
        .unwrap();
    assert_eq!(block["is_error"], false, "{block}");
    serde_json::from_str(block["content"].as_str().unwrap()).unwrap()
}

/// The last tool result of the request.
pub fn last_result(request: &Value) -> Value {
    request["messages"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|message| message["content"].as_array().cloned().unwrap_or_default())
        .rfind(|block| block["type"] == "tool_result")
        .unwrap()
}

/// The conversation requests of the main queue, without the title requests.
pub fn requests(scene: &Scene) -> Vec<Value> {
    scene
        .server
        .requests()
        .iter()
        .filter(|request| request.method == "POST" && request.path == "/v1/messages")
        .map(Recorded::json)
        .collect()
}

/// The threads of the project's workspace, as the sidebar lists them.
pub async fn rows(scene: &Scene) -> Vec<ThreadSummary> {
    let workspace = scene
        .env
        .runtime
        .open_workspace(scene.project())
        .await
        .unwrap()
        .opened
        .workspace
        .id;
    scene.env.runtime.threads(workspace).await.unwrap()
}

/// The reports the parent's transcript holds, once its last turn ended.
pub async fn reports(scene: &Scene, parent: ThreadId) -> Vec<String> {
    wait_until("the report reaching the parent", async || {
        let transcript = scene.env.runtime.transcript(parent).await.ok()?;
        let found: Vec<String> = transcript
            .turns
            .iter()
            .flat_map(|record| &record.messages)
            .filter(|message| message.role == Role::User)
            .flat_map(|message| &message.content)
            .filter_map(|block| match block {
                ContentBlock::Text { text } if text.starts_with("<subagent-completion") => {
                    Some(text.clone())
                }
                _ => None,
            })
            .collect();
        let settled = transcript
            .turns
            .iter()
            .all(|record| record.turn.state.is_final());
        (settled && !found.is_empty()).then_some(found)
    })
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn the_model_sees_spawn_subthread_and_the_delegation_policy_unless_delegation_is_never() {
    for (delegation, policy) in [
        (None, Some(AUTOMATIC_POLICY)),
        (Some("on_request"), Some(ON_REQUEST_POLICY)),
        (Some("never"), None),
    ] {
        let settings = delegation.map_or_else(
            || json!({}),
            |level| json!({ "subagents": { "delegation": level } }),
        );
        let scene = scene(settings, answer("Pronto.")).await;
        scene.server.reply(done());

        scene.run(Prompt::text("start")).await;

        let request = &requests(&scene)[0];
        let system = system_text(request).unwrap();
        if let Some(policy) = policy {
            let tool = offered(request, "spawn_subthread").expect("the tool is offered");
            assert!(
                tool["description"]
                    .as_str()
                    .unwrap()
                    .starts_with("Starts an independent background subthread for delegated work.")
            );
            let schema = &tool["input_schema"];
            let mut properties: Vec<&String> =
                schema["properties"].as_object().unwrap().keys().collect();
            properties.sort();
            assert_eq!(properties, ["model", "profile", "prompt", "title"]);
            assert_eq!(schema["required"], json!(["prompt"]));
            assert!(
                system.contains(&format!("## Subagents\n\n{policy}")),
                "{system}"
            );
        } else {
            assert!(offered(request, "spawn_subthread").is_none());
            assert!(!system.contains("## Subagents"), "{system}");
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_spawn_returns_at_once_and_the_child_reports_to_the_idle_parent_in_a_new_turn() {
    let (scene, release) = paused_scene().await;
    scene.server.reply(spawn(
        &json!({ "prompt": "Audit the retry handling.", "title": "Audit retry handling" }),
    ));
    scene.server.reply(done());

    let (parent, _) = scene.run(Prompt::text("delegate the audit")).await;

    let result = spawn_result(&requests(&scene)[1]);
    let child: ThreadId = result["thread_id"].as_str().unwrap().parse().unwrap();
    assert_eq!(result["url"], format!("trama://thread/{child}"));
    assert_eq!(result["status"], "started");
    let threads = rows(&scene).await;
    let row = threads.iter().find(|row| row.thread.id == child).unwrap();
    assert_eq!(row.parent, Some(parent));
    assert_eq!(row.child_kind, Some(ChildKind::NativeSubagent));
    assert_eq!(row.thread.title.as_deref(), Some("Audit retry handling"));
    let copy = scene.copy(child).await;
    assert_ne!(copy, scene.project(), "the child works in its own copy");

    // Keep the child's reply blocked until the parent's turn closes. The spawn must already
    // have returned by then. Replies arriving after the release need no gate.
    release_child(&scene, &release, child).await;
    let reports = reports(&scene, parent).await;
    assert_eq!(
        reports,
        [format!(
            "<subagent-completion from=\"{child}\" status=\"completed\">\n{CHILD_ANSWER}\n\
             </subagent-completion>"
        )]
    );
    let transcript = scene.env.runtime.transcript(parent).await.unwrap();
    assert_eq!(
        transcript.turns.len(),
        2,
        "the report opened a turn of its own"
    );
    let child_request = scene
        .server
        .side_requests()
        .into_iter()
        .find(is_child)
        .unwrap()
        .json();
    assert!(
        child_request["messages"][0]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("Audit the retry handling."),
        "{child_request}"
    );
    assert!(
        system_text(&child_request)
            .unwrap()
            .contains(&format!("Its parent thread ID is `{parent}`"))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_child_without_a_final_message_reports_that_it_had_none() {
    let silent = Reply::sse(message_start("msg_9", 10) + &message_end("end_turn", 1));
    let scene = scene(json!({}), silent).await;
    scene.server.reply(spawn(
        &json!({ "prompt": "Look around.", "title": "Look around" }),
    ));
    scene.server.reply(done());

    let (parent, _) = scene.run(Prompt::text("delegate")).await;

    let child = spawn_result(&requests(&scene)[1])["thread_id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(
        reports(&scene, parent).await,
        [format!(
            "<subagent-completion from=\"{child}\" status=\"completed\">\n{NO_FINAL_MESSAGE}\n\
             </subagent-completion>"
        )]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_subthread_inherits_the_parents_provider_model_and_rejects_acp() {
    let scene = scene(
        json!({ "model": "anthropic/claude-opus-5-5" }),
        answer(CHILD_ANSWER),
    )
    .await;
    scene.server.always(
        "GET",
        "/v1/models",
        listing(vec![
            listed("claude-opus-5-5", 32_000),
            listed("claude-haiku-4-5", 32_000),
        ]),
    );
    scene
        .server
        .reply(spawn(&json!({ "prompt": "Audit.", "title": "Audit" })));
    scene.server.reply(done());
    let model = trama_runtime::ModelSpec::new("anthropic", "claude-haiku-4-5");
    let (parent, _) = scene.run(Prompt::text("Delegate").with_model(model)).await;
    reports(&scene, parent).await;
    let child = scene
        .server
        .side_requests()
        .into_iter()
        .find(is_child)
        .unwrap()
        .json();
    assert_eq!(child["model"], "claude-haiku-4-5");

    let mut request = SpawnRequest::new("Audit.");
    request.model = Some("claude-agent/default".to_owned());
    let refused = scene
        .env
        .runtime
        .spawn_subagent(parent, request)
        .await
        .unwrap_err();
    assert!(refused.to_string().contains("requires a provider model"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_provider_turn_reports_failure_to_the_parent() {
    let scene = scene(json!({}), Reply::json(400, json!({
        "type": "error", "error": { "type": "invalid_request_error", "message": "Failed in fixture" }
    }))).await;
    scene
        .server
        .reply(spawn(&json!({ "prompt": "Audit.", "title": "Audit" })));
    scene.server.reply(done());
    let (parent, _) = scene.run(Prompt::text("delegate")).await;
    let report = reports(&scene, parent).await;
    assert_eq!(report.len(), 1);
    assert!(report[0].contains("status=\"failed\""));
    assert!(report[0].contains(NO_FINAL_MESSAGE));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_report_stays_queued_if_the_parent_is_archived_before_the_child_finishes() {
    let (scene, release) = paused_scene().await;
    scene
        .server
        .reply(spawn(&json!({ "prompt": "Audit.", "title": "Audit" })));
    scene.server.reply(done());
    let (parent, _) = scene.run(Prompt::text("delegate")).await;
    let child: ThreadId = spawn_result(&requests(&scene)[1])["thread_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let runtime = &scene.env.runtime;
    runtime.archive_thread(parent).await.unwrap();
    release_child(&scene, &release, child).await;
    wait_until(
        "the archived parent receiving a queued report",
        async || {
            let queued = runtime.queue(parent).await.ok()?;
            (queued.len() == 1).then_some(())
        },
    )
    .await;
    assert_eq!(runtime.transcript(parent).await.unwrap().turns.len(), 1);
    runtime.unarchive_thread(parent).await.unwrap();
    scene.server.reply(done());
    let handle = runtime
        .prompt_thread(parent, Prompt::text("continue"))
        .await
        .unwrap()
        .started()
        .unwrap();
    finish(handle).await;
    assert_eq!(reports(&scene, parent).await.len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_report_joins_the_parent_turn_under_way_between_rounds() {
    let scene = Scene::new(json!({})).await;
    repository(&scene.project());
    // Only the child goes to the side queue: the parent's rounds stay in the scripted order.
    scene.server.side(
        |request| is_title_request(request) || is_child(request),
        answer(CHILD_ANSWER),
    );
    let gate = scene.env.home().join("gate");
    scene
        .server
        .reply(spawn(&json!({ "prompt": "Audit.", "title": "Audit" })));
    scene.server.reply(tool_call(
        "terminal",
        &json!({
            "command": format!("while [ ! -e '{}' ]; do sleep 0.05; done; echo ok", gate.display())
        }),
    ));
    scene.server.reply(done());
    let checkout = scene.checkout().await;
    let handle = scene
        .env
        .runtime
        .start_thread(checkout, Prompt::text("delegate and wait"))
        .await
        .unwrap();
    let parent = handle.thread();

    let child: ThreadId = wait_until("the child", async || {
        rows(&scene)
            .await
            .into_iter()
            .find(|row| row.parent == Some(parent))
            .map(|row| row.thread.id)
    })
    .await;
    wait_until("the child's turn ending", async || {
        let transcript = scene.env.runtime.transcript(child).await.ok()?;
        let ended = !transcript.turns.is_empty()
            && transcript
                .turns
                .iter()
                .all(|record| record.turn.state.is_final());
        // The report waits in the parent's queue once the child ended.
        let queued = !scene.env.runtime.queue(parent).await.ok()?.is_empty();
        (ended && queued).then_some(())
    })
    .await;
    fs::write(&gate, "").unwrap();
    finish(handle).await;

    let last = requests(&scene).pop().unwrap();
    let messages = last["messages"].as_array().unwrap();
    let report = messages.last().unwrap();
    assert_eq!(report["role"], "user");
    assert!(
        report["content"]
            .as_array()
            .unwrap()
            .iter()
            .any(|block| block["text"]
                .as_str()
                .is_some_and(|text| text.starts_with(&format!(
                    "<subagent-completion from=\"{child}\" status=\"completed\">"
                )))),
        "{report}"
    );
    let transcript = scene.env.runtime.transcript(parent).await.unwrap();
    assert_eq!(
        transcript.turns.len(),
        1,
        "the report joined the turn under way"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_child_whose_copy_cannot_be_made_exists_and_the_spawn_says_start_failed() {
    let machine = FakeMachine::default();
    let scene = Scene::with(json!({}), machine.clone()).await;
    repository(&scene.project());
    scene.server.side(is_title_request, answer("Pronto."));
    scene.server.reply(done());
    let (parent, _) = scene.run(Prompt::text("start")).await;
    machine.set(MachineSample {
        disk_free_gib: Some(5.0),
        ..MachineSample::default()
    });
    scene
        .server
        .reply(spawn(&json!({ "prompt": "Audit.", "title": "Audit" })));
    scene.server.reply(done());

    let handle = scene
        .env
        .runtime
        .prompt_thread(parent, Prompt::text("delegate"))
        .await
        .unwrap()
        .started()
        .unwrap();
    finish(handle).await;

    let result = spawn_result(&requests(&scene)[2]);
    assert_eq!(result["status"], "start_failed");
    assert!(
        result["error"]
            .as_str()
            .unwrap()
            .contains("disk_min_free_gib"),
        "{result}"
    );
    let child: ThreadId = result["thread_id"].as_str().unwrap().parse().unwrap();
    let threads = rows(&scene).await;
    let row = threads.iter().find(|row| row.thread.id == child).unwrap();
    assert_eq!(row.parent, Some(parent));
    let natives = scene.env.runtime.native_subagents(parent).await.unwrap();
    assert_eq!(natives.len(), 1);
    assert_eq!(natives[0].thread, child);
    assert_eq!(
        natives[0].status,
        trama_core::ThreadStatus::Failed,
        "it shows as failed"
    );
    let refused = scene
        .env
        .runtime
        .prompt_thread(child, Prompt::text("Continue"))
        .await
        .unwrap_err();
    assert!(
        matches!(refused, trama_runtime::RuntimeError::NotIsolated { thread } if thread == child)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn merge_checkout_naming_the_child_brings_its_changes_back_to_the_parent() {
    merge_child(false, true).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn merge_checkout_naming_the_child_targets_the_parents_isolated_worktree() {
    merge_child(true, true).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn merge_checkout_naming_the_child_targets_the_parents_isolated_timeline() {
    merge_child(true, false).await;
}

async fn merge_child(isolated_parent: bool, uses_git: bool) {
    let settings = json!({
        "permissions": { "allow": ["merge_checkout"] },
        "workspace": { "new_thread_checkout": if isolated_parent { "isolated" } else { "local" } }
    });
    let scene = if uses_git {
        scene(settings, answer(CHILD_ANSWER)).await
    } else {
        let scene = Scene::new(settings).await;
        fs::write(scene.project().join("a.txt"), "um\n").unwrap();
        scene.server.side(
            |request| is_title_request(request) || is_child(request) || has_report(request),
            answer(CHILD_ANSWER),
        );
        scene
    };
    scene.server.reply(spawn(
        &json!({ "prompt": "Change a.txt.", "title": "Change a" }),
    ));
    scene.server.reply(done());
    let (parent, _) = scene.run(Prompt::text("delegate")).await;
    let child: ThreadId = spawn_result(&requests(&scene)[1])["thread_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    reports(&scene, parent).await;
    // The child's work, committed on its branch as its prompt asks.
    let copy = scene.copy(child).await;
    fs::write(copy.join("a.txt"), "from the child\n").unwrap();
    if uses_git {
        git(&copy, &["commit", "-qam", "child work"]);
    }

    scene.server.reply(tool_call(
        "merge_checkout",
        &json!({ "thread": format!("trama://thread/{child}") }),
    ));
    scene.server.reply(done());
    let handle = scene
        .env
        .runtime
        .prompt_thread(parent, Prompt::text("bring it back"))
        .await
        .unwrap()
        .started()
        .unwrap();
    finish(handle).await;

    let merged = last_result(&requests(&scene).pop().unwrap());
    assert_eq!(merged["is_error"], false, "{merged}");
    assert!(
        merged["content"]
            .as_str()
            .unwrap()
            .starts_with("Merge of the isolated checkout:"),
        "{merged}"
    );
    let destination = if isolated_parent {
        scene.copy(parent).await
    } else {
        scene.project()
    };
    assert_eq!(
        fs::read_to_string(destination.join("a.txt")).unwrap(),
        "from the child\n"
    );
    if isolated_parent {
        assert_eq!(
            fs::read_to_string(scene.project().join("a.txt")).unwrap(),
            "um\n"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn merge_checkout_refuses_a_thread_that_is_not_its_subthread() {
    let scene = scene(json!({}), answer("Pronto.")).await;
    scene.server.reply(done());
    let (other, _) = scene.run(Prompt::text("other")).await;
    scene.server.reply(tool_call(
        "merge_checkout",
        &json!({ "thread": other.to_string() }),
    ));
    scene.server.reply(done());

    scene.run(Prompt::text("merge another thread")).await;

    let block = last_result(&requests(&scene).pop().unwrap());
    assert_eq!(block["is_error"], true);
    assert!(
        block["content"]
            .as_str()
            .unwrap()
            .contains("is not a subthread this thread started"),
        "{block}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_spawn_with_a_profile_the_runtime_lacks_creates_no_child() {
    let scene = scene(json!({}), answer("Pronto.")).await;
    let parent_spawn = scene.env.runtime.clone();
    scene.server.reply(done());
    let (parent, _) = scene.run(Prompt::text("start")).await;

    let refused = parent_spawn
        .spawn_subagent(parent, SpawnRequest::new("look").with_profile("nobody"))
        .await
        .unwrap_err();

    assert!(refused.to_string().contains("`nobody`"), "{refused}");
    assert!(
        rows(&scene)
            .await
            .iter()
            .all(|row| row.parent != Some(parent))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_child_stopped_before_it_returned_reports_cancelled_to_its_parent() {
    let scene = Scene::new(json!({})).await;
    repository(&scene.project());
    let gate = scene.env.home().join("gate");
    let waiting = tool_call(
        "terminal",
        &json!({
            "command": format!("while [ ! -e '{}' ]; do sleep 0.05; done; echo ok", gate.display())
        }),
    );
    scene.server.side(
        |request| is_title_request(request) || is_child(request) || has_report(request),
        waiting,
    );
    scene
        .server
        .reply(spawn(&json!({ "prompt": "Wait.", "title": "Wait" })));
    scene.server.reply(done());
    let (parent, _) = scene.run(Prompt::text("delegate")).await;
    let child: ThreadId = spawn_result(&requests(&scene)[1])["thread_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();

    let turn = wait_until("the child's turn", async || {
        scene.env.runtime.take_woken_turn(child)
    })
    .await;
    turn.cancel();
    finish(turn).await;
    // The turn the report opens in the parent runs the same waiting command, then ends.
    scene.server.reply(done());
    fs::write(&gate, "").unwrap();

    assert_eq!(
        reports(&scene, parent).await,
        [format!(
            "<subagent-completion from=\"{child}\" status=\"cancelled\">\n{STOPPED_BY_USER}\n\
             </subagent-completion>"
        )]
    );
}

#[test]
fn the_transcript_names_a_report_by_its_status_and_leaves_other_text_alone() {
    let report = |status: &str| {
        format!(
            "<subagent-completion from=\"x\" status=\"{status}\">\nDone.\n</subagent-completion>"
        )
    };
    assert_eq!(
        subagent_update(&report("completed")),
        Some("Subthread completed")
    );
    assert_eq!(subagent_update(&report("failed")), Some("Subthread failed"));
    assert_eq!(
        subagent_update(&report("cancelled")),
        Some("Subthread stopped")
    );
    assert_eq!(subagent_update(&report("other")), None);
    assert_eq!(
        subagent_update("<subagent-completion status=\"completed\">"),
        None
    );
    assert_eq!(subagent_update("Subthread completed"), None);
}
