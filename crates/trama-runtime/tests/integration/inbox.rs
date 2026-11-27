//! The local Inbox (#152, L30): which events of the instance channel make a notification, and
//! what it says: an open request, a subagent's child thread, a turn that finished or failed, and
//! the usage limit. A cancelled turn, a fork and a new top-level thread make none.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::time::Duration;

use common::agent::{FakeAgent, Script, model_option};
use common::anthropic::{api_error, message_end, message_start, text_block};
use common::{Env, PATIENCE, Reply, START, TestServer, finish};
use serde_json::json;
use tokio::sync::broadcast;
use trama_core::ThreadId;
use trama_runtime::{
    InboxNotification, InboxSubject, InstanceEvent, ModelSpec, PermissionAnswer, PersonRequest,
    Prompt, Runtime,
};

fn answer(text: &str) -> Reply {
    Reply::sse(message_start("msg_1", 12) + &text_block(0, &[text]) + &message_end("end_turn", 3))
}

/// Reads the channel until an event makes a notification, and returns it.
async fn next_notification(
    runtime: &Runtime,
    events: &mut broadcast::Receiver<InstanceEvent>,
) -> InboxNotification {
    tokio::time::timeout(PATIENCE, async {
        loop {
            let event = events.recv().await.expect("the channel stays open");
            if let Some(notification) = runtime.inbox_notification(&event).await.unwrap() {
                return notification;
            }
        }
    })
    .await
    .expect("no event made a notification in time")
}

/// Every notification the events read so far make, up to the end of the thread's turn.
async fn notifications_until_idle(
    runtime: &Runtime,
    events: &mut broadcast::Receiver<InstanceEvent>,
    thread: ThreadId,
) -> Vec<InboxNotification> {
    tokio::time::timeout(PATIENCE, async {
        let mut made = Vec::new();
        loop {
            let event = events.recv().await.expect("the channel stays open");
            if let Some(notification) = runtime.inbox_notification(&event).await.unwrap() {
                made.push(notification);
            }
            if matches!(event, InstanceEvent::StatusChanged { thread: t, status }
                if t == thread && status != trama_core::ThreadStatus::Running)
            {
                return made;
            }
        }
    })
    .await
    .expect("the turn did not end in time")
}

