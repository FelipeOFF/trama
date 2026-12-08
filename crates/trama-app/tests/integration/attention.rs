//! What needs the person, in the GPUI test context (L18, L20, #138): a request of the turn as a
//! card in the transcript, answerable after switching threads, the row that waits for input, the
//! usage limit with the time the turn resumes alone, and the unread thread.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::sync::Arc;
use std::time::Duration;

use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext};
use serde_json::json;
use trama_app::sidebar::REREAD_INTERVAL;
use trama_app::{ThreadView, TramaWindow};
use trama_core::{FixedClock, ThreadId, Timestamp};
use trama_runtime::{ModelSpec, Prompt, Sent, WaitingOn};

use crate::common::agent::{FakeAgent, answered_then_idle, request, turn_steps};
use crate::common::mcp::FakeServer;
use crate::common::{Env, Reply, answer, anthropic, bounds, shows, tool_use_block, until};

const START: Timestamp = Timestamp::from_millis(1_763_312_400_000);

fn open_thread(
    window: &Entity<TramaWindow>,
    thread: ThreadId,
    cx: &mut VisualTestContext,
) -> Entity<ThreadView> {
    let at = bounds(cx, format!("thread-{thread}")).center();
    cx.simulate_click(at, Modifiers::none());
    until(cx, |cx| {
        window.read_with(cx, |window, cx| {
            window.thread_view().is_some_and(|view| {
                let store = view.read(cx).store().read(cx);
                store.thread() == thread && store.loaded()
            })
        })
    });
    window.read_with(cx, |window, _| window.thread_view().cloned().unwrap())
}

fn click(cx: &mut VisualTestContext, selector: &str) {
    let at = bounds(cx, selector.to_owned()).center();
    cx.simulate_click(at, Modifiers::none());
}

/// The agent's call of the merge tool, which asks the person before it runs.
fn merge_call() -> Reply {
    Reply::sse(
        anthropic::message_start("msg_1", 12)
            + &tool_use_block(0, "toolu_1", "merge_checkout", &json!({}))
            + &anthropic::message_end("tool_use", 3),
    )
}

fn waiting_for_input(thread: ThreadId) -> String {
    format!("thread-waiting-for-input-{thread}")
}

fn unread(thread: ThreadId) -> String {
    format!("thread-status-unread-{thread}")
}

/// The time of day the person reads for an instant, as the clock of her machine shows it.
fn time_of_day(at: Timestamp) -> String {
    jiff::Timestamp::from_millisecond(at.as_millis())
        .unwrap()
        .to_zoned(jiff::tz::TimeZone::system())
        .strftime("%H:%M")
        .to_string()
}

#[gpui::test]
fn a_permission_request_shows_in_the_transcript_and_answering_it_frees_the_turn(
    cx: &mut TestAppContext,
) {
    let env = Env::new();
    fs::write(
        env.settings_file(),
        json!({ "workspace": { "new_thread_checkout": "isolated" } }).to_string(),
    )
    .unwrap();
    env.server.reply(answer("Elsewhere."));
    let other = env.answered("Another thread");
    env.server.reply(merge_call());
    env.server.reply(answer("Merged."));
    let (window, cx) = env.open(cx);

    // The test holds the turn's reader and never answers through it.
    let handle = env.start("Merge it");
    let thread = handle.thread();
    until(cx, |cx| shows(cx, waiting_for_input(thread)));
    let view = open_thread(&window, thread, cx);
    until(cx, |cx| shows(cx, "request-card".to_owned()));
    assert!(shows(cx, "request-choice-allow".to_owned()));
    assert!(shows(cx, "request-choice-reject".to_owned()));
    assert!(
        view.read_with(cx, |view, _| {
            let text = &view.document().text;
            text.contains("Needs approval") && text.contains("The agent wants to merge")
        }),
        "{}",
        view.read_with(cx, |view, _| view.document().text.clone())
    );

    open_thread(&window, other, cx);
    assert!(!shows(cx, "request-card".to_owned()));
    let view = open_thread(&window, thread, cx);
    until(cx, |cx| shows(cx, "request-card".to_owned()));
    click(cx, "request-choice-allow");

    until(cx, |cx| !shows(cx, "request-card".to_owned()));
    env.finish(handle);
    until(cx, |cx| {
        !shows(cx, waiting_for_input(thread))
            && view.read_with(cx, |view, _| view.document().text.contains("Merged."))
    });
}

