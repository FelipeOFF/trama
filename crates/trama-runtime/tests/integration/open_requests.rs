//! The requests that wait for the person, open through the instance (#138): with the runtime
//! keeping them open, any view answers a permission request or a question of the agent, even
//! after the turn's reader dropped it, and only the first answer reaches the agent.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use common::agent::{FakeAgent, Script, model_option};
use common::{Env, PATIENCE, TestServer, heard as until};
use serde_json::{Value, json};
use trama_core::{StopReason, ThreadId, TurnState};
use trama_runtime::{
    InstanceEvent, ModelSpec, OpenRequest, PermissionAnswer, PersonRequest, Prompt, ReplyError,
    Runtime, TurnEvent, TurnHandle, WaitingOn,
};

fn turn() -> Script {
    Script::handshake()
        .new_session("sess-1", &[model_option("default")])
        .accept_prompt()
}

fn ask_permission(script: Script, id: Value) -> Script {
    script.request(
        id,
        "session/request_permission",
        json!({
            "sessionId": "sess-1",
            "title": "Run cargo test?",
            "options": [
                {"optionId": "allow-once", "name": "Allow Once", "kind": "allow_once"},
                {"optionId": "reject", "name": "Reject", "kind": "reject_once"},
            ],
        }),
    )
}

async fn env(server: &TestServer, fake: &FakeAgent) -> Env {
    Env::with_agent_and(server, fake, |options| options.with_open_requests(true)).await
}

async fn start(env: &Env) -> TurnHandle {
    let opened = env.runtime.open_workspace(env.project()).await.unwrap();
    env.runtime
        .start_thread(
            opened.opened.checkout.id,
            Prompt::text("Hi").with_model(ModelSpec::new("claude-agent", "default")),
        )
        .await
        .unwrap()
}

/// Reads the turn to its end without keeping any event, as a reader that answers nothing.
async fn ignore(mut handle: TurnHandle) -> TurnState {
    tokio::time::timeout(PATIENCE, async move {
        while handle.next_event().await.is_some() {}
        handle.outcome().await.unwrap().turn.state
    })
    .await
    .expect("the turn did not end in time")
}

async fn waiting_on(runtime: &Runtime, thread: ThreadId) -> Option<WaitingOn> {
    runtime
        .workspace_threads()
        .await
        .unwrap()
        .into_iter()
        .flat_map(|project| project.threads)
        .find(|summary| summary.thread.id == thread)
        .expect("the thread is listed")
        .waiting_on
}

fn permission(request: &OpenRequest) -> &trama_runtime::PermissionPrompt {
    match &request.request {
        PersonRequest::Permission(prompt) => prompt,
        other => panic!("expected a permission request: {other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_permission_request_the_reader_drops_stays_open_until_a_view_answers_it() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([ask_permission(turn(), json!(7))
        .response(json!(7))
        .idle("sess-1", "end_turn")]);
    let env = env(&server, &fake).await;
    let mut events = env.runtime.subscribe();

    let handle = start(&env).await;
    let thread = handle.thread();
    let ending = tokio::spawn(ignore(handle));
    let InstanceEvent::RequestOpened {
        thread: asking,
        request: key,
    } = until(&mut events, |event| {
        matches!(event, InstanceEvent::RequestOpened { .. })
    })
    .await
    else {
        unreachable!()
    };

    assert_eq!(asking, thread);
    let open = env.runtime.open_requests(thread);
    assert_eq!(open.len(), 1);
    assert_eq!(open[0].key, key);
    assert_eq!(permission(&open[0]).request().title, "Run cargo test?");
    assert_eq!(
        waiting_on(&env.runtime, thread).await,
        Some(WaitingOn::Person)
    );
    assert!(!ending.is_finished());

    permission(&open[0])
        .answer(PermissionAnswer::Selected("allow-once".to_owned()))
        .unwrap();
    let closed = until(&mut events, |event| {
        matches!(event, InstanceEvent::RequestClosed { .. })
    })
    .await;
    let state = tokio::time::timeout(PATIENCE, ending)
        .await
        .expect("the answer did not free the turn")
        .unwrap();

    assert_eq!(
        closed,
        InstanceEvent::RequestClosed {
            thread,
            request: key
        }
    );
    assert_eq!(
        state,
        TurnState::Completed {
            stop: StopReason::EndTurn
        }
    );
    assert!(env.runtime.open_requests(thread).is_empty());
    assert_eq!(waiting_on(&env.runtime, thread).await, None);
    assert_eq!(
        fake.answers(&json!(7)),
        [json!({"outcome": {"outcome": "selected", "optionId": "allow-once"}})]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn only_the_first_answer_wins_between_the_reader_and_another_view() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([ask_permission(turn(), json!(7))
        .response(json!(7))
        .idle("sess-1", "end_turn")]);
    let env = env(&server, &fake).await;

    let mut handle = start(&env).await;
    let thread = handle.thread();
    let Some(TurnEvent::Permission(read)) = common::next(&mut handle).await else {
        panic!("expected the permission request");
    };
    let open = env.runtime.open_requests(thread);
    read.answer(PermissionAnswer::Selected("reject".to_owned()))
        .unwrap();
    let late = permission(&open[0]).answer(PermissionAnswer::Selected("allow-once".to_owned()));
    let state = ignore(handle).await;

    assert!(
        matches!(late, Err(ReplyError::NotPending { .. })),
        "{late:?}"
    );
    assert_eq!(
        state,
        TurnState::Completed {
            stop: StopReason::EndTurn
        }
    );
    assert!(env.runtime.open_requests(thread).is_empty());
    assert_eq!(
        fake.answers(&json!(7)),
        [json!({"outcome": {"outcome": "selected", "optionId": "reject"}})]
    );
}

/// Opens a permission request and, once it is open for the views, lets the agent go on with
/// `then`; the request closes with nothing answered.
async fn closes_unanswered(then: impl FnOnce(Script) -> Script) {
    let server = TestServer::start().await;
    let gate = tempfile::tempdir().unwrap();
    let go = gate.path().join("go");
    let fake = FakeAgent::new([then(ask_permission(turn(), json!(7)).wait_for_file(&go))]);
    let env = env(&server, &fake).await;
    let mut events = env.runtime.subscribe();

    let handle = start(&env).await;
    let thread = handle.thread();
    let ending = tokio::spawn(ignore(handle));
    until(&mut events, |event| {
        matches!(event, InstanceEvent::RequestOpened { thread: asking, .. } if *asking == thread)
    })
    .await;
    assert_eq!(env.runtime.open_requests(thread).len(), 1);
    std::fs::write(&go, "").unwrap();
    until(&mut events, |event| {
        matches!(event, InstanceEvent::RequestClosed { thread: closed, .. } if *closed == thread)
    })
    .await;
    let state = tokio::time::timeout(PATIENCE, ending)
        .await
        .expect("the turn did not end in time")
        .unwrap();

    assert_eq!(
        state,
        TurnState::Completed {
            stop: StopReason::EndTurn
        }
    );
    assert!(env.runtime.open_requests(thread).is_empty());
    assert_eq!(waiting_on(&env.runtime, thread).await, None);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_the_agent_withdraws_closes() {
    closes_unanswered(|script| {
        script
            .notify("$/cancel_request", json!({"requestId": 7}))
            .idle("sess-1", "end_turn")
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_still_open_when_the_turn_ends_closes_with_it() {
    closes_unanswered(|script| script.idle("sess-1", "end_turn")).await;
}
