//! The concurrency limits of the native subagents (#186, L104): `subagents.max_per_thread` and
//! `subagents.max_total` count the children whose turn runs, the total over the whole instance
//! by the live turns of the database, so the app and each `trama run` share the slots. Over a
//! limit the child waits, queued, and the slots rotate between the parents; with 0 the spawn is
//! refused; and a change of the setting admits the queue at once.
//!
//! Every child request waits on the side queue's gate until the test opens it, so the children
//! that started hold their slots while the test looks at the queue. The turns the reports open go
//! to the side queue too, even with the notice of another parent working in the same checkout
//! after the report.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::sync::Arc;

use serde_json::{Value, json};
use tokio::sync::Notify;
use trama_core::ThreadId;
use trama_runtime::{
    Progress, Prompt, Runtime, RuntimeError, SPAWNING_PAUSED, SpawnRequest, Spawned,
};

use crate::common::server::{Piece, is_title_request};
use crate::common::{Recorded, wait_until};
use crate::isolation::{Scene, done};
use crate::native_subagents::{
    CHILD_ANSWER, answer, has_report, is_child, last_result, requests, rows, scene, spawn,
};

/// A scene with the settings whose child requests wait for the gate.
pub async fn gated(settings: Value) -> (Scene, Arc<Notify>) {
    let gate = Arc::new(Notify::new());
    let mut blocked = answer(CHILD_ANSWER);
    blocked.body.insert(0, Piece::Wait(Arc::clone(&gate)));
    let scene = scene(settings, blocked.clone()).await;
    scene.server.side(side, blocked);
    (scene, gate)
}

/// The requests of the side queue: the titles, the children's and those of a turn a report
/// opened, wherever the report sits in the request.
pub fn side(request: &Recorded) -> bool {
    is_title_request(request)
        || is_child(request)
        || has_report(request)
        || String::from_utf8_lossy(&request.body).contains("<subagent-completion")
}

/// Opens the gate for good and waits for every child to end its work.
pub async fn open_gate(scene: &Scene, gate: &Notify, runtime: &Runtime, children: &[ThreadId]) {
    scene.server.side(side, answer(CHILD_ANSWER));
    wait_until("every child ending its work", async || {
        gate.notify_waiters();
        for child in children {
            let transcript = runtime.transcript(*child).await.ok()?;
            if !transcript.turns.last()?.turn.state.is_final() {
                return None;
            }
        }
        Some(())
    })
    .await;
}

/// A thread that ran a turn, to be a parent.
pub async fn parent(scene: &Scene) -> ThreadId {
    scene.server.reply(done());
    scene.run(Prompt::text("start")).await.0
}

pub fn task(name: &str) -> SpawnRequest {
    SpawnRequest::new(format!("Task {name}.")).with_title(format!("Run {name}"))
}

pub async fn spawned(runtime: &Runtime, parent: ThreadId, name: &str) -> Spawned {
    let spawned = runtime.spawn_subagent(parent, task(name)).await.unwrap();
    assert_eq!(spawned.start_failed(), None, "{name}");
    spawned
}

/// Waits until the child's first turn opened.
pub async fn started(runtime: &Runtime, child: ThreadId) {
    wait_until("the child's first turn", async || {
        let transcript = runtime.transcript(child).await.ok()?;
        (!transcript.turns.is_empty()).then_some(())
    })
    .await;
}

/// Whether the child has no turn yet.
pub async fn waiting(runtime: &Runtime, child: ThreadId) -> bool {
    runtime.transcript(child).await.unwrap().turns.is_empty()
}

/// The children's names in the order their first request reached the provider.
pub fn start_order(scene: &Scene, names: &[&str]) -> Vec<String> {
    let mut order = Vec::new();
    for request in scene.server.side_requests().into_iter().filter(is_child) {
        let body = String::from_utf8_lossy(&request.body).into_owned();
        for name in names {
            if body.contains(&format!("Task {name}.")) && !order.contains(&(*name).to_owned()) {
                order.push((*name).to_owned());
            }
        }
    }
    order
}

