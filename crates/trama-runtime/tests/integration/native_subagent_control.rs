//! The control of the native subagents (#187, L101, L102, L109): cancelling the parent's turn
//! leaves its subagents running; the person's Stop and the parent's `stop_subthread` stop a
//! subagent, whose parent gets the report with `status="cancelled"`; and `send_agent_message`
//! delivers a message to the parent, a child or a thread of the same workspace and wakes it.
//!
//! The children's requests wait on the side queue's gate until the test opens it, so a child
//! that started keeps its turn running while the test stops it.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use serde_json::json;
use trama_core::external::SessionId;
use trama_core::{ContentBlock, Role, ThreadId, TurnState};
use trama_runtime::{AGENT_STOPPED, Progress, Prompt, Runtime, STOPPED_BY_USER};

use crate::common::server::is_title_request;
use crate::common::{finish, wait_until};
use crate::isolation::{Scene, done, tool_call};
use crate::native_subagent_limits::{
    gated, open_gate, parent, side, spawned, start_order, started, waiting,
};
use crate::native_subagents::{
    CHILD_ANSWER, answer, has_report, is_child, offered, requests, rows, scene, spawn,
};

/// The `<subagent-completion>` of a child stopped with `body`.
fn cancelled(child: ThreadId, body: &str) -> String {
    format!(
        "<subagent-completion from=\"{child}\" status=\"cancelled\">\n{body}\n</subagent-completion>"
    )
}

/// The reports the parent's transcript holds, once it has `count` and its turns settled.
async fn reports(runtime: &Runtime, parent: ThreadId, count: usize) -> Vec<String> {
    wait_until("the reports reaching the parent", async || {
        let transcript = runtime.transcript(parent).await.ok()?;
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
        (settled && found.len() >= count).then_some(found)
    })
    .await
}

/// The result the thread's transcript holds for the last call `toolu_1`, and whether it failed.
async fn tool_result(runtime: &Runtime, thread: ThreadId) -> (String, bool) {
    let transcript = runtime.transcript(thread).await.unwrap();
    transcript
        .turns
        .iter()
        .flat_map(|record| &record.messages)
        .flat_map(|message| &message.content)
        .filter_map(|block| match block {
            ContentBlock::ToolResult {
                tool_use_id,
                content,
                is_error,
            } if tool_use_id == "toolu_1" => Some((content.clone(), *is_error)),
            _ => None,
        })
        .next_back()
        .expect("the call has a result")
}

/// Whether the thread's last turn is still under way.
async fn running(runtime: &Runtime, thread: ThreadId) -> bool {
    let transcript = runtime.transcript(thread).await.unwrap();
    transcript
        .turns
        .last()
        .is_some_and(|record| !record.turn.state.is_final())
}

