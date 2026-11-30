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
async fn gated(settings: Value) -> (Scene, Arc<Notify>) {
    let gate = Arc::new(Notify::new());
    let mut blocked = answer(CHILD_ANSWER);
    blocked.body.insert(0, Piece::Wait(Arc::clone(&gate)));
    let scene = scene(settings, blocked.clone()).await;
    scene.server.side(side, blocked);
    (scene, gate)
}

/// The requests of the side queue: the titles, the children's and those of a turn a report
/// opened, wherever the report sits in the request.
fn side(request: &Recorded) -> bool {
    is_title_request(request)
        || is_child(request)
        || has_report(request)
        || String::from_utf8_lossy(&request.body).contains("<subagent-completion")
}

/// Opens the gate for good and waits for every child to end its work.
async fn open_gate(scene: &Scene, gate: &Notify, runtime: &Runtime, children: &[ThreadId]) {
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
async fn parent(scene: &Scene) -> ThreadId {
    scene.server.reply(done());
    scene.run(Prompt::text("start")).await.0
}

fn task(name: &str) -> SpawnRequest {
    SpawnRequest::new(format!("Task {name}.")).with_title(format!("Run {name}"))
}

async fn spawned(runtime: &Runtime, parent: ThreadId, name: &str) -> Spawned {
    let spawned = runtime.spawn_subagent(parent, task(name)).await.unwrap();
    assert_eq!(spawned.start_failed, None, "{name}");
    spawned
}

/// Waits until the child's first turn opened.
async fn started(runtime: &Runtime, child: ThreadId) {
    wait_until("the child's first turn", async || {
        let transcript = runtime.transcript(child).await.ok()?;
        (!transcript.turns.is_empty()).then_some(())
    })
    .await;
}

/// Whether the child has no turn yet.
async fn waiting(runtime: &Runtime, child: ThreadId) -> bool {
    runtime.transcript(child).await.unwrap().turns.is_empty()
}

/// The children's names in the order their first request reached the provider.
fn start_order(scene: &Scene, names: &[&str]) -> Vec<String> {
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
async fn reports(runtime: &Runtime, parent: ThreadId) -> usize {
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

    assert!(!a1.queued);
    assert!(
        a2.queued,
        "the parent already runs as many as the limit lets it"
    );
    assert!(!b1.queued, "the limit counts the children of each parent");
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

    let mine = spawned(app, first, "app").await;
    started(app, mine.thread).await;
    let theirs = spawned(&run, second, "run").await;

    assert!(!mine.queued);
    assert!(
        theirs.queued,
        "the other runtime's child takes the only slot of the instance"
    );
    assert!(waiting(&run, theirs.thread).await);

    scene.server.side(side, answer(CHILD_ANSWER));
    wait_until("the other runtime admitting its child", async || {
        gate.notify_waiters();
        let transcript = run.transcript(theirs.thread).await.ok()?;
        transcript
            .turns
            .last()
            .is_some_and(|record| record.turn.state.is_final())
            .then_some(())
    })
    .await;
    open_gate(&scene, &gate, app, &[mine.thread, theirs.thread]).await;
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
    assert!(p2.queued && p3.queued && q1.queued);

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
    assert!(queued.queued);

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
    assert!(queued.queued);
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