/// How many reports the parent's transcript holds.
pub async fn reports(runtime: &Runtime, parent: ThreadId) -> usize {
    let transcript = runtime.transcript(parent).await.unwrap();
    transcript
        .turns
        .iter()
        .flat_map(|record| &record.messages)
        .flat_map(|message| &message.content)
        .filter(|block| {
            matches!(block, trama_core::ContentBlock::Text { text }
                if text.starts_with("<subagent-completion"))
        })
        .count()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_child_over_the_per_thread_limit_waits_queued_until_its_sibling_ends() {
    let (scene, gate) = gated(json!({ "subagents": { "max_per_thread": 1 } })).await;
    let first = parent(&scene).await;
    let second = parent(&scene).await;
    let runtime = &scene.env.runtime;

    let a1 = spawned(runtime, first, "a1").await;
    let a2 = spawned(runtime, first, "a2").await;
    let b1 = spawned(runtime, second, "b1").await;

    assert!(!a1.queued());
    assert!(
        a2.queued(),
        "the parent already runs as many as the limit lets it"
    );
    assert!(!b1.queued(), "the limit counts the children of each parent");
    started(runtime, b1.thread).await;
    assert!(waiting(runtime, a2.thread).await);
    let listed = rows(&scene).await;
    let row = listed
        .iter()
        .find(|row| row.thread.id == a2.thread)
        .unwrap();
    assert_eq!(row.progress, Progress::Queued);

    open_gate(&scene, &gate, runtime, &[a1.thread, a2.thread, b1.thread]).await;
    wait_until("both reports reaching the first parent", async || {
        (reports(runtime, first).await == 2).then_some(())
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_spawn_tool_says_the_child_is_queued() {
    let (scene, gate) = gated(json!({ "subagents": { "max_per_thread": 1 } })).await;
    scene
        .server
        .reply(spawn(&json!({ "prompt": "Task t1.", "title": "Run t1" })));
    scene
        .server
        .reply(spawn(&json!({ "prompt": "Task t2.", "title": "Run t2" })));
    scene.server.reply(done());

    let (parent, _) = scene.run(Prompt::text("delegate twice")).await;

    let sent = requests(&scene);
    let first: Value =
        serde_json::from_str(last_result(&sent[1])["content"].as_str().unwrap()).unwrap();
    let second: Value =
        serde_json::from_str(last_result(&sent[2])["content"].as_str().unwrap()).unwrap();
    assert_eq!(first["status"], "started");
    assert_eq!(second["status"], "queued");
    let children: Vec<ThreadId> = [&first, &second]
        .iter()
        .map(|result| result["thread_id"].as_str().unwrap().parse().unwrap())
        .collect();
    open_gate(&scene, &gate, &scene.env.runtime, &children).await;
    wait_until("both reports reaching the parent", async || {
        (reports(&scene.env.runtime, parent).await == 2).then_some(())
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_total_counts_the_running_children_of_every_runtime_of_the_instance() {
    let (scene, gate) = gated(json!({ "subagents": { "max_total": 1 } })).await;
    let first = parent(&scene).await;
    let second = parent(&scene).await;
    let app = &scene.env.runtime;
    let run = scene
        .env
        .other_runtime(&scene.server, |options| options)
        .await;

    let (mine, theirs) = tokio::join!(spawned(app, first, "app"), spawned(&run, second, "run"));

    assert_ne!(
        mine.queued(),
        theirs.queued(),
        "only one runtime can take the last slot"
    );
    let queued = if mine.queued() {
        mine.thread
    } else {
        theirs.thread
    };
    assert!(waiting(app, queued).await);
    open_gate(&scene, &gate, app, &[mine.thread, theirs.thread]).await;
}

/// The texts of the prompts in the thread's turns, turn by turn, without the runtime's notices.
async fn prompts(runtime: &Runtime, thread: ThreadId) -> Vec<Vec<String>> {
    let transcript = runtime.transcript(thread).await.unwrap();
    transcript
        .turns
        .iter()
        .map(|record| {
            record
                .messages
                .iter()
                .filter(|message| message.role == trama_core::Role::User)
                .flat_map(|message| &message.content)
                .filter_map(|block| match block {
                    // The notices the runtime adds for the agent start with a tag.
                    trama_core::ContentBlock::Text { text } if !text.starts_with('<') => {
                        Some(text.clone())
                    }
                    _ => None,
                })
                .collect()
        })
        .collect()
}

/// The progress of the thread's row in the sidebar.
async fn progress(scene: &Scene, thread: ThreadId) -> Progress {
    rows(scene)
        .await
        .into_iter()
        .find(|row| row.thread.id == thread)
        .unwrap()
        .progress
}

#[tokio::test(flavor = "multi_thread")]
async fn prompts_edits_and_send_now_wait_queued_for_the_first_task_and_for_a_slot() {
    let (scene, gate) = gated(json!({ "subagents": { "max_total": 1 } })).await;
    let first = parent(&scene).await;
    let second = parent(&scene).await;
    let app = &scene.env.runtime;
    let run = scene
        .env
        .other_runtime(&scene.server, |options| options)
        .await;
    let a = spawned(app, first, "interactive-a").await;
    let b = spawned(app, second, "interactive-b").await;
    assert!(b.queued());

    let prompted = run
        .prompt_thread(b.thread, Prompt::text("Wait for the task."))
        .await
        .unwrap();
    assert!(prompted.queued().is_some(), "the first task waits (L122)");
    let sent_now = run
        .send_now(b.thread, Prompt::text("Now, after the task."))
        .await
        .unwrap();
    assert!(
        sent_now.queued().is_some(),
        "Send now waits for the first task too"
    );
    assert!(waiting(app, b.thread).await);
    assert_eq!(progress(&scene, b.thread).await, Progress::Queued);

    wait_until("A reaches the provider", async || {
        (!start_order(&scene, &["interactive-a"]).is_empty()).then_some(())
    })
    .await;
    let b_gate = Arc::new(Notify::new());
    let mut blocked = answer(CHILD_ANSWER);
    blocked.body.insert(0, Piece::Wait(Arc::clone(&b_gate)));
    scene.server.side(side, blocked);
    wait_until("A ends and B takes its slot", async || {
        gate.notify_waiters();
        let transcript = app.transcript(b.thread).await.ok()?;
        (!transcript.turns.is_empty()).then_some(())
    })
    .await;

    let sent = run
        .prompt_thread(a.thread, Prompt::text("Task follow-up."))
        .await
        .unwrap();
    assert!(sent.queued().is_some());
    let turns = app.transcript(a.thread).await.unwrap().turns;
    assert_eq!(turns.len(), 1);
    assert!(turns[0].turn.state.is_final());
    let edit = run
        .edit_message(
            a.thread,
            turns[0].messages[0].id,
            Prompt::text("Edited task."),
        )
        .await
        .unwrap();
    assert!(edit.queued().is_some(), "the edit waits for a slot (L122)");
    let send_now = run
        .send_now(a.thread, Prompt::text("Task right now."))
        .await
        .unwrap();
    assert!(send_now.queued().is_some(), "Send now waits for a slot");
    assert!(
        waiting(app, a.thread).await,
        "the edit took the old turn away"
    );
    assert_eq!(progress(&scene, a.thread).await, Progress::Queued);

    scene.server.side(side, answer(CHILD_ANSWER));
    wait_until("A and B run what waited", async || {
        b_gate.notify_waiters();
        let a_turns = app.transcript(a.thread).await.ok()?.turns;
        let b_turns = app.transcript(b.thread).await.ok()?.turns;
        let ended = |turns: &[trama_db::TurnRecord], count: usize| {
            turns.len() == count && turns.iter().all(|record| record.turn.state.is_final())
        };
        (ended(&a_turns, 1) && ended(&b_turns, 1)).then_some(())
    })
    .await;
    assert_eq!(
        prompts(app, a.thread).await,
        [["Task follow-up.", "Edited task.", "Task right now."]]
    );
    assert_eq!(
        prompts(app, b.thread).await,
        [[
            "Task interactive-b.",
            "Wait for the task.",
            "Now, after the task."
        ]],
        "the prompts that waited for the first task follow it"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn turning_the_limit_to_zero_during_preparation_keeps_the_same_prompt_queued() {
    let (scene, gate) = gated(json!({})).await;
    let parent = parent(&scene).await;
    let runtime = &scene.env.runtime;
    let scratch = tempfile::tempdir().unwrap();
    let hook = scratch.path().join("hold.sh");
    let called = scratch.path().join("called");
    let release = scratch.path().join("release");
    fs::write(
        &hook,
        format!(
            "cat >/dev/null\nprintf 'called\\n' >> '{}'\nwhile [ ! -f '{}' ]; do sleep 0.1; done\n",
            called.display(),
            release.display(),
        ),
    )
    .unwrap();
    let write_limit = |max| {
        fs::write(
            runtime.instance().settings(),
            json!({
                "subagents": { "max_total": max },
                "hooks": { "UserPromptSubmit": [{ "hooks": [{
                    "type": "command", "command": crate::common::xprotect::bash(&hook)
                }] }] }
            })
            .to_string(),
        )
        .unwrap();
    };
    write_limit(1);
    let driving = runtime.clone();
    let spawning = tokio::spawn(async move { spawned(&driving, parent, "paused").await });
    wait_until("the prompt hook to report that it entered", async || {
        called.is_file().then_some(())
    })
    .await;
    write_limit(0);
    fs::write(release, "").unwrap();
    let child = spawning.await.unwrap();
    assert!(child.queued());
    assert!(waiting(runtime, child.thread).await);

    write_limit(1);
    started(runtime, child.thread).await;
    assert_eq!(fs::read_to_string(called).unwrap(), "called\n");
    open_gate(&scene, &gate, runtime, &[child.thread]).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_slots_rotate_between_the_parents() {
    let (scene, gate) = gated(json!({ "subagents": { "max_total": 1 } })).await;
    let first = parent(&scene).await;
    let second = parent(&scene).await;
    let runtime = &scene.env.runtime;

    let p1 = spawned(runtime, first, "p1").await;
    started(runtime, p1.thread).await;
    let p2 = spawned(runtime, first, "p2").await;
    let p3 = spawned(runtime, first, "p3").await;
    let q1 = spawned(runtime, second, "q1").await;
    assert!(p2.queued() && p3.queued() && q1.queued());

    open_gate(
        &scene,
        &gate,
        runtime,
        &[p1.thread, p2.thread, p3.thread, q1.thread],
    )
    .await;

    assert_eq!(
        start_order(&scene, &["p1", "p2", "p3", "q1"]),
        ["p1", "p2", "q1", "p3"],
        "after a child of the first parent, the second parent's turn comes"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn zero_pauses_the_spawn_before_any_child() {
    for key in ["max_per_thread", "max_total"] {
        let (scene, _gate) = gated(json!({ "subagents": { key: 0 } })).await;
        let parent = parent(&scene).await;

        let refused = scene.env.runtime.spawn_subagent(parent, task("x")).await;

        match refused {
            Err(RuntimeError::SubagentRefused { reason }) => {
                assert_eq!(reason, SPAWNING_PAUSED, "{key}");
            }
            other => panic!("{key}: {other:?}"),
        }
        assert!(
            rows(&scene).await.iter().all(|row| row.parent.is_none()),
            "{key}: no child is made"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_model_hears_that_spawning_is_paused() {
    let (scene, _gate) = gated(json!({ "subagents": { "max_total": 0 } })).await;
    scene
        .server
        .reply(spawn(&json!({ "prompt": "Task t1.", "title": "Run t1" })));
    scene.server.reply(done());

    scene.run(Prompt::text("delegate")).await;

    let result = last_result(&requests(&scene)[1]);
    assert_eq!(result["is_error"], true);
    assert!(
        result["content"]
            .as_str()
            .unwrap()
            .contains(SPAWNING_PAUSED),
        "{result}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn raising_the_limit_admits_the_queue_at_once() {
    let (scene, gate) = gated(json!({ "subagents": { "max_total": 1 } })).await;
    let first = parent(&scene).await;
    let runtime = &scene.env.runtime;
    let running = spawned(runtime, first, "r1").await;
    started(runtime, running.thread).await;
    let queued = spawned(runtime, first, "r2").await;
    assert!(queued.queued());

    fs::write(
        runtime.instance().settings(),
        serde_json::to_vec(&json!({ "subagents": { "max_total": 2 } })).unwrap(),
    )
    .unwrap();

    started(runtime, queued.thread).await;
    let transcript = runtime.transcript(running.thread).await.unwrap();
    assert!(
        transcript.turns[0].turn.state.is_open(),
        "the new slot, not the end of the first child, admitted the second"
    );
    open_gate(&scene, &gate, runtime, &[running.thread, queued.thread]).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_queued_child_that_cannot_start_fails_and_tells_its_parent_why() {
    let (scene, gate) = gated(json!({ "subagents": { "max_total": 1 } })).await;
    let first = parent(&scene).await;
    let runtime = &scene.env.runtime;
    let running = spawned(runtime, first, "f1").await;
    started(runtime, running.thread).await;
    let queued = spawned(runtime, first, "f2").await;
    assert!(queued.queued());
    let copy = scene.copy(queued.thread).await;
    fs::remove_dir_all(&copy).unwrap();

    open_gate(&scene, &gate, runtime, &[running.thread, queued.thread]).await;

    let transcript = runtime.transcript(queued.thread).await.unwrap();
    assert!(
        matches!(
            transcript.turns[0].turn.state,
            trama_core::TurnState::Failed { .. }
        ),
        "{:?}",
        transcript.turns[0].turn.state
    );
    let failed = format!(
        "<subagent-completion from=\"{}\" status=\"failed\">",
        queued.thread
    );
    wait_until("the failure reaching the parent", async || {
        let transcript = runtime.transcript(first).await.ok()?;
        transcript
            .turns
            .iter()
            .flat_map(|record| &record.messages)
            .flat_map(|message| &message.content)
            .any(|block| {
                matches!(block, trama_core::ContentBlock::Text { text } if text.starts_with(&failed))
            })
            .then_some(())
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn waiting_for_subagents_ends_when_the_last_queued_child_cannot_wake_its_parent() {
    let (scene, gate) = gated(json!({ "subagents": { "max_total": 1 } })).await;
    let first = parent(&scene).await;
    let second = parent(&scene).await;
    let app = &scene.env.runtime;
    let run = scene
        .env
        .other_runtime(&scene.server, |options| options)
        .await;
    let running = spawned(app, first, "holds-slot").await;
    let queued = spawned(&run, second, "cannot-start").await;
    assert!(queued.queued());
    run.archive_thread(second).await.unwrap();
    fs::remove_dir_all(scene.copy(queued.thread).await).unwrap();

    let wait = tokio::spawn(async move { run.wait_subagents().await });
    open_gate(&scene, &gate, app, &[running.thread, queued.thread]).await;
    tokio::time::timeout(crate::common::PATIENCE, wait)
        .await
        .expect("the local run finished waiting")
        .unwrap();
    let entries = app.queue(second).await.unwrap();
    assert_eq!(entries.len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_nested_report_cannot_wake_its_parent_while_new_work_is_paused() {
    let (scene, first_gate) = gated(json!({ "subagents": { "max_total": 1 } })).await;
    let root = parent(&scene).await;
    let runtime = &scene.env.runtime;
    let child = spawned(runtime, root, "middle").await;
    let grandchild = spawned(runtime, child.thread, "nested").await;
    assert!(grandchild.queued());
    wait_until("the first child reaching its provider", async || {
        (!start_order(&scene, &["middle"]).is_empty()).then_some(())
    })
    .await;

    let second_gate = Arc::new(Notify::new());
    let mut blocked = answer(CHILD_ANSWER);
    blocked
        .body
        .insert(0, Piece::Wait(Arc::clone(&second_gate)));
    scene.server.side(side, blocked);
    wait_until("the grandchild taking the freed slot", async || {
        first_gate.notify_waiters();
        (!start_order(&scene, &["nested"]).is_empty()).then_some(())
    })
    .await;
    let write_limit = |max| {
        fs::write(
            runtime.instance().settings(),
            json!({
                "subagents": { "max_total": max },
            })
            .to_string(),
        )
        .unwrap();
    };
    write_limit(0);
    open_gate(&scene, &second_gate, runtime, &[grandchild.thread]).await;
    wait_until(
        "the grandchild's report being queued for its parent",
        async || (!runtime.queue(child.thread).await.ok()?.is_empty()).then_some(()),
    )
    .await;
    assert_eq!(
        runtime.transcript(child.thread).await.unwrap().turns.len(),
        1
    );

    write_limit(1);
    wait_until(
        "the parent taking a slot and receiving just one report",
        async || (reports(runtime, child.thread).await == 1).then_some(()),
    )
    .await;
}