#[tokio::test(flavor = "multi_thread")]
async fn a_finished_turn_makes_a_notification_with_the_thread_and_the_time() {
    let server = TestServer::start().await;
    server.reply(answer("Done."));
    let env = Env::new(&server).await;
    let mut events = env.runtime.subscribe();

    let handle = env.start("Check the build").await;
    let (thread, turn) = (handle.thread(), handle.turn());
    finish(handle).await;
    env.clock.advance(1_000);

    let made = notifications_until_idle(&env.runtime, &mut events, thread).await;
    assert_eq!(made.len(), 1, "{made:?}");
    assert_eq!(made[0].thread, thread);
    assert_eq!(made[0].at, START);
    assert_eq!(made[0].subject, InboxSubject::TurnFinished { turn });
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_turn_makes_a_notification_with_its_message() {
    let server = TestServer::start().await;
    server.reply(api_error(400, "invalid_request_error", "bad request"));
    let env = Env::new(&server).await;
    let mut events = env.runtime.subscribe();

    let handle = env.start("Break it").await;
    let (thread, turn) = (handle.thread(), handle.turn());
    finish(handle).await;

    let made = notifications_until_idle(&env.runtime, &mut events, thread).await;
    let [notification] = made.as_slice() else {
        panic!("one notification: {made:?}");
    };
    let InboxSubject::TurnFailed {
        turn: failed,
        message,
    } = &notification.subject
    else {
        panic!("a failed turn: {notification:?}");
    };
    assert_eq!(*failed, turn);
    assert!(message.contains("bad request"), "{message}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancelled_turn_makes_no_notification() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(message_start("msg_1", 12)).ending(common::Ending::Hang));
    let env = Env::new(&server).await;
    let mut events = env.runtime.subscribe();

    let handle = env.start("Wait").await;
    let thread = handle.thread();
    handle.cancel();
    finish(handle).await;

    let made = notifications_until_idle(&env.runtime, &mut events, thread).await;
    assert!(made.is_empty(), "{made:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_usage_limit_makes_a_notification_with_the_time_the_turn_resumes() {
    let server = TestServer::start().await;
    server.reply(api_error(429, "rate_limit_error", "usage limit").header("retry-after", "3600"));
    server.reply(answer("Back."));
    let env = Env::with(&server, |options| {
        options.with_resume_check(Duration::from_millis(10))
    })
    .await;
    let mut events = env.runtime.subscribe();

    let handle = env.start("Hello").await;
    let (thread, turn) = (handle.thread(), handle.turn());
    let notification = next_notification(&env.runtime, &mut events).await;

    let InboxSubject::UsageLimit {
        turn: waiting,
        resume_at: Some(resume_at),
        will_resume: true,
    } = notification.subject
    else {
        panic!("the usage limit: {notification:?}");
    };
    assert_eq!((notification.thread, waiting), (thread, turn));
    assert!(resume_at > START);
    env.clock.advance(resume_at.as_millis() - START.as_millis());
    finish(handle).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_makes_a_notification_until_it_closes() {
    let server = TestServer::start().await;
    let script = Script::handshake()
        .new_session("sess-1", &[model_option("default")])
        .accept_prompt()
        .request(
            json!(7),
            "session/request_permission",
            json!({
                "sessionId": "sess-1",
                "title": "Run cargo test?",
                "options": [{"optionId": "allow-once", "name": "Allow Once", "kind": "allow_once"}],
            }),
        )
        .response(json!(7))
        .idle("sess-1", "end_turn");
    let fake = FakeAgent::new([script]);
    let env = Env::with_agent_and(&server, &fake, |options| options.with_open_requests(true)).await;
    let mut events = env.runtime.subscribe();

    let opened = env.runtime.open_workspace(env.project()).await.unwrap();
    let handle = env
        .runtime
        .start_thread(
            opened.opened.checkout.id,
            Prompt::text("Hi").with_model(ModelSpec::new("claude-agent", "default")),
        )
        .await
        .unwrap();
    let thread = handle.thread();
    let notification = next_notification(&env.runtime, &mut events).await;

    let InboxSubject::Request(open) = &notification.subject else {
        panic!("a request: {notification:?}");
    };
    assert_eq!(notification.thread, thread);
    let PersonRequest::Permission(prompt) = &open.request else {
        panic!("a permission request: {open:?}");
    };
    assert_eq!(prompt.request().title, "Run cargo test?");
    let seeded = env.runtime.subscribe_inbox().try_recv().unwrap();
    assert_eq!(
        seeded,
        InstanceEvent::RequestOpened {
            thread,
            request: open.key,
        }
    );
    // Once closed, the same event no longer makes a notification.
    let event = InstanceEvent::RequestOpened {
        thread,
        request: open.key,
    };
    prompt
        .answer(PermissionAnswer::Selected("allow-once".to_owned()))
        .unwrap();
    finish(handle).await;
    assert!(env.runtime.open_requests(thread).is_empty());
    assert_eq!(env.runtime.inbox_notification(&event).await.unwrap(), None);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_subagent_s_child_thread_makes_a_notification_and_a_new_thread_does_not() {
    let server = TestServer::start().await;
    let script = Script::handshake()
        .new_session("sess-1", &[model_option("default")])
        .accept_prompt()
        .update(
            "sess-1",
            json!({"sessionUpdate": "subagent_update", "sessionId": "child-1",
                "title": "Reviewer", "state": {"state": "running"}}),
        )
        .update(
            "sess-1",
            json!({"sessionUpdate": "subagent_update", "sessionId": "child-1",
                "state": {"state": "idle", "stopReason": "end_turn"}}),
        )
        .idle("sess-1", "end_turn");
    let fake = FakeAgent::new([script]);
    let env = Env::with_agent(&server, &fake).await;
    let mut events = env.runtime.subscribe();

    let opened = env.runtime.open_workspace(env.project()).await.unwrap();
    let handle = env
        .runtime
        .start_thread(
            opened.opened.checkout.id,
            Prompt::text("Review").with_model(ModelSpec::new("claude-agent", "default")),
        )
        .await
        .unwrap();
    let parent = handle.thread();
    let notification = next_notification(&env.runtime, &mut events).await;
    finish(handle).await;

    let InboxSubject::SubagentCreated { parent: mother } = notification.subject else {
        panic!("a subagent's thread: {notification:?}");
    };
    assert_eq!(mother, parent);
    assert_ne!(notification.thread, parent);
}
