//! The local Inbox (#152, L30, L58, L59): which events of the instance channel make a
//! notification, and what it says: an open request, a subagent's child thread, a fork, a turn that
//! finished or failed, and the usage limit. A cancelled turn and a new top-level thread make none.
//! Every notification but an open request's is kept in the database, unread, before the event is
//! told: another runtime of the instance, as after a restart, reads it, pages through the older
//! ones and sees what was read.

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
    ForkKind, InboxId, InboxNotification, InboxSubject, InstanceEvent, ModelSpec, PermissionAnswer,
    PersonRequest, Prompt, Runtime,
};

fn answer(text: &str) -> Reply {
    Reply::sse(message_start("msg_1", 12) + &text_block(0, &[text]) + &message_end("end_turn", 3))
}

/// Reads the channel until an open request makes a notification, and returns it.
async fn next_request(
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
    .expect("no request made a notification in time")
}

/// Reads the channel until the event comes.
async fn heard(
    events: &mut broadcast::Receiver<InstanceEvent>,
    mut wanted: impl FnMut(&InstanceEvent) -> bool,
) {
    tokio::time::timeout(PATIENCE, async {
        loop {
            if wanted(&events.recv().await.expect("the channel stays open")) {
                return;
            }
        }
    })
    .await
    .expect("the event did not come in time");
}

/// Waits for the thread to stop running, after the end of its turn kept its notification.
async fn idle(events: &mut broadcast::Receiver<InstanceEvent>, thread: ThreadId) {
    heard(events, |event| {
        matches!(*event, InstanceEvent::StatusChanged { thread: t, status }
            if t == thread && status != trama_core::ThreadStatus::Running)
    })
    .await;
}

/// The kept notifications of the newest page.
async fn kept(runtime: &Runtime) -> Vec<InboxNotification> {
    runtime.inbox_page(None).await.unwrap().notifications
}