/// Waits until the thread's last turn ended.
async fn ended(runtime: &Runtime, thread: ThreadId) -> TurnState {
    wait_until("the thread's turn ending", async || {
        let transcript = runtime.transcript(thread).await.ok()?;
        let state = &transcript.turns.last()?.turn.state;
        state.is_final().then(|| state.clone())
    })
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn cancelling_the_parent_turn_leaves_its_native_subagents_running() {
    let (scene, gate) = gated(json!({})).await;
    let runtime = &scene.env.runtime;
    let wait = scene.env.home().join("parent-gate");
    scene
        .server
        .reply(spawn(&json!({ "prompt": "Audit.", "title": "Audit" })));
    scene.server.reply(tool_call(
        "terminal",
        &json!({
            "command": format!("while [ ! -e '{}' ]; do sleep 0.05; done", wait.display())
        }),
    ));
    let checkout = scene.checkout().await;
    let handle = runtime
        .start_thread(checkout, Prompt::text("delegate the audit"))
        .await
        .unwrap();
    let parent = handle.thread();
    let child = wait_until("the child", async || {
        rows(&scene)
            .await
            .into_iter()
            .find(|row| row.parent == Some(parent))
            .map(|row| row.thread.id)
    })
    .await;
    started(runtime, child).await;
    wait_until("the parent waiting in its command", async || {
        (requests(&scene).len() >= 2).then_some(())
    })
    .await;

    handle.cancel();
    let (_, outcome) = finish(handle).await;

    assert_eq!(outcome.turn.state, TurnState::Cancelled);
    assert!(
        running(runtime, child).await,
        "the child goes on with its turn"
    );
    open_gate(&scene, &gate, runtime, &[child]).await;
    assert!(matches!(
        ended(runtime, child).await,
        TurnState::Completed { .. }
    ));
    let reports = reports(runtime, parent, 1).await;
    assert_eq!(
        reports,
        [format!(
            "<subagent-completion from=\"{child}\" status=\"completed\">\n{CHILD_ANSWER}\n\
             </subagent-completion>"
        )]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_persons_stop_reaches_a_running_native_subagent_in_another_runtime() {
    let (scene, gate) = gated(json!({})).await;
    let runtime = &scene.env.runtime;
    let parent = parent(&scene).await;
    let child = spawned(runtime, parent, "a").await.thread;
    started(runtime, child).await;

    let other = scene
        .env
        .other_runtime(&scene.server, |options| options)
        .await;
    assert!(other.stop_subagent(child).await.unwrap());

    assert_eq!(ended(runtime, child).await, TurnState::Cancelled);
    open_gate(&scene, &gate, runtime, &[child]).await;
    assert_eq!(
        reports(runtime, parent, 1).await,
        [cancelled(child, STOPPED_BY_USER)]
    );
    let row = rows(&scene)
        .await
        .into_iter()
        .find(|row| row.thread.id == child)
        .unwrap();
    assert_eq!(row.progress, Progress::Stopped);
    assert!(
        !runtime.stop_subagent(child).await.unwrap(),
        "nothing runs to stop any more"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_persons_stop_takes_a_native_subagent_out_of_another_runtimes_queue() {
    let (scene, gate) = gated(json!({ "subagents": { "max_per_thread": 1 } })).await;
    let runtime = &scene.env.runtime;
    let parent = parent(&scene).await;
    let first = spawned(runtime, parent, "a1").await.thread;
    let queued = spawned(runtime, parent, "a2").await;
    assert!(queued.queued());
    assert!(waiting(runtime, queued.thread).await);

    let other = scene
        .env
        .other_runtime(&scene.server, |options| options)
        .await;
    assert!(other.stop_subagent(queued.thread).await.unwrap());

    assert_eq!(ended(runtime, queued.thread).await, TurnState::Cancelled);
    open_gate(&scene, &gate, runtime, &[first, queued.thread]).await;
    let reports = reports(runtime, parent, 2).await;
    assert!(
        reports.contains(&cancelled(queued.thread, STOPPED_BY_USER)),
        "{reports:?}"
    );
    assert_eq!(
        start_order(&scene, &["a1", "a2"]),
        ["a1"],
        "the stopped child never started"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_persons_stop_cancels_a_waiting_follow_up_without_taking_the_slot() {
    let (scene, gate) = gated(json!({ "subagents": { "max_total": 1 } })).await;
    let runtime = &scene.env.runtime;
    let mother = parent(&scene).await;
    let child = spawned(runtime, mother, "previous").await.thread;
    open_gate(&scene, &gate, runtime, &[child]).await;
    reports(runtime, mother, 1).await;

    let gate = crate::native_subagent_recovery::new_gate(&scene);
    let holder = spawned(runtime, mother, "holder").await.thread;
    started(runtime, holder).await;
    let other = scene
        .env
        .other_runtime(&scene.server, |options| options)
        .await;
    let waiting = "Follow-up that must not run.";
    assert!(matches!(
        other
            .prompt_thread(child, Prompt::text(waiting))
            .await
            .unwrap(),
        trama_runtime::Sent::Queued(_)
    ));
    assert!(runtime.stop_subagent(child).await.unwrap());

    wait_until("the queued follow-up getting cancelled", async || {
        let transcript = runtime.transcript(child).await.ok()?;
        (transcript.turns.get(1)?.turn.state == TurnState::Cancelled).then_some(())
    })
    .await;
    assert!(runtime.queue(child).await.unwrap().is_empty());
    assert!(
        runtime.transcript(holder).await.unwrap().turns[0]
            .turn
            .state
            .is_open()
    );
    open_gate(&scene, &gate, runtime, &[holder]).await;
    let reports = reports(runtime, mother, 3).await;
    assert_eq!(
        reports
            .iter()
            .filter(|report| **report == cancelled(child, STOPPED_BY_USER))
            .count(),
        1
    );
    assert!(
        !scene
            .server
            .side_requests()
            .iter()
            .filter(|request| is_child(request))
            .any(|request| { String::from_utf8_lossy(&request.body).contains(waiting) })
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_parent_agent_stops_its_subthread_with_stop_subthread() {
    let (scene, gate) = gated(json!({})).await;
    let runtime = &scene.env.runtime;
    let parent = parent(&scene).await;
    let child = spawned(runtime, parent, "a").await.thread;
    wait_until("the child reaching the provider", async || {
        scene
            .server
            .side_requests()
            .iter()
            .any(is_child)
            .then_some(())
    })
    .await;
    // The child already has its blocked reply. A cancellation report can reach the provider
    // before the test sees the child's final state, and must get an unblocked reply of its own.
    scene.server.side(side, answer(CHILD_ANSWER));
    scene.server.reply(tool_call(
        "stop_subthread",
        &json!({ "thread": format!("trama://thread/{child}") }),
    ));
    scene.server.reply(done());

    let handle = runtime
        .prompt_thread(parent, Prompt::text("stop the audit"))
        .await
        .unwrap()
        .started()
        .unwrap();
    assert_eq!(ended(runtime, child).await, TurnState::Cancelled);
    open_gate(&scene, &gate, runtime, &[child]).await;
    let (_, outcome) = finish(handle).await;
    assert!(matches!(outcome.turn.state, TurnState::Completed { .. }));

    let (result, failed) = tool_result(runtime, parent).await;
    assert!(!failed, "{result}");
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&result).unwrap(),
        json!({ "thread_id": child.to_string(), "status": "stopped" })
    );
    assert_eq!(
        reports(runtime, parent, 1).await,
        [cancelled(child, AGENT_STOPPED)]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn stop_subthread_reaches_a_grandchild_but_refuses_a_thread_outside_the_family() {
    let (scene, gate) = gated(json!({})).await;
    let runtime = &scene.env.runtime;
    let stranger = parent(&scene).await;
    let parent = parent(&scene).await;
    let child = spawned(runtime, parent, "a").await.thread;
    let grandchild = spawned(runtime, child, "b").await.thread;
    started(runtime, grandchild).await;
    scene.server.reply(tool_call(
        "stop_subthread",
        &json!({ "thread": grandchild }),
    ));
    scene.server.reply(done());

    let refused = runtime
        .prompt_thread(stranger, Prompt::text("stop theirs"))
        .await
        .unwrap()
        .started()
        .unwrap();
    finish(refused).await;

    let (result, failed) = tool_result(runtime, stranger).await;
    assert!(failed);
    assert_eq!(
        result,
        format!("`{grandchild}` is not a subthread of this thread, so it is not stopped here.")
    );
    assert!(running(runtime, grandchild).await);

    scene.server.reply(tool_call(
        "stop_subthread",
        &json!({ "thread": grandchild }),
    ));
    scene.server.reply(done());
    let stopping = runtime
        .prompt_thread(parent, Prompt::text("stop the grandchild"))
        .await
        .unwrap()
        .started()
        .unwrap();
    assert_eq!(ended(runtime, grandchild).await, TurnState::Cancelled);
    open_gate(&scene, &gate, runtime, &[child, grandchild]).await;
    finish(stopping).await;
    let (result, failed) = tool_result(runtime, parent).await;
    assert!(!failed, "{result}");
    assert!(
        reports(runtime, child, 1)
            .await
            .contains(&cancelled(grandchild, AGENT_STOPPED)),
        "the report goes to the grandchild's immediate parent"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn stop_subthread_refuses_a_subagent_of_the_external_agent() {
    let (scene, _gate) = gated(json!({})).await;
    let runtime = &scene.env.runtime;
    let parent = parent(&scene).await;
    let mut db = scene.env.other_connection();
    let version = db.thread(parent).unwrap().mutation_version;
    let external = db
        .child_thread(parent, &SessionId::new("claude-subagent"), version)
        .unwrap()
        .id;
    scene.server.reply(tool_call(
        "stop_subthread",
        &json!({ "thread": external.to_string() }),
    ));
    scene.server.reply(done());

    let handle = runtime
        .prompt_thread(parent, Prompt::text("stop the Claude subagent"))
        .await
        .unwrap()
        .started()
        .unwrap();
    finish(handle).await;

    let (result, failed) = tool_result(runtime, parent).await;
    assert!(failed, "{result}");
    assert_eq!(
        result,
        format!(
            "`{external}` is a subagent run by an external agent, not a subthread, so \
             stop_subthread cannot stop it; the person can stop it with Stop Subagent."
        ),
        "only native descendants stop with the tool (L124)"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_fork_has_no_parent_to_message() {
    let scene = scene(json!({}), answer(CHILD_ANSWER)).await;
    let runtime = &scene.env.runtime;
    let origin = parent(&scene).await;
    let fork = runtime.fork_thread(origin, None).await.unwrap().id;
    let before = runtime.transcript(origin).await.unwrap().turns.len();

    let (result, failed) = sending(
        &scene,
        fork,
        &json!({ "recipient": "parent", "message": "Hello." }),
        0,
    )
    .await;

    assert!(failed, "{result}");
    assert_eq!(result, "this thread has no parent to message");
    assert_eq!(
        runtime.transcript(origin).await.unwrap().turns.len(),
        before,
        "the fork's origin is not its parent (L109)"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn stop_subthread_comes_with_the_spawn_tools_and_send_agent_message_with_every_turn() {
    for (delegation, stops) in [("automatic", true), ("never", false)] {
        let (scene, _gate) = gated(json!({ "subagents": { "delegation": delegation } })).await;
        scene.server.reply(done());

        scene.run(Prompt::text("start")).await;

        let request = &requests(&scene)[0];
        assert_eq!(
            offered(request, "stop_subthread").is_some(),
            stops,
            "{delegation}"
        );
        let send = offered(request, "send_agent_message").expect("always offered");
        assert!(
            send["description"]
                .as_str()
                .unwrap()
                .starts_with("Delivers new information to another agent conversation."),
            "{send}"
        );
    }
}

/// The `<agent-message>` the thread `sender`, named `from`, sends.
fn message(from: &str, sender: ThreadId, body: &str) -> String {
    format!("<agent-message from=\"{from}\" sender_id=\"{sender}\">\n{body}\n</agent-message>")
}

/// The title of the thread, once the titles of the runtime settled.
async fn title(scene: &Scene, thread: ThreadId) -> String {
    scene.env.runtime.wait_titles().await;
    rows(scene)
        .await
        .into_iter()
        .find(|row| row.thread.id == thread)
        .and_then(|row| row.thread.title)
        .unwrap_or_else(|| thread.to_string())
}

/// The texts the person's side of the thread holds that start with `<agent-message`, once its
/// turns settled with `count` of them.
async fn messages(runtime: &Runtime, thread: ThreadId, count: usize) -> Vec<String> {
    wait_until("the message reaching the thread", async || {
        let transcript = runtime.transcript(thread).await.ok()?;
        let found: Vec<String> = transcript
            .turns
            .iter()
            .flat_map(|record| &record.messages)
            .filter(|message| message.role == Role::User)
            .flat_map(|message| &message.content)
            .filter_map(|block| match block {
                ContentBlock::Text { text } if text.starts_with("<agent-message") => {
                    Some(text.clone())
                }
                _ => None,
            })
            .collect();
        let settled = transcript
            .turns
            .iter()
            .all(|record| record.turn.state.is_final());
        (settled && found.len() >= count).then_some(found)
    })
    .await
}

/// Runs a turn of the thread whose agent sends `input` with `send_agent_message`, and gives back
/// what the call returned and whether it failed.
/// The recipient's turns that the message opens take `woken` more replies.
async fn sending(
    scene: &Scene,
    thread: ThreadId,
    input: &serde_json::Value,
    woken: usize,
) -> (String, bool) {
    let runtime = &scene.env.runtime;
    scene.server.reply(tool_call("send_agent_message", input));
    for _ in 0..=woken {
        scene.server.reply(done());
    }
    let handle = runtime
        .prompt_thread(thread, Prompt::text("send it"))
        .await
        .unwrap()
        .started()
        .unwrap();
    finish(handle).await;
    tool_result(runtime, thread).await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_wakes_a_thread_of_the_workspace_named_by_its_link() {
    let scene = scene(json!({}), answer(CHILD_ANSWER)).await;
    let runtime = &scene.env.runtime;
    let recipient = parent(&scene).await;
    let sender = parent(&scene).await;
    let from = title(&scene, sender).await;

    let (result, failed) = sending(
        &scene,
        sender,
        &json!({ "recipient": format!("trama://thread/{recipient}"), "message": "Rebase onto main." }),
        1,
    )
    .await;

    assert!(!failed, "{result}");
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&result).unwrap(),
        json!({ "thread_id": recipient.to_string(), "status": "delivered" })
    );
    assert_eq!(
        messages(runtime, recipient, 1).await,
        [message(&from, sender, "Rebase onto main.")]
    );
    let transcript = runtime.transcript(recipient).await.unwrap();
    assert_eq!(transcript.turns.len(), 2, "the message opened a turn");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_local_sender_can_follow_the_turn_woken_in_a_peer_thread() {
    use std::sync::Arc;
    use tokio::sync::Notify;

    let scene = scene(json!({}), answer(CHILD_ANSWER)).await;
    let runtime = &scene.env.runtime;
    let recipient = parent(&scene).await;
    let sender = parent(&scene).await;
    let gate = Arc::new(Notify::new());
    let mut blocked = done();
    blocked
        .body
        .insert(0, crate::common::server::Piece::Wait(Arc::clone(&gate)));
    scene.server.side(
        |request| {
            is_title_request(request)
                || String::from_utf8_lossy(&request.body).contains("<agent-message")
        },
        blocked,
    );

    let (result, failed) = sending(
        &scene,
        sender,
        &json!({ "recipient": recipient.to_string(), "message": "Peer message to follow" }),
        0,
    )
    .await;
    assert!(!failed, "{result}");
    let mut turns = runtime.take_native_turns();
    assert_eq!(turns.len(), 1);
    let handle = turns.pop().unwrap();
    assert_eq!(handle.thread(), recipient);
    wait_until("the peer finishing its turn", async || {
        gate.notify_waiters();
        (!running(runtime, recipient).await).then_some(())
    })
    .await;
    finish(handle).await;
    runtime.wait_subagents().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_to_itself_to_another_workspace_or_to_a_missing_parent_is_refused() {
    let scene = scene(json!({}), answer(CHILD_ANSWER)).await;
    let runtime = &scene.env.runtime;
    let sender = parent(&scene).await;
    let elsewhere = scene.env.home().join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    let workspace = runtime
        .open_workspace(&elsewhere)
        .await
        .unwrap()
        .opened
        .workspace
        .id;
    let outside = runtime.create_thread(workspace).await.unwrap().id;

    for (recipient, refusal) in [
        (
            sender.to_string(),
            "a thread cannot send a message to itself".to_owned(),
        ),
        (
            outside.to_string(),
            format!(
                "`{outside}` is in another workspace; messages go only to threads of this \
                 workspace."
            ),
        ),
        (
            "parent".to_owned(),
            "this thread has no parent to message".to_owned(),
        ),
    ] {
        let (result, failed) = sending(
            &scene,
            sender,
            &json!({ "recipient": recipient, "message": "Hello." }),
            0,
        )
        .await;
        assert!(failed, "{recipient}: {result}");
        assert_eq!(result, refusal);
    }
    assert!(runtime.transcript(outside).await.unwrap().turns.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_subthread_messages_its_parent_which_wakes() {
    let scene = scene(json!({}), answer(CHILD_ANSWER)).await;
    let runtime = &scene.env.runtime;
    let parent = parent(&scene).await;
    // The child's rounds take the main queue in order: nothing else runs until it asks.
    scene.server.side(
        |request| is_title_request(request) || has_report(request),
        answer(CHILD_ANSWER),
    );
    scene.server.reply(tool_call(
        "send_agent_message",
        &json!({ "recipient": "parent", "message": "Which branch holds the fix?" }),
    ));
    // The child's last round and the turn the message opens in the parent, in either order.
    scene.server.reply(done());
    scene.server.reply(done());

    let child = spawned(runtime, parent, "a").await.thread;

    let delivered = messages(runtime, parent, 1).await;
    assert_eq!(
        delivered,
        [message("Run a", child, "Which branch holds the fix?")]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_parent_gives_its_subthread_follow_up_work_and_hears_back() {
    let scene = scene(json!({}), answer(CHILD_ANSWER)).await;
    let runtime = &scene.env.runtime;
    let parent = parent(&scene).await;
    let from = title(&scene, parent).await;
    let child = spawned(runtime, parent, "a").await.thread;
    reports(runtime, parent, 1).await;

    let (result, failed) = sending(
        &scene,
        parent,
        &json!({ "recipient": child.to_string(), "message": "Now check the timeouts." }),
        0,
    )
    .await;

    assert!(!failed, "{result}");
    assert_eq!(
        messages(runtime, child, 1).await,
        [message(&from, parent, "Now check the timeouts.")]
    );
    let completed = format!(
        "<subagent-completion from=\"{child}\" status=\"completed\">\n{CHILD_ANSWER}\n\
         </subagent-completion>"
    );
    assert_eq!(
        reports(runtime, parent, 2).await,
        [completed.clone(), completed],
        "the follow-up reports back as the first task did"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_parent_can_message_its_child_before_the_first_slot_opens() {
    let (scene, gate) = gated(json!({ "subagents": { "max_per_thread": 1 } })).await;
    let runtime = &scene.env.runtime;
    let parent = parent(&scene).await;
    let first = spawned(runtime, parent, "first").await.thread;
    let queued = spawned(runtime, parent, "queued").await;
    assert!(queued.queued());
    let (result, failed) = sending(
        &scene,
        parent,
        &json!({ "recipient": queued.thread.to_string(), "message": "Include the timeouts." }),
        0,
    )
    .await;
    assert!(!failed, "{result}");
    assert!(waiting(runtime, queued.thread).await);

    open_gate(&scene, &gate, runtime, &[first, queued.thread]).await;
    let transcript = runtime.transcript(queued.thread).await.unwrap();
    let text: Vec<_> = transcript.turns[0]
        .messages
        .iter()
        .filter(|message| message.role == Role::User)
        .flat_map(|message| message.content.iter())
        .filter_map(|block| match block {
            ContentBlock::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(text.first(), Some(&"Task queued."));
    assert!(
        text.iter()
            .any(|text| text.contains("Include the timeouts."))
    );
    assert_eq!(reports(runtime, parent, 2).await.len(), 2);
}