#[gpui::test]
fn the_agent_s_requests_are_answered_from_their_cards(cx: &mut TestAppContext) {
    let (permission, page, form) = (json!(7), json!("el-1"), json!("el-2"));
    let invalid_url = json!("el-3");
    let mut steps = turn_steps();
    steps.push(request(
        &permission,
        "session/request_permission",
        json!({
            "sessionId": "sess-1",
            "title": "Run cargo test?",
            "subject": {"type": "command", "command": "cargo test -p trama-core", "cwd": "/example/project"},
            "options": [
                {"optionId": "allow-once", "name": "Allow Once", "kind": "allow_once"},
                {"optionId": "reject-once", "name": "Reject", "kind": "reject_once"},
            ],
        }),
    ));
    steps.push(json!({"response": permission}));
    steps.push(request(
        &page,
        "elicitation/create",
        json!({
            "sessionId": "sess-1", "mode": "url", "elicitationId": "login-1",
            "url": "https://example.com/login", "message": "Sign in to the registry",
        }),
    ));
    steps.push(json!({"response": page}));
    steps.push(request(
        &invalid_url,
        "elicitation/create",
        json!({
            "sessionId": "sess-1", "mode": "url", "elicitationId": "local-file",
            "url": "file:///example/document", "message": "Open a local file",
        }),
    ));
    steps.push(json!({"response": invalid_url}));
    steps.push(request(
        &form,
        "elicitation/create",
        json!({
            "sessionId": "sess-1", "mode": "form", "message": "Which branch?",
            "requestedSchema": {
                "type": "object", "required": ["branch", "retries"],
                "properties": {"branch": {"type": "string"}, "retries": {"type": "integer"}},
            },
        }),
    ));
    steps.extend(answered_then_idle(&form));
    let agent = FakeAgent::new(steps);
    let env = Env::with_agent(&agent);
    let (window, cx) = env.open(cx);

    let handle = env.start_prompt(
        env.project(),
        Prompt::text("Test it").with_model(ModelSpec::new("claude-agent", "default")),
    );
    let thread = handle.thread();
    until(cx, |cx| shows(cx, waiting_for_input(thread)));
    let view = open_thread(&window, thread, cx);
    until(cx, |cx| shows(cx, "request-choice-allow-once".to_owned()));
    assert!(shows(cx, "request-choice-reject-once".to_owned()));
    assert!(view.read_with(cx, |view, _| {
        let text = &view.document().text;
        text.contains("cargo test -p trama-core") && text.contains("/example/project")
    }));
    click(cx, "request-choice-allow-once");
    until(cx, |cx| shows(cx, "request-choice-open".to_owned()));
    assert!(view.read_with(cx, |view, _| {
        let text = &view.document().text;
        text.contains("Sign in to the registry") && text.contains("https://example.com")
    }));
    click(cx, "request-choice-open");
    until(cx, |cx| {
        view.read_with(cx, |view, _| {
            view.document()
                .text
                .contains("The link is not a valid web address.")
        })
    });
    assert!(!shows(cx, "request-choice-open".to_owned()));
    click(cx, "request-choice-decline");
    until(cx, |cx| shows(cx, "request-choice-submit".to_owned()));
    click(cx, "request-choice-submit");
    until(cx, |cx| shows(cx, "request-form-error".to_owned()));
    cx.simulate_input("main");
    cx.simulate_keystrokes("tab");
    cx.simulate_input("2");
    cx.simulate_keystrokes("enter");
    env.finish(handle);
    until(cx, |cx| {
        !shows(cx, "request-card".to_owned()) && !shows(cx, waiting_for_input(thread))
    });

    assert_eq!(
        agent.answers(&permission),
        [json!({"outcome": {"outcome": "selected", "optionId": "allow-once"}})]
    );
    assert_eq!(agent.answers(&page), [json!({"action": "accept"})]);
    assert_eq!(agent.answers(&invalid_url), [json!({"action": "decline"})]);
    assert_eq!(
        agent.answers(&form),
        [json!({"action": "accept", "content": {"branch": "main", "retries": 2}})]
    );
}

