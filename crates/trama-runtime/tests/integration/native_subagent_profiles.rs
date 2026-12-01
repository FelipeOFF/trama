//! The profiles of the native subagents and the choice of their model (#185, L103, L106, L107):
//! the scout and the reviewer have the terminal and the web without the editing tools, the scout
//! works in the parent's live checkout and does not delegate, the person's profiles come from
//! `subagents.profiles` with the reference's limits, a child's children report to it, the model
//! follows the order of L107, and `list_subagent_models` lists the parent's provider.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::sync::Arc;

use serde_json::{Value, json};
use tokio::sync::Notify;
use trama_core::{Effort, ThreadId};
use trama_runtime::{
    LIST_SUBAGENT_MODELS, Prompt, REQUESTED_MODEL_UNAVAILABLE, RuntimeError, SpawnRequest,
};

use crate::common::anthropic::{listed, listed_thinking, listing};
use crate::common::{Reply, finish, system_text, wait_until};
use crate::isolation::{Scene, done, isolated, tool_call};
use crate::native_subagents::{
    CHILD_ANSWER, answer, last_result, offered, reports, requests, rows, scene, spawn, spawn_result,
};

/// The names of the tools the request offers.
fn names(request: &Value) -> Vec<String> {
    request["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap().to_owned())
        .collect()
}

/// The first request of the child, by the parent's id in its system prompt.
fn child_request(scene: &Scene, parent: ThreadId) -> Value {
    let marker = format!("Its parent thread ID is `{parent}`");
    scene
        .server
        .side_requests()
        .iter()
        .map(crate::common::Recorded::json)
        .find(|body| system_text(body).is_some_and(|text| text.contains(&marker)))
        .expect("the child sent a request")
}

fn reply_to_child(scene: &Scene, first: Reply) {
    scene.server.side(
        |request| {
            crate::native_subagents::is_child(request)
                && !crate::common::server::is_title_request(request)
        },
        answer(CHILD_ANSWER),
    );
    scene
        .server
        .always("POST", "/v1/messages", answer(CHILD_ANSWER));
    scene.server.side_reply(first);
}

/// A parent that spawned one child with the profile and got its report: the scene, the parent,
/// the child and the child's first request.
async fn delegated(settings: Value, profile: &str) -> (Scene, ThreadId, ThreadId, Value) {
    let scene = scene(settings, answer(CHILD_ANSWER)).await;
    scene.server.reply(spawn(
        &json!({ "prompt": "Look around.", "title": "Look around", "profile": profile }),
    ));
    scene.server.reply(done());
    let (parent, _) = scene.run(Prompt::text("delegate")).await;
    let child: ThreadId = spawn_result(&requests(&scene)[1])["thread_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    reports(&scene, parent).await;
    let request = child_request(&scene, parent);
    (scene, parent, child, request)
}

const EDITING: [&str; 4] = [
    "edit_file",
    "apply_patch",
    "trama_settings",
    "merge_checkout",
];
const SPAWNING: [&str; 2] = ["spawn_subthread", LIST_SUBAGENT_MODELS];

#[tokio::test(flavor = "multi_thread")]
async fn the_scout_has_terminal_and_web_without_editing_or_spawning_in_the_parents_checkout() {
    let (scene, parent, child, request) = delegated(json!({}), "scout").await;

    let tools = names(&request);
    for kept in ["terminal", "fetch", "read_file", "grep"] {
        assert!(tools.iter().any(|tool| tool == kept), "{kept}: {tools:?}");
    }
    for left_out in EDITING.iter().chain(&SPAWNING) {
        assert!(
            !tools.iter().any(|tool| tool == left_out),
            "{left_out}: {tools:?}"
        );
    }
    let system = system_text(&request).unwrap();
    assert!(
        system.contains("Your checkout is shared with the parent"),
        "{system}"
    );
    assert!(!system.contains("## Subagents"), "{system}");
    let runtime = &scene.env.runtime;
    assert_eq!(runtime.thread_isolation(child).await.unwrap(), None);
    let threads = rows(&scene).await;
    let checkout = |id: ThreadId| {
        threads
            .iter()
            .find(|row| row.thread.id == id)
            .unwrap()
            .thread
            .checkout_id
    };
    assert_eq!(checkout(child), checkout(parent));
    assert!(
        runtime
            .prompt_thread(child, Prompt::text("Look again."))
            .await
            .is_ok(),
        "a shared child takes prompts without a copy of its own"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_scout_of_an_isolated_parent_works_in_the_parents_copy() {
    let (scene, parent, child, _) = delegated(isolated(), "scout").await;

    let threads = rows(&scene).await;
    let checkout = |id: ThreadId| {
        threads
            .iter()
            .find(|row| row.thread.id == id)
            .unwrap()
            .thread
            .checkout_id
    };
    assert_eq!(checkout(child), checkout(parent));
    assert!(
        scene
            .env
            .runtime
            .thread_isolation(parent)
            .await
            .unwrap()
            .is_some()
    );
    assert_eq!(
        scene.env.runtime.thread_isolation(child).await.unwrap(),
        None
    );

    let error = scene.env.runtime.isolate_thread(child).await.unwrap_err();
    assert!(matches!(error, RuntimeError::IsolationRefused { .. }));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_shared_child_follows_the_parents_remounted_checkout() {
    let (scene, parent, child, _) = delegated(isolated(), "scout").await;
    let runtime = &scene.env.runtime;
    wait_until("the parent's report turn finishing", async || {
        let transcript = runtime.transcript(parent).await.ok()?;
        transcript.turns.last()?.turn.state.is_final().then_some(())
    })
    .await;
    runtime.archive_thread(parent).await.unwrap();
    runtime.unarchive_thread(parent).await.unwrap();

    let copy = runtime.thread_isolation(parent).await.unwrap().unwrap();
    assert!(copy.is_live());
    let threads = rows(&scene).await;
    let checkout = |id| {
        threads
            .iter()
            .find(|row| row.thread.id == id)
            .unwrap()
            .thread
            .checkout_id
    };
    assert_eq!(checkout(child), checkout(parent));
    assert!(
        runtime
            .prompt_thread(child, Prompt::text("Look again."))
            .await
            .is_ok()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_parents_checkout_cannot_move_while_a_shared_child_is_using_it() {
    let (scene, parent) = parent_with(json!({})).await;
    let runtime = &scene.env.runtime;
    let release = Arc::new(Notify::new());
    let mut blocked = answer(CHILD_ANSWER);
    blocked
        .body
        .insert(0, crate::common::server::Piece::Wait(Arc::clone(&release)));
    reply_to_child(&scene, blocked);
    let child = runtime
        .spawn_subagent(parent, SpawnRequest::new("Read").with_profile("scout"))
        .await
        .unwrap();
    assert!(child.start_failed().is_none(), "{child:?}");
    wait_until("the scout using the checkout", async || {
        scene
            .server
            .side_requests()
            .iter()
            .any(crate::native_subagents::is_child)
            .then_some(())
    })
    .await;

    let error = runtime.isolate_thread(parent).await.unwrap_err();
    assert!(matches!(
        error,
        RuntimeError::Db(trama_db::DbError::ThreadRunning { .. })
    ));
    assert!(runtime.thread_isolation(parent).await.unwrap().is_none());
    release.notify_one();
    reports(&scene, parent).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_scout_reads_its_virtual_parents_worktree() {
    let scene = scene(isolated(), answer(CHILD_ANSWER)).await;
    let runtime = &scene.env.runtime;
    let member = fs::canonicalize(scene.project()).unwrap();
    let workspace = runtime
        .create_virtual_workspace("virtual", &[("repo".to_owned(), member.clone())])
        .await
        .unwrap();
    scene.server.reply(done());
    let handle = runtime
        .start_thread(workspace.opened.checkout.id, Prompt::text("start"))
        .await
        .unwrap();
    let parent = handle.thread();
    finish(handle).await;
    runtime.wait_titles().await;
    let copy = scene.copy(parent).await.join("repo");
    fs::write(
        copy.join("only-in-copy.txt"),
        "found only in parent's worktree",
    )
    .unwrap();

    let reading = tool_call("read_file", &json!({ "path": "repo/only-in-copy.txt" }));
    reply_to_child(&scene, reading);
    let child = runtime
        .spawn_subagent(
            parent,
            SpawnRequest::new("read")
                .with_profile("scout")
                .with_title("Read file"),
        )
        .await
        .unwrap();
    assert!(child.start_failed().is_none(), "{child:?}");
    let result = wait_until("the scout's read_file result", async || {
        scene.server.side_requests().iter().find_map(|request| {
            let request = request.json();
            let result = request["messages"]
                .as_array()?
                .iter()
                .filter_map(|message| message["content"].as_array())
                .flatten()
                .find(|block| block["type"] == "tool_result")?;
            result["content"].as_str().map(str::to_owned)
        })
    })
    .await;
    assert!(
        result.contains("found only in parent's worktree"),
        "{result}"
    );
    assert!(!member.join("only-in-copy.txt").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn the_reviewer_has_no_editing_tools_and_can_delegate_from_its_own_copy() {
    let (scene, _, child, request) = delegated(json!({}), "reviewer").await;

    let tools = names(&request);
    assert!(tools.iter().any(|tool| tool == "terminal"), "{tools:?}");
    assert!(tools.iter().any(|tool| tool == "fetch"), "{tools:?}");
    for left_out in EDITING {
        assert!(
            !tools.iter().any(|tool| tool == left_out),
            "{left_out}: {tools:?}"
        );
    }
    for kept in SPAWNING {
        assert!(tools.iter().any(|tool| tool == kept), "{kept}: {tools:?}");
    }
    assert_ne!(scene.copy(child).await, scene.project());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_profile_of_the_person_has_the_workers_tools_its_prompt_and_shows_in_the_catalog() {
    let settings = json!({ "subagents": { "profiles": {
        "auditor": { "description": "Audits the logs.", "prompt": "Read the logs first." },
    } } });
    let (scene, _, child, request) = delegated(settings, "auditor").await;

    let tools = names(&request);
    for kept in ["edit_file", "merge_checkout", "terminal", "spawn_subthread"] {
        assert!(tools.iter().any(|tool| tool == kept), "{kept}: {tools:?}");
    }
    let system = system_text(&request).unwrap();
    assert!(
        system.contains("## Subagent profile\n\nRead the logs first."),
        "{system}"
    );
    assert!(system.contains("## Subagents"), "{system}");
    assert_ne!(scene.copy(child).await, scene.project());
    let parent_request = &requests(&scene)[0];
    let profile = offered(parent_request, "spawn_subthread").unwrap()["input_schema"]["properties"]
        ["profile"]["description"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(
        profile.starts_with("Which kind of subthread to start"),
        "{profile}"
    );
    assert!(
        profile.contains("- `auditor` (isolated): Audits the logs."),
        "{profile}"
    );
    assert!(
        profile.contains("- `scout` (shared): Finds information"),
        "{profile}"
    );
    let listing = offered(parent_request, LIST_SUBAGENT_MODELS).unwrap();
    assert!(
        listing["description"]
            .as_str()
            .unwrap()
            .starts_with("Lists provider-specific models available for subagent inference.")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_child_starts_children_whose_reports_go_to_it_and_not_to_its_parent() {
    let (scene, parent, child, _) = delegated(json!({}), "worker").await;
    let runtime = &scene.env.runtime;

    let grandchild = runtime
        .spawn_subagent(
            child,
            SpawnRequest::new("Leaf task.").with_title("Leaf task"),
        )
        .await
        .unwrap()
        .thread;

    let reported = reports(&scene, child).await;
    assert_eq!(reported.len(), 1, "{reported:?}");
    assert!(
        reported[0].starts_with(&format!("<subagent-completion from=\"{grandchild}\"")),
        "{reported:?}"
    );
    let to_parent = reports(&scene, parent).await;
    assert_eq!(to_parent.len(), 1, "{to_parent:?}");
    assert!(to_parent[0].contains(&format!("from=\"{child}\"")));
    let threads = rows(&scene).await;
    let row = threads
        .iter()
        .find(|row| row.thread.id == grandchild)
        .unwrap();
    assert_eq!(row.parent, Some(child));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_scout_cannot_start_children() {
    let (scene, _, child, _) = delegated(json!({}), "scout").await;

    let refused = scene
        .env
        .runtime
        .spawn_subagent(child, SpawnRequest::new("Leaf task."))
        .await
        .unwrap_err();

    assert!(refused.to_string().contains("scout"), "{refused}");
    assert!(
        rows(&scene)
            .await
            .iter()
            .all(|row| row.parent != Some(child))
    );
}

/// A parent that ran a turn with the scene's settings.
async fn parent_with(settings: Value) -> (Scene, ThreadId) {
    let scene = scene(settings, answer(CHILD_ANSWER)).await;
    scene.server.reply(done());
    let (parent, _) = scene.run(Prompt::text("start")).await;
    (scene, parent)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_profile_that_does_not_hold_refuses_the_spawn_and_the_check_with_why() {
    let many: serde_json::Map<String, Value> = (0..8)
        .map(|n| (format!("p{n}"), json!({ "description": "One more." })))
        .collect();
    let cases = [
        (
            json!({ "auditor": { "prompt": "Audit." } }),
            "custom profile `auditor` needs a `description`",
        ),
        (
            json!({ "auditor": { "description": "Audits.", "thinking": "high" } }),
            "`thinking` requires a `model`",
        ),
        (
            json!({ "auditor": { "description": "Audits.", "name": "two\nlines" } }),
            "single line",
        ),
        (
            json!({ "auditor": { "description": "x".repeat(1_001) } }),
            "at most 1000 UTF-8 bytes",
        ),
        (
            Value::Object(many),
            "at most 10 profiles are allowed, including the three built-ins",
        ),
    ];
    for (profiles, why) in cases {
        let (scene, parent) = parent_with(json!({ "subagents": { "profiles": profiles } })).await;
        let runtime = &scene.env.runtime;

        let refused = runtime
            .spawn_subagent(parent, SpawnRequest::new("Audit."))
            .await
            .unwrap_err();

        assert!(refused.to_string().contains(why), "{why}: {refused}");
        assert!(
            rows(&scene)
                .await
                .iter()
                .all(|row| row.parent != Some(parent))
        );
        let check = runtime.check_settings(None).await.unwrap();
        assert!(
            check
                .problems
                .iter()
                .any(|problem| problem.to_string().contains(why)),
            "{why}: {:?}",
            check.problems
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_profile_id_that_is_not_one_refuses_the_file() {
    let scene =
        Scene::new(json!({ "subagents": { "profiles": { "Auditor": { "description": "x" } } } }))
            .await;

    let check = scene.env.runtime.check_settings(None).await.unwrap();

    assert!(
        check
            .problems
            .iter()
            .any(|problem| problem.to_string().contains("subagents.profiles")),
        "{:?}",
        check.problems
    );
}

#[tokio::test]
async fn workspace_thinking_can_override_an_instance_profiles_model_effort() {
    let scene = Scene::new(json!({ "subagents": { "profiles": {
        "worker": { "overrides": { "anthropic": { "model": "claude-opus-5-5" } } },
    } } }))
    .await;
    let runtime = &scene.env.runtime;
    let file = scene.project().join(".trama/settings.json");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(
        file,
        json!({ "subagents": { "profiles": {
        "worker": { "overrides": { "anthropic": { "thinking": "high" } } },
    } } })
        .to_string(),
    )
    .unwrap();
    let workspace = runtime
        .open_workspace(scene.project())
        .await
        .unwrap()
        .opened
        .workspace
        .id;

    let check = runtime.check_settings(Some(workspace)).await.unwrap();

    assert!(check.problems.is_empty(), "{:?}", check.problems);
}

/// The parent's provider lists two Opus models, with effort levels, and a Haiku without them.
fn models(scene: &Scene) {
    let line = |mut model: Value, line: &str| {
        model["line"] = json!(line);
        model
    };
    scene.server.always(
        "GET",
        "/v1/models",
        listing(vec![
            line(listed("claude-haiku-4-5", 32_000), "haiku"),
            line(
                listed_thinking("claude-opus-5-5", 32_000, &["low", "high"]),
                "opus",
            ),
            line(
                listed_thinking("claude-opus-4-1", 32_000, &["high"]),
                "opus",
            ),
        ]),
    );
}

/// The model of the first turn of the child the request spawns.
async fn spawned_model(
    scene: &Scene,
    parent: ThreadId,
    request: SpawnRequest,
) -> Result<(String, Option<Effort>), String> {
    let runtime = &scene.env.runtime;
    let child = match runtime.spawn_subagent(parent, request).await {
        Ok(spawned) => spawned.thread,
        Err(RuntimeError::SubagentRefused { reason }) => return Err(reason),
        Err(other) => panic!("{other}"),
    };
    let model = wait_until("the child's first turn", async || {
        let transcript = runtime.transcript(child).await.ok()?;
        transcript
            .turns
            .first()
            .map(|record| record.turn.model.clone())
    })
    .await;
    Ok((
        format!("{}/{}", model.provider_id, model.model_id),
        model.effort,
    ))
}

fn requesting(model: &str) -> SpawnRequest {
    let mut request = SpawnRequest::new("Audit.");
    request.model = Some(model.to_owned());
    request
}

#[tokio::test(flavor = "multi_thread")]
async fn the_model_is_the_requested_then_the_override_then_the_profiles_then_the_parents() {
    let (scene, parent) = parent_with(json!({
        "model": "anthropic/claude-opus-5-5",
        "subagents": { "profiles": {
            "auditor": {
                "description": "Audits.",
                "model": "openai/gpt-6",
                "overrides": { "anthropic": { "model": "claude-opus-4-1", "thinking": "high" } },
            },
            "pinned": { "description": "Pinned.", "model": "anthropic/claude-haiku-4-5" },
            "gone": { "description": "Gone.", "model": "anthropic/claude-gone" },
        } },
    }))
    .await;
    models(&scene);

    assert_eq!(
        spawned_model(&scene, parent, requesting("claude-haiku-4-5")).await,
        Ok(("anthropic/claude-haiku-4-5".to_owned(), None))
    );
    assert_eq!(
        spawned_model(
            &scene,
            parent,
            SpawnRequest::new("Audit.").with_profile("auditor")
        )
        .await,
        Ok(("anthropic/claude-opus-4-1".to_owned(), Some(Effort::High)))
    );
    assert_eq!(
        spawned_model(
            &scene,
            parent,
            SpawnRequest::new("Audit.").with_profile("pinned")
        )
        .await,
        Ok(("anthropic/claude-haiku-4-5".to_owned(), None))
    );
    assert_eq!(
        spawned_model(&scene, parent, SpawnRequest::new("Audit.")).await,
        Ok(("anthropic/claude-opus-5-5".to_owned(), None))
    );
    assert_eq!(
        spawned_model(&scene, parent, requesting("claude-opus-5-5[effort=high]")).await,
        Ok(("anthropic/claude-opus-5-5".to_owned(), Some(Effort::High)))
    );
    let mut pinned_and_requested = requesting("anthropic/claude-opus-4-1");
    pinned_and_requested.profile = Some("pinned".to_owned());
    assert_eq!(
        spawned_model(&scene, parent, pinned_and_requested).await,
        Ok(("anthropic/claude-opus-4-1".to_owned(), None))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unavailable_model_or_effort_refuses_the_spawn_before_any_child() {
    let (scene, parent) = parent_with(json!({
        "model": "anthropic/claude-opus-5-5",
        "subagents": { "profiles": {
            "gone": { "description": "Gone.", "model": "anthropic/claude-gone" },
        } },
    }))
    .await;
    models(&scene);

    assert_eq!(
        spawned_model(&scene, parent, requesting("claude-nope")).await,
        Err(REQUESTED_MODEL_UNAVAILABLE.to_owned())
    );
    assert_eq!(
        spawned_model(
            &scene,
            parent,
            SpawnRequest::new("Audit.").with_profile("gone")
        )
        .await,
        Err("subagent model `anthropic/claude-gone` is unavailable".to_owned())
    );
    let effort = spawned_model(&scene, parent, requesting("claude-opus-5-5[effort=max]"))
        .await
        .unwrap_err();
    assert!(effort.contains("`max` is not an effort level"), "{effort}");
    assert!(effort.contains("low, high"), "{effort}");
    let none = spawned_model(&scene, parent, requesting("claude-haiku-4-5[effort=low]"))
        .await
        .unwrap_err();
    assert!(none.contains("no selectable effort levels"), "{none}");
    let unknown = spawned_model(&scene, parent, requesting("claude-opus-5-5[effort=huge]"))
        .await
        .unwrap_err();
    assert!(unknown.contains("is not a model selector"), "{unknown}");
    let other = spawned_model(
        &scene,
        parent,
        SpawnRequest::new("Audit.").with_profile("nobody"),
    )
    .await
    .unwrap_err();
    assert_eq!(
        other,
        "unknown agent profile `nobody`; available profiles: worker, scout, reviewer, gone"
    );
    assert!(
        rows(&scene)
            .await
            .iter()
            .all(|row| row.parent != Some(parent))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_first_child_request_uses_the_effort_from_a_single_catalog_lookup() {
    let (scene, parent) = parent_with(json!({ "model": "anthropic/claude-opus-5-5" })).await;
    let runtime = &scene.env.runtime;
    runtime.wait_titles().await;
    runtime.wait_turn_summaries().await;
    models(&scene);

    let release = Arc::new(Notify::new());
    let mut blocked = answer(CHILD_ANSWER);
    blocked
        .body
        .insert(0, crate::common::server::Piece::Wait(Arc::clone(&release)));
    reply_to_child(&scene, blocked);
    let catalog_requests = || {
        scene
            .server
            .fixed_requests()
            .iter()
            .filter(|request| request.path.starts_with("/v1/models"))
            .count()
    };
    let before = catalog_requests();
    let request = requesting("claude-opus-5-5[effort=high]").with_title("Audit retries");
    let child = runtime.spawn_subagent(parent, request).await.unwrap();
    assert!(child.start_failed().is_none(), "{child:?}");
    let first_request = wait_until("the first child request", async || {
        scene
            .server
            .side_requests()
            .iter()
            .find(|request| crate::native_subagents::is_child(request))
            .map(crate::common::Recorded::json)
    })
    .await;

    let after = catalog_requests();
    release.notify_one();
    assert_eq!(after - before, 1);
    assert_eq!(first_request["output_config"]["effort"], "high");
    reports(&scene, parent).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn without_the_parent_override_the_requested_model_is_ignored() {
    let (scene, parent) = parent_with(json!({
        "model": "anthropic/claude-opus-5-5",
        "subagents": { "allow_parent_model_override": false },
    }))
    .await;
    models(&scene);

    assert_eq!(
        spawned_model(&scene, parent, requesting("claude-haiku-4-5")).await,
        Ok(("anthropic/claude-opus-5-5".to_owned(), None))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn removing_the_parents_model_from_the_catalog_refuses_the_spawn_and_the_list() {
    let (scene, parent) = parent_with(json!({ "model": "anthropic/claude-opus-5-5" })).await;
    scene.server.always(
        "GET",
        "/v1/models",
        listing(vec![listed("claude-haiku-4-5", 32_000)]),
    );
    let runtime = &scene.env.runtime;
    let error = runtime
        .spawn_subagent(parent, SpawnRequest::new("Audit."))
        .await
        .unwrap_err();
    assert!(
        matches!(error, RuntimeError::SubagentRefused { reason } if reason == REQUESTED_MODEL_UNAVAILABLE)
    );
    assert!(runtime.native_subagents(parent).await.unwrap().is_empty());
    let error = runtime.subagent_models(parent).await.unwrap_err();
    assert!(matches!(error, RuntimeError::SubagentRefused { .. }));
}

#[tokio::test(flavor = "multi_thread")]
async fn list_subagent_models_lists_the_current_model_then_its_family_then_the_provider() {
    let scene = scene(
        json!({ "model": "anthropic/claude-opus-5-5" }),
        answer(CHILD_ANSWER),
    )
    .await;
    models(&scene);
    scene
        .server
        .reply(tool_call(LIST_SUBAGENT_MODELS, &json!({})));
    scene.server.reply(done());

    scene.run(Prompt::text("which models?")).await;

    let result = last_result(&requests(&scene).pop().unwrap());
    assert_eq!(result["is_error"], false, "{result}");
    let listed: Value = serde_json::from_str(result["content"].as_str().unwrap()).unwrap();
    assert_eq!(
        listed,
        json!({ "models": [
            { "model": "anthropic/claude-opus-5-5", "name": "Nome de claude-opus-5-5",
              "supported_effort_levels": [
                  { "value": "low", "name": "Low", "is_default": false },
                  { "value": "high", "name": "High", "is_default": false },
              ] },
            { "model": "anthropic/claude-opus-4-1", "name": "Nome de claude-opus-4-1",
              "supported_effort_levels": [
                  { "value": "high", "name": "High", "is_default": false },
              ] },
            { "model": "anthropic/claude-haiku-4-5", "name": "Nome de claude-haiku-4-5",
              "supported_effort_levels": [] },
        ] })
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn without_delegation_list_subagent_models_is_left_out_too() {
    let scene = scene(
        json!({ "subagents": { "delegation": "never" } }),
        answer(CHILD_ANSWER),
    )
    .await;
    scene.server.reply(done());

    scene.run(Prompt::text("start")).await;

    let tools = names(&requests(&scene)[0]);
    for left_out in SPAWNING {
        assert!(
            !tools.iter().any(|tool| tool == left_out),
            "{left_out}: {tools:?}"
        );
    }
}