#[tokio::test(flavor = "multi_thread")]
async fn a_finished_turn_is_kept_unread_with_the_thread_and_the_time() {
    let server = TestServer::start().await;
    server.reply(answer("Done."));
    let env = Env::new(&server).await;
    let mut events = env.runtime.subscribe();

    let handle = env.start("Check the build").await;
    let (thread, turn) = (handle.thread(), handle.turn());
    finish(handle).await;
    idle(&mut events, thread).await;
    env.clock.advance(1_000);

    let made = kept(&env.runtime).await;
    let [notification] = made.as_slice() else {
        panic!("one notification: {made:?}");
    };
    assert_eq!(notification.thread, thread);
    assert_eq!(notification.at, START);
    assert_eq!(notification.subject, InboxSubject::TurnFinished { turn });
    assert!(!notification.read);
    assert!(matches!(notification.id, InboxId::Stored(_)));

    // Another runtime of the instance, as the app after a restart, finds it as it was.
    let restarted = env.other_runtime(&server, |options| options).await;
    let page = restarted.inbox_page(None).await.unwrap();
    assert_eq!(page.notifications, made);
    assert_eq!((page.older, page.unread), (false, 1));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_turn_is_kept_with_its_message() {
    let server = TestServer::start().await;
    server.reply(api_error(400, "invalid_request_error", "bad request"));
    let env = Env::new(&server).await;
    let mut events = env.runtime.subscribe();

    let handle = env.start("Break it").await;
    let (thread, turn) = (handle.thread(), handle.turn());
    finish(handle).await;
    idle(&mut events, thread).await;

    let made = kept(&env.runtime).await;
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
    idle(&mut events, thread).await;

    let made = kept(&env.runtime).await;
    assert!(made.is_empty(), "{made:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_usage_limit_is_kept_with_the_time_the_turn_resumes() {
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
    heard(&mut events, |event| {
        matches!(event, InstanceEvent::TurnWaiting { .. })
    })
    .await;
    let notification = kept(&env.runtime).await.remove(0);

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
async fn a_request_makes_a_notification_in_memory_until_it_closes() {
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
    let notification = next_request(&env.runtime, &mut events).await;

    let InboxSubject::Request(open) = &notification.subject else {
        panic!("a request: {notification:?}");
    };
    assert_eq!(notification.thread, thread);
    assert_eq!(notification.id, InboxId::Request(open.key));
    // An open request lives with the process: the database does not keep it.
    assert!(kept(&env.runtime).await.is_empty());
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
async fn a_subagent_s_child_thread_is_kept_and_a_new_thread_is_not() {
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
    finish(handle).await;
    idle(&mut events, parent).await;

    let made = kept(&env.runtime).await;
    let created: Vec<_> = made
        .iter()
        .filter(|notification| notification.thread != parent)
        .filter_map(|notification| match notification.subject {
            InboxSubject::SubagentCreated { parent } => Some((notification.thread, parent)),
            _ => None,
        })
        .collect();
    let [(child, mother)] = created.as_slice() else {
        panic!("one subagent's thread: {made:?}");
    };
    assert_eq!(*mother, parent);
    assert_ne!(*child, parent);
    // The parent's own thread is new and top-level: only its finished turn tells of it.
    assert!(
        made.iter()
            .filter(|notification| notification.thread == parent)
            .all(|notification| matches!(notification.subject, InboxSubject::TurnFinished { .. }))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn fork_thread_and_start_review_keep_a_fork_notification_with_the_origin() {
    let server = TestServer::start().await;
    for text in ["Done", "Here is the walkthrough"] {
        server.reply(answer(text));
    }
    let env = Env::new(&server).await;
    let mut events = env.runtime.subscribe();
    let handle = env.start("Change the parser").await;
    let origin = handle.thread();
    finish(handle).await;
    idle(&mut events, origin).await;

    let fork = env.runtime.fork_thread(origin, None).await.unwrap();
    let (review, sent) = env.runtime.start_review(origin).await.unwrap();
    finish(sent.started().unwrap()).await;
    idle(&mut events, review.id).await;

    let forks: Vec<_> = kept(&env.runtime)
        .await
        .into_iter()
        .filter_map(|notification| match notification.subject {
            InboxSubject::ForkCreated { parent, kind } => Some((notification.thread, parent, kind)),
            _ => None,
        })
        .collect();
    assert_eq!(
        forks,
        [
            (review.id, origin, ForkKind::Review),
            (fork.id, origin, ForkKind::Plain),
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_inbox_pages_from_the_newest_and_keeps_what_was_read() {
    let server = TestServer::start().await;
    for text in ["One.", "Two.", "Three."] {
        server.reply(answer(text));
    }
    let env = Env::with(&server, |options| options.with_inbox_page(2)).await;
    let mut events = env.runtime.subscribe();
    let mut threads = Vec::new();
    for prompt in ["First", "Second", "Third"] {
        let handle = env.start(prompt).await;
        let thread = handle.thread();
        finish(handle).await;
        idle(&mut events, thread).await;
        threads.push(thread);
    }
    let thread_of = |page: &trama_runtime::InboxPage| -> Vec<ThreadId> {
        page.notifications.iter().map(|n| n.thread).collect()
    };

    let newest = env.runtime.inbox_page(None).await.unwrap();
    assert_eq!(thread_of(&newest), [threads[2], threads[1]]);
    assert_eq!((newest.older, newest.unread), (true, 3));
    let InboxId::Stored(oldest_loaded) = newest.notifications[1].id else {
        panic!("a kept notification");
    };
    let older = env.runtime.inbox_page(Some(oldest_loaded)).await.unwrap();
    assert_eq!(thread_of(&older), [threads[0]]);
    assert!(!older.older);
    let InboxId::Stored(first) = older.notifications[0].id else {
        panic!("a kept notification");
    };
    assert_eq!(
        thread_of(&env.runtime.inbox_since(Some(first)).await.unwrap()),
        [threads[2], threads[1]]
    );

    env.runtime.mark_inbox_read(first).await.unwrap();
    let restarted = env
        .other_runtime(&server, |options| options.with_inbox_page(2))
        .await;
    let older = restarted.inbox_page(Some(oldest_loaded)).await.unwrap();
    assert!(older.notifications[0].read);
    assert_eq!(older.unread, 2);

    restarted.mark_all_inbox_read().await.unwrap();
    let newest = env.runtime.inbox_page(None).await.unwrap();
    assert!(newest.notifications.iter().all(|n| n.read));
    assert_eq!(newest.unread, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn deleting_a_thread_deletes_its_kept_notifications() {
    let server = TestServer::start().await;
    server.reply(answer("Kept."));
    server.reply(answer("Gone."));
    let env = Env::new(&server).await;
    let mut events = env.runtime.subscribe();
    let mut threads = Vec::new();
    for prompt in ["Keep it", "Delete it"] {
        let handle = env.start(prompt).await;
        let thread = handle.thread();
        finish(handle).await;
        idle(&mut events, thread).await;
        threads.push(thread);
    }

    env.runtime.delete_thread(threads[1]).await.unwrap();

    let left: Vec<_> = kept(&env.runtime).await.iter().map(|n| n.thread).collect();
    assert_eq!(left, [threads[0]]);
}