#[gpui::test]
fn an_mcp_form_is_answered_from_the_transcript(cx: &mut TestAppContext) {
    let env = Env::new();
    let server = FakeServer::new().tool_replying(
        "ask",
        json!({
            "elicit": {
                "mode": "form", "message": "Name for the report?",
                "requestedSchema": {
                    "type": "object", "required": ["name"],
                    "properties": {"name": {"type": "string"}},
                },
            },
        }),
    );
    fs::write(
        env.settings_file(),
        json!({"mcp": {"servers": {"fake": server.entry()}}}).to_string(),
    )
    .unwrap();
    env.server.reply(Reply::sse(
        anthropic::message_start("msg_1", 12)
            + &tool_use_block(
                0,
                "toolu_1",
                "invoke_mcp_tool",
                &json!({"tool_id": "fake__ask", "arguments": {}}),
            )
            + &anthropic::message_end("tool_use", 3),
    ));
    env.server.reply(answer("Done."));
    let (window, cx) = env.open(cx);
    let handle = env.start("Prepare the report");
    let thread = handle.thread();
    until(cx, |cx| shows(cx, waiting_for_input(thread)));
    open_thread(&window, thread, cx);
    until(cx, |cx| shows(cx, "request-field-name".to_owned()));
    click(cx, "request-field-name");
    cx.simulate_input("Quarterly");
    click(cx, "request-choice-submit");
    env.finish(handle);
    assert_eq!(
        server.elicitations().first().unwrap()["answer"],
        json!({"action": "accept", "content": {"name": "Quarterly"}})
    );
}

#[gpui::test]
fn the_usage_limit_shows_when_the_turn_resumes_and_the_turn_resumes_alone(cx: &mut TestAppContext) {
    let clock = Arc::new(FixedClock::at(START));
    let env = Env::new();
    env.server.reply(answer("First."));
    let thread = env.answered("Hello");
    let other_runtime = env.other_runtime_with(|options| {
        options
            .with_clock(Arc::clone(&clock))
            .with_resume_check(Duration::from_millis(10))
    });
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);
    env.server.reply(
        anthropic::api_error(429, "rate_limit_error", "usage limit").header("retry-after", "3600"),
    );
    env.server.reply(answer("Back."));
    let sent = env
        .tokio
        .block_on(other_runtime.prompt_thread(thread, Prompt::text("Hi")))
        .unwrap();
    let Sent::Started(handle) = sent else {
        panic!("the turn did not start");
    };
    let resume_at = {
        let mut found = None;
        until(cx, |_| {
            found = env.waiting_on(thread);
            found.is_some()
        });
        match found {
            Some(WaitingOn::UsageLimit { resume_at }) => resume_at,
            other => panic!("the thread waits for something else: {other:?}"),
        }
    };
    let at = time_of_day(resume_at);
    until(cx, |cx| {
        cx.executor().advance_clock(REREAD_INTERVAL);
        shows(cx, format!("thread-usage-limit-{thread}-{at}"))
    });
    until(cx, |cx| shows(cx, format!("thread-usage-limit-{at}")));

    clock.advance(resume_at.as_millis() - START.as_millis());
    env.finish(handle);
    until(cx, |cx| {
        cx.executor().advance_clock(REREAD_INTERVAL);
        !shows(cx, format!("thread-usage-limit-{thread}-{at}"))
            && !shows(cx, format!("thread-usage-limit-{at}"))
            && view.read_with(cx, |view, _| view.document().text.contains("Back."))
    });
}

#[gpui::test]
fn a_turn_that_ends_with_the_thread_closed_marks_it_unread_and_opening_it_clears_the_mark(
    cx: &mut TestAppContext,
) {
    let env = Env::new();
    env.server.reply(answer("One."));
    env.server.reply(answer("Two."));
    let first = env.answered("First");
    let second = env.answered("Second");
    let (window, cx) = env.open(cx);
    assert!(shows(cx, unread(first)));
    assert!(shows(cx, unread(second)));

    open_thread(&window, first, cx);
    until(cx, |cx| !shows(cx, unread(first)) && !env.is_unread(first));
    assert!(shows(cx, unread(second)));
    open_thread(&window, second, cx);
    until(cx, |cx| {
        !shows(cx, unread(second)) && !env.is_unread(second)
    });
    assert!(!shows(cx, unread(first)));

    env.server.reply(answer("Three."));
    env.prompt(first, "Again");
    until(cx, |cx| shows(cx, unread(first)));

    // A turn that ends while the person looks at the thread leaves it read.
    env.server.reply(answer("Four."));
    env.prompt(second, "Once more");
    until(cx, |_| !env.is_unread(second));
    open_thread(&window, first, cx);
    // The sidebar follows the end of the turn on its own events, after the turn's handle ends.
    until(cx, |cx| {
        !shows(cx, unread(first)) && !shows(cx, unread(second))
    });
}
