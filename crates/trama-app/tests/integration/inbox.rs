//! The local Inbox in the GPUI test context (#152, L30, L58, L59): the popover of the sidebar's
//! `inbox-trigger` lists each local event of the instance channel, forks included, filters
//! All/Unread, marks everything read with ⌘⇧R and opens the notification's thread on a click. The
//! notifications and what was read survive a restart, and the older ones load a page at a time.
//! The notifications show under a header for each day, and the selected one is marked read alone
//! with "Mark As Read" or opens with ⌘↩ (#160).

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::sync::Arc;
use std::time::Duration;

use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext};
use serde_json::json;
use trama_app::TramaWindow;
use trama_app::inbox::{
    FORK_CREATED, InboxFilter, NO_UNREAD_LOADED, SUBAGENT_CREATED, SUBTHREAD_CREATED, TURN_FAILED,
    TURN_FINISHED,
};
use trama_core::{FixedClock, ThreadId, Timestamp};
use trama_runtime::{InstanceEvent, ModelSpec, Prompt, TurnEvent, WaitingOn};

use crate::common::agent::{FakeAgent, answered_then_idle, request, turn_steps};
use crate::common::{
    Env, PATIENCE, PERSON, Reply, answer, anthropic, bounds, open_window, shows, tool_use_block,
    until,
};

const START: Timestamp = Timestamp::from_millis(1_763_312_400_000);

fn click(cx: &mut VisualTestContext, selector: &str) {
    let at = bounds(cx, selector.to_owned()).center();
    cx.simulate_click(at, Modifiers::none());
}

fn item(kind: &str, thread: ThreadId) -> String {
    format!("inbox-item-{kind}-{thread}")
}

fn open_inbox(window: &Entity<TramaWindow>, cx: &mut VisualTestContext) {
    click(cx, "inbox-trigger");
    until(cx, |cx| {
        shows(cx, "inbox-popover".to_owned())
            && window.read_with(cx, |window, _| window.inbox_open())
    });
}

fn inbox_shortcut(cx: &mut VisualTestContext, key: &str) {
    let modifier = if cfg!(target_os = "macos") {
        "cmd"
    } else {
        "ctrl"
    };
    cx.simulate_keystrokes(&format!("{modifier}-{key}"));
}

/// What the Inbox says of its notifications about the thread, the newest first.
fn labels(window: &Entity<TramaWindow>, thread: ThreadId, cx: &VisualTestContext) -> Vec<String> {
    window.read_with(cx, |window, cx| {
        window
            .inbox()
            .read(cx)
            .items()
            .iter()
            .filter(|item| item.notification.thread == thread)
            .map(|item| item.label().0)
            .collect()
    })
}

fn open_title(window: &Entity<TramaWindow>, cx: &VisualTestContext) -> Option<ThreadId> {
    window.read_with(cx, |window, cx| {
        window
            .thread_view()
            .map(|view| view.read(cx).store().read(cx).thread())
    })
}

/// Whether the window shows the thread with its transcript read: before the first read comes
/// back, the request card sits higher and moves down when the messages above it arrive.
fn shows_loaded(window: &Entity<TramaWindow>, thread: ThreadId, cx: &VisualTestContext) -> bool {
    window.read_with(cx, |window, cx| {
        window.thread_view().is_some_and(|view| {
            let store = view.read(cx).store().read(cx);
            store.thread() == thread && store.loaded()
        })
    })
}

/// Answers the request of the open thread with the choice, once the transcript is read, and
/// waits for its card to go.
fn answer_request(
    window: &Entity<TramaWindow>,
    thread: ThreadId,
    choice: &str,
    cx: &mut VisualTestContext,
) {
    let selector = format!("request-choice-{choice}");
    until(cx, |cx| {
        shows_loaded(window, thread, cx) && shows(cx, selector.clone())
    });
    click(cx, &selector);
    until(cx, |cx| !shows(cx, "request-card".to_owned()));
}

#[gpui::test]
fn the_turns_that_finished_or_failed_show_in_the_inbox(cx: &mut TestAppContext) {
    let env = Env::new();
    let (window, cx) = env.open(cx);
    open_inbox(&window, cx);
    assert!(shows(cx, "inbox-empty".to_owned()));

    env.server.reply(answer("Done."));
    let finished = env.answered("Build it");
    env.server.reply(anthropic::api_error(
        400,
        "invalid_request_error",
        "bad request",
    ));
    let failed = env.answered("Break it");

    until(cx, |cx| {
        shows(cx, item("finished", finished)) && shows(cx, item("failed", failed))
    });
    assert!(shows(cx, format!("{}-unread", item("failed", failed))));
    assert!(!shows(cx, "inbox-empty".to_owned()));
    assert_eq!(labels(&window, finished, cx), [TURN_FINISHED]);
    assert_eq!(labels(&window, failed, cx), [TURN_FAILED]);
    // The newest first.
    let first = window.read_with(cx, |window, cx| {
        window.inbox().read(cx).items()[0].notification.thread
    });
    assert_eq!(first, failed);
}

/// The agent's call of the merge tool, which asks the person before it runs.
fn merge_call() -> Reply {
    Reply::sse(
        anthropic::message_start("msg_1", 12)
            + &tool_use_block(0, "toolu_1", "merge_checkout", &json!({}))
            + &anthropic::message_end("tool_use", 3),
    )
}

#[gpui::test]
fn an_open_request_shows_until_it_is_answered_from_the_thread_it_opens(cx: &mut TestAppContext) {
    let env = Env::new();
    fs::write(
        env.settings_file(),
        json!({ "workspace": { "new_thread_checkout": "isolated" } }).to_string(),
    )
    .unwrap();
    env.server.reply(answer("Elsewhere."));
    let other = env.answered("Another thread");
    let (window, cx) = env.open(cx);
    env.server.reply(merge_call());
    env.server.reply(answer("Merged."));

    let handle = env.start("Merge it");
    let thread = handle.thread();
    open_inbox(&window, cx);
    until(cx, |cx| shows(cx, item("request", thread)));
    assert_eq!(labels(&window, thread, cx), ["Needs approval"]);
    assert_ne!(open_title(&window, cx), Some(thread));

    click(cx, &item("request", thread));
    until(cx, |cx| open_title(&window, cx) == Some(thread));
    assert!(!window.read_with(cx, |window, _| window.inbox_open()));
    assert_ne!(Some(other), open_title(&window, cx));
    answer_request(&window, thread, "allow", cx);
    env.finish(handle);

    open_inbox(&window, cx);
    until(cx, |cx| {
        !shows(cx, item("request", thread)) && shows(cx, item("finished", thread))
    });
}

#[gpui::test]
fn a_request_of_a_cli_running_alone_shows_in_the_inbox_and_its_thread_answers_it(
    cx: &mut TestAppContext,
) {
    let env = Env::new();
    fs::write(
        env.settings_file(),
        json!({ "workspace": { "new_thread_checkout": "isolated" } }).to_string(),
    )
    .unwrap();
    fs::write(env.project().join("a.txt"), "one\n").unwrap();
    env.server.reply(Reply::sse(
        anthropic::message_start("msg_1", 12)
            + &tool_use_block(
                0,
                "toolu_1",
                "edit_file",
                &json!({ "path": "a.txt", "edits": [{ "old_string": "one\n", "new_string": "two\n" }] }),
            )
            + &anthropic::message_end("tool_use", 3),
    ));
    env.server.reply(merge_call());
    env.server.reply(answer("Merged."));
    let (window, cx) = env.open(cx);
    // The CLI's own runtime, in another process, with the app open.
    let alone = env.other_runtime_with(|options| options.with_requests_to_app(true));
    let project = env.project();
    let (started, thread) = std::sync::mpsc::channel();
    let turn = env.tokio.spawn(async move {
        let opened = alone.open_workspace(project).await.unwrap();
        let mut handle = alone
            .start_thread(opened.opened.checkout.id, Prompt::text("Merge it"))
            .await
            .unwrap();
        started.send(handle.thread()).unwrap();
        // The CLI holds the question, as its terminal asks it.
        let mut asked = Vec::new();
        while let Some(event) = handle.next_event().await {
            if let TurnEvent::Confirmation(prompt) = event {
                asked.push(prompt);
            }
        }
        handle.outcome().await.unwrap();
        asked.iter().all(|prompt| !prompt.is_pending()) && asked.len() == 1
    });
    let thread = thread.recv_timeout(PATIENCE).unwrap();

    open_inbox(&window, cx);
    until(cx, |cx| shows(cx, item("request", thread)));
    assert_eq!(labels(&window, thread, cx), ["Needs approval"]);
    click(cx, &item("request", thread));
    until(cx, |cx| open_title(&window, cx) == Some(thread));
    answer_request(&window, thread, "allow", cx);

    let answered = env
        .tokio
        .block_on(async { tokio::time::timeout(PATIENCE, turn).await })
        .expect("the CLI's turn did not end in time")
        .unwrap();
    assert!(answered);
    assert_eq!(
        fs::read_to_string(env.project().join("a.txt")).unwrap(),
        "two\n"
    );
}

#[gpui::test]
fn a_page_opens_when_the_cli_takes_the_apps_answer(cx: &mut TestAppContext) {
    let url = "https://example.test/";
    let question = json!(7);
    let mut steps = turn_steps();
    steps.push(request(
        &question,
        "elicitation/create",
        json!({
            "sessionId": "sess-1", "mode": "url", "message": "Open the page?",
            "url": url, "elicitationId": "page",
        }),
    ));
    steps.extend(answered_then_idle(&question));
    let agent = FakeAgent::new(steps);
    let env = Env::with_agent(&agent);
    let (window, cx) = env.open(cx);
    let cli = env.other_runtime_with(|options| options.with_requests_to_app(true));
    let handle = env.tokio.block_on(async {
        let opened = cli.open_workspace(env.project()).await.unwrap();
        cli.start_thread(
            opened.opened.checkout.id,
            Prompt::text("Ask first").with_model(ModelSpec::new("claude-agent", "default")),
        )
        .await
        .unwrap()
    });
    let thread = handle.thread();

    open_inbox(&window, cx);
    until(cx, |cx| shows(cx, item("request", thread)));
    click(cx, &item("request", thread));
    assert_eq!(cx.opened_url(), None);
    answer_request(&window, thread, "open", cx);
    until(cx, |cx| cx.opened_url().as_deref() == Some(url));
    env.finish(handle);
    assert_eq!(agent.answers(&question), [json!({"action": "accept"})]);
}

#[gpui::test]
fn the_inbox_shows_a_question_already_open_when_the_window_starts(cx: &mut TestAppContext) {
    let mut steps = turn_steps();
    let question = json!(7);
    steps.push(request(
        &question,
        "elicitation/create",
        json!({
            "sessionId": "sess-1", "mode": "form", "message": "Which branch?",
            "requestedSchema": {
                "type": "object", "required": ["branch"],
                "properties": {"branch": {"type": "string"}},
            },
        }),
    ));
    steps.extend(answered_then_idle(&question));
    let agent = FakeAgent::new(steps);
    let env = Env::with_agent(&agent);
    let mut events = env.runtime().subscribe();
    let handle = env.start_prompt(
        env.project(),
        Prompt::text("Ask first").with_model(ModelSpec::new("claude-agent", "default")),
    );
    let thread = handle.thread();
    env.tokio.block_on(async {
        tokio::time::timeout(PATIENCE, async {
            loop {
                if matches!(events.recv().await.unwrap(), InstanceEvent::RequestOpened { thread: id, .. } if id == thread) {
                    break;
                }
            }
        }).await.unwrap();
    });

    let (window, cx) = env.open(cx);
    open_inbox(&window, cx);
    until(cx, |cx| shows(cx, item("request", thread)));
    assert_eq!(labels(&window, thread, cx), ["Needs input"]);

    env.server.reply(answer("Done."));
    let finished = env.answered("A turn after the question");
    until(cx, |cx| {
        shows(cx, format!("{}-unread", item("finished", finished)))
    });
    click(cx, "inbox-trigger");
    until(cx, |cx| !shows(cx, "inbox-popover".to_owned()));
    let other = env.restarted_host();
    let runtime = other.runtime().clone();
    env.tokio
        .block_on(other.spawn(async move { runtime.mark_all_inbox_read().await.unwrap() }))
        .unwrap();
    open_inbox(&window, cx);
    until(cx, |cx| {
        shows(cx, item("finished", finished))
            && !shows(cx, format!("{}-unread", item("finished", finished)))
    });
    assert!(
        bounds(cx, item("finished", finished)).center().y
            < bounds(cx, item("request", thread)).center().y
    );

    click(cx, &item("request", thread));
    until(cx, |cx| open_title(&window, cx) == Some(thread));
    answer_request(&window, thread, "cancel", cx);
    env.finish(handle);
    open_inbox(&window, cx);
    until(cx, |cx| {
        !shows(cx, item("request", thread)) && shows(cx, item("finished", thread))
    });
}

#[gpui::test]
fn the_usage_limit_shows_with_the_time_the_turn_resumes(cx: &mut TestAppContext) {
    let clock = Arc::new(FixedClock::at(START));
    let env = Env::with(|options| {
        options
            .with_clock(Arc::clone(&clock))
            .with_resume_check(Duration::from_millis(10))
    });
    let (window, cx) = env.open(cx);
    env.server.reply(
        anthropic::api_error(429, "rate_limit_error", "usage limit").header("retry-after", "3600"),
    );
    env.server.reply(answer("Back."));

    let handle = env.start("Hello");
    let thread = handle.thread();
    open_inbox(&window, cx);
    until(cx, |cx| shows(cx, item("usage-limit", thread)));
    let Some(WaitingOn::UsageLimit { resume_at }) = env.waiting_on(thread) else {
        panic!("the turn waits for the usage limit");
    };
    let detail = window.read_with(cx, |window, cx| {
        window.inbox().read(cx).items()[0].label().1.unwrap()
    });
    assert!(
        detail.contains(&trama_app::attention::time_of_day(resume_at)),
        "{detail}"
    );

    clock.advance(resume_at.as_millis() - START.as_millis());
    env.finish(handle);
    until(cx, |cx| shows(cx, item("finished", thread)));
}

#[gpui::test]
fn a_terminal_usage_limit_shows_the_reset_without_promising_a_resume(cx: &mut TestAppContext) {
    let env = Env::new();
    fs::write(env.settings_file(), r#"{ "auto_resume": false }"#).unwrap();
    let (window, cx) = env.open(cx);
    env.server.reply(
        anthropic::api_error(429, "rate_limit_error", "usage limit").header("retry-after", "3600"),
    );
    let known = env.answered("Wait for a known reset");
    env.server
        .reply(anthropic::api_error(402, "billing_error", "out of credit"));
    let unknown = env.answered("Hit a limit without a reset");
    open_inbox(&window, cx);
    until(cx, |cx| {
        shows(cx, item("usage-limit", known)) && shows(cx, item("usage-limit", unknown))
    });
    window.read_with(cx, |window, cx| {
        let inbox = window.inbox().read(cx);
        let detail = |id| {
            inbox
                .items()
                .iter()
                .find(|item| item.notification.thread == id)
                .unwrap()
                .label()
                .1
        };
        assert!(
            detail(known)
                .unwrap()
                .starts_with("The usage limit resets at ")
        );
        assert_eq!(detail(unknown), None);
    });
}

#[gpui::test]
fn a_subagent_s_child_thread_shows_in_the_inbox_and_opens(cx: &mut TestAppContext) {
    let mut steps = turn_steps();
    let subagent = |state: serde_json::Value| {
        json!({"notify": {"method": "session/update", "params": {"sessionId": "sess-1",
            "update": {"sessionUpdate": "subagent_update", "sessionId": "child-1",
                "title": "Reviewer", "state": state}}}})
    };
    steps.push(subagent(json!({"state": "running"})));
    steps.push(subagent(json!({"state": "idle", "stopReason": "end_turn"})));
    steps.push(
        json!({"notify": {"method": "session/update", "params": {"sessionId": "sess-1",
        "update": {"sessionUpdate": "state_update", "state": "idle", "stopReason": "end_turn"}}}}),
    );
    let agent = FakeAgent::new(steps);
    let env = Env::with_agent(&agent);
    let (window, cx) = env.open(cx);

    let handle = env.start_prompt(
        env.project(),
        Prompt::text("Review it").with_model(ModelSpec::new("claude-agent", "default")),
    );
    let parent = handle.thread();
    env.finish(handle);
    open_inbox(&window, cx);
    let mut child = None;
    until(cx, |cx| {
        child = window.read_with(cx, |window, cx| {
            window
                .inbox()
                .read(cx)
                .items()
                .iter()
                .find(|item| item.label().0 == SUBAGENT_CREATED)
                .map(|item| item.notification.thread)
        });
        // The completion notices insert rows above the creation notice.
        child.is_some_and(|child| {
            shows(cx, item("subagent", child))
                && shows(cx, item("finished", child))
                && shows(cx, item("finished", parent))
        })
    });
    let child = child.unwrap();
    assert_ne!(child, parent);

    click(cx, &item("subagent", child));
    until(cx, |cx| open_title(&window, cx) == Some(child));
    assert!(!shows(cx, "open-land-menu".to_owned()));
}

#[gpui::test]
fn unread_shows_only_the_unread_and_cmd_shift_r_marks_everything_read(cx: &mut TestAppContext) {
    let env = Env::new();
    let (window, cx) = env.open(cx);
    env.server.reply(answer("One."));
    env.server.reply(answer("Two."));
    let first = env.answered("First");
    let second = env.answered("Second");
    open_inbox(&window, cx);
    until(cx, |cx| {
        shows(cx, item("finished", first)) && shows(cx, item("finished", second))
    });

    // Opening a notification reads it.
    click(cx, &item("finished", first));
    until(cx, |cx| open_title(&window, cx) == Some(first));
    open_inbox(&window, cx);
    assert!(!shows(cx, format!("{}-unread", item("finished", first))));
    assert!(shows(cx, format!("{}-unread", item("finished", second))));

    click(cx, "inbox-filter-unread");
    until(cx, |cx| shows(cx, "inbox-filter-unread-checked".to_owned()));
    assert!(!shows(cx, item("finished", first)));
    assert!(shows(cx, item("finished", second)));

    inbox_shortcut(cx, "shift-r");
    until(cx, |cx| !shows(cx, item("finished", second)));
    until(cx, |_| kept_read(&env, first) && kept_read(&env, second));
    assert!(shows(cx, "inbox-empty".to_owned()));
    assert_eq!(
        window.read_with(cx, |window, cx| window.inbox().read(cx).unread()),
        0
    );
    assert_eq!(
        window.read_with(cx, |window, cx| window.inbox().read(cx).filter()),
        InboxFilter::Unread
    );

    inbox_shortcut(cx, "2");
    until(cx, |cx| shows(cx, "inbox-filter-all-checked".to_owned()));
    assert!(shows(cx, item("finished", first)) && shows(cx, item("finished", second)));
    inbox_shortcut(cx, "1");
    until(cx, |cx| shows(cx, "inbox-filter-unread-checked".to_owned()));
    cx.simulate_keystrokes("escape");
    until(cx, |cx| !shows(cx, "inbox-popover".to_owned()));
}

#[gpui::test]
fn clicking_the_open_inbox_button_closes_the_popover(cx: &mut TestAppContext) {
    let env = Env::new();
    let (window, cx) = env.open(cx);
    open_inbox(&window, cx);
    click(cx, "inbox-trigger");
    until(cx, |cx| !shows(cx, "inbox-popover".to_owned()));
    assert!(!window.read_with(cx, |window, _| window.inbox_open()));
    open_inbox(&window, cx);
    click(cx, "empty-state-logo");
    until(cx, |cx| !shows(cx, "inbox-popover".to_owned()));
}

#[gpui::test]
fn an_inbox_item_opens_an_archived_thread_outside_the_archive_group(cx: &mut TestAppContext) {
    let env = Env::new();
    let (window, cx) = env.open(cx);
    env.server.reply(answer("Done."));
    let thread = env.answered("Archive this");
    let runtime = env.runtime().clone();
    env.tokio
        .block_on(env.host.spawn(async move {
            runtime.archive_thread(thread).await.unwrap();
        }))
        .unwrap();
    until(cx, |cx| {
        window.read_with(cx, |window, cx| {
            window
                .sidebar()
                .read(cx)
                .data()
                .archived
                .iter()
                .any(|row| row.id == thread)
        })
    });

    open_inbox(&window, cx);
    until(cx, |cx| shows(cx, item("finished", thread)));
    click(cx, &item("finished", thread));
    until(cx, |cx| open_title(&window, cx) == Some(thread));

    let runtime = env.runtime().clone();
    env.tokio
        .block_on(env.host.spawn(async move {
            runtime.delete_thread(thread).await.unwrap();
        }))
        .unwrap();
    until(cx, |cx| open_title(&window, cx).is_none());
}

#[gpui::test]
fn deleting_a_thread_takes_its_notifications_out_of_the_inbox(cx: &mut TestAppContext) {
    let env = Env::new();
    let (window, cx) = env.open(cx);
    env.server.reply(answer("Kept."));
    env.server.reply(answer("Gone."));
    let kept = env.answered("Keep it");
    let deleted = env.answered("Delete it");
    open_inbox(&window, cx);
    until(cx, |cx| {
        shows(cx, item("finished", kept)) && shows(cx, item("finished", deleted))
    });

    let runtime = env.runtime().clone();
    env.tokio
        .block_on(
            env.host
                .spawn(async move { runtime.delete_thread(deleted).await.unwrap() }),
        )
        .unwrap();

    until(cx, |cx| !shows(cx, item("finished", deleted)));
    assert!(shows(cx, item("finished", kept)));
}

/// Whether every notification of the thread is read, as the database keeps it.
fn kept_read(env: &Env, thread: ThreadId) -> bool {
    let runtime = env.runtime().clone();
    env.tokio
        .block_on(
            env.host
                .spawn(async move { runtime.inbox_page(None).await.unwrap() }),
        )
        .unwrap()
        .notifications
        .iter()
        .filter(|notification| notification.thread == thread)
        .all(|notification| notification.read)
}

#[gpui::test]
fn the_notifications_and_what_was_read_survive_a_restart(cx: &mut TestAppContext) {
    let env = Env::new();
    let (window, vcx) = env.open(cx);
    env.server.reply(answer("One."));
    env.server.reply(answer("Two."));
    let read = env.answered("Read this");
    let unread = env.answered("Leave this");
    open_inbox(&window, vcx);
    until(vcx, |cx| {
        shows(cx, item("finished", read)) && shows(cx, item("finished", unread))
    });
    click(vcx, &item("finished", read));
    until(vcx, |cx| open_title(&window, cx) == Some(read));
    until(vcx, |_| kept_read(&env, read));

    // The app opens again on the same instance, with another runtime.
    let account = Arc::new(trama_app::LocalAccount::named(PERSON));
    let (window, cx) = open_window(&mut vcx.cx, env.restarted_host(), account);
    open_inbox(&window, cx);
    until(cx, |cx| {
        shows(cx, item("finished", read)) && shows(cx, item("finished", unread))
    });
    assert!(!shows(cx, format!("{}-unread", item("finished", read))));
    assert!(shows(cx, format!("{}-unread", item("finished", unread))));
    assert_eq!(
        window.read_with(cx, |window, cx| window.inbox().read(cx).unread()),
        1
    );
}

#[gpui::test]
fn the_older_notifications_load_a_page_at_a_time(cx: &mut TestAppContext) {
    let env = Env::with(|options| options.with_inbox_page(2));
    let mut threads = Vec::new();
    for prompt in ["First", "Second", "Third"] {
        env.server.reply(answer("Done."));
        threads.push(env.answered(prompt));
    }
    let (window, cx) = env.open(cx);
    open_inbox(&window, cx);
    until(cx, |cx| {
        shows(cx, item("finished", threads[2])) && shows(cx, "inbox-load-older".to_owned())
    });
    assert!(shows(cx, item("finished", threads[1])));
    assert!(!shows(cx, item("finished", threads[0])));

    // Read the loaded ones: under "Unread", the older page may still hide unread ones.
    for thread in [threads[2], threads[1]] {
        click(cx, &item("finished", thread));
        until(cx, |cx| open_title(&window, cx) == Some(thread));
        open_inbox(&window, cx);
    }
    click(cx, "inbox-filter-unread");
    until(cx, |cx| shows(cx, "inbox-empty".to_owned()));
    assert_eq!(
        window.read_with(cx, |window, cx| window.inbox().read(cx).empty_text()),
        NO_UNREAD_LOADED
    );

    click(cx, "inbox-load-older");
    until(cx, |cx| {
        shows(cx, item("finished", threads[0])) && !shows(cx, "inbox-load-older".to_owned())
    });
    assert!(shows(
        cx,
        format!("{}-unread", item("finished", threads[0]))
    ));
}

#[gpui::test]
fn the_inbox_keeps_older_pages_when_the_first_events_arrive_together(cx: &mut TestAppContext) {
    let env = Env::with(|options| options.with_inbox_page(1));
    let (window, cx) = env.open(cx);
    open_inbox(&window, cx);
    until(cx, |cx| {
        window.read_with(cx, |window, cx| window.inbox().read(cx).loaded())
    });

    // Both turns finish while this test holds the GPUI thread.
    env.server.reply(answer("Done."));
    let older = env.answered("First");
    env.server.reply(answer("Done."));
    let newer = env.answered("Second");
    until(cx, |cx| shows(cx, item("finished", newer)));
    assert!(shows(cx, "inbox-load-older".to_owned()));
    assert!(!shows(cx, item("finished", older)));

    click(cx, "inbox-filter-unread");
    window.update(cx, |window, cx| {
        window.inbox().update(cx, |inbox, cx| {
            inbox.load_older(cx);
            inbox.mark_all_read();
        });
    });
    until(cx, |cx| {
        shows(cx, "inbox-empty".to_owned()) && !shows(cx, "inbox-load-older".to_owned())
    });
    assert!(kept_read(&env, older) && kept_read(&env, newer));

    click(cx, "inbox-filter-all");
    until(cx, |cx| {
        shows(cx, item("finished", older)) && shows(cx, item("finished", newer))
    });
    assert!(!shows(cx, format!("{}-unread", item("finished", older))));
}

#[gpui::test]
fn reopening_the_inbox_refreshes_notifications_written_by_another_runtime(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("Done."));
    let existing = env.answered("Before opening the app");
    let (window, cx) = env.open(cx);
    open_inbox(&window, cx);
    until(cx, |cx| shows(cx, item("finished", existing)));
    click(cx, "inbox-trigger");
    until(cx, |cx| !shows(cx, "inbox-popover".to_owned()));

    let other = env.restarted_host();
    let runtime = other.runtime().clone();
    let project = env.project();
    env.server.reply(answer("Done separately."));
    let handle = env
        .tokio
        .block_on(other.spawn(async move {
            let opened = runtime.open_workspace(project).await.unwrap();
            runtime
                .start_thread(opened.opened.checkout.id, Prompt::text("From the CLI"))
                .await
                .unwrap()
        }))
        .unwrap();
    let external = handle.thread();
    env.finish(handle);
    let runtime = other.runtime().clone();
    env.tokio
        .block_on(other.spawn(async move { runtime.delete_thread(existing).await.unwrap() }))
        .unwrap();

    open_inbox(&window, cx);
    until(cx, |cx| {
        shows(cx, item("finished", external)) && !shows(cx, item("finished", existing))
    });
    assert_eq!(
        window.read_with(cx, |window, cx| window.inbox().read(cx).unread()),
        1
    );
}

#[gpui::test]
fn the_forks_of_fork_thread_and_start_review_show_in_the_inbox_and_open(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("Done."));
    let origin = env.answered("Change the parser");
    let (window, cx) = env.open(cx);
    env.server.reply(answer("Here is the walkthrough."));

    let runtime = env.runtime().clone();
    let (fork, review) = env
        .tokio
        .block_on(env.host.spawn(async move {
            let fork = runtime.fork_thread(origin, None).await.unwrap();
            let (review, _) = runtime.start_review(origin).await.unwrap();
            (fork.id, review.id)
        }))
        .unwrap();
    open_inbox(&window, cx);
    until(cx, |cx| {
        shows(cx, item("fork", fork))
            && shows(cx, item("fork", review))
            && shows(cx, item("finished", review))
    });
    assert_eq!(labels(&window, fork, cx), [FORK_CREATED]);
    assert_eq!(labels(&window, review, cx), [TURN_FINISHED, FORK_CREATED]);

    click(cx, &item("fork", fork));
    until(cx, |cx| open_title(&window, cx) == Some(fork));
}

#[gpui::test]
fn the_threads_of_merge_and_create_merge_skill_show_as_subthreads(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("Done."));
    let origin = env.answered("Change the parser");
    let (window, cx) = env.open(cx);
    env.server.reply(answer("Could not land."));
    env.server.reply(answer("How should it work?"));

    let runtime = env.runtime().clone();
    let (land, skill) = env
        .tokio
        .block_on(env.host.spawn(async move {
            let land = runtime.land(origin, None).await.unwrap();
            let skill = runtime.create_merge_skill(origin).await.unwrap();
            (land.thread.id, skill.thread.id)
        }))
        .unwrap();
    open_inbox(&window, cx);
    until(cx, |cx| {
        shows(cx, item("fork", land)) && shows(cx, item("fork", skill))
    });

    for thread in [land, skill] {
        assert_eq!(
            labels(&window, thread, cx).last().map(String::as_str),
            Some(SUBTHREAD_CREATED)
        );
    }
}

const DAY: i64 = 24 * 60 * 60 * 1000;

/// The top of the element, to compare where two elements sit in the list.
fn top(cx: &mut VisualTestContext, selector: &str) -> gpui::Pixels {
    bounds(cx, selector.to_owned()).top()
}

#[gpui::test]
fn the_notifications_group_by_day_under_today_yesterday_and_older_headers(cx: &mut TestAppContext) {
    let tuesday: jiff::Zoned = "2026-11-24T12:00:00+00:00[UTC]".parse().unwrap();
    let clock = Arc::new(FixedClock::at(Timestamp::from_millis(
        tuesday.timestamp().as_millisecond(),
    )));
    let env = Env::with(|options| {
        options
            .with_clock(Arc::clone(&clock))
            .with_time_zone(tuesday.time_zone().clone())
    });
    // Two weeks before, a day before and today.
    env.server.reply(answer("Old."));
    let old = env.answered("Old");
    clock.advance(14 * DAY);
    env.server.reply(answer("Yesterday."));
    let yesterday = env.answered("Yesterday");
    clock.advance(DAY);
    env.server.reply(answer("Today."));
    let today = env.answered("Today");

    let (window, cx) = env.open(cx);
    open_inbox(&window, cx);
    until(cx, |cx| {
        shows(cx, item("finished", old)) && shows(cx, "inbox-group-today".to_owned())
    });
    assert!(shows(cx, "inbox-group-yesterday".to_owned()));
    assert!(shows(cx, "inbox-group-month-2026-11".to_owned()));
    assert!(top(cx, "inbox-group-today") < top(cx, &item("finished", today)));
    assert!(top(cx, &item("finished", today)) < top(cx, "inbox-group-yesterday"));
    assert!(top(cx, "inbox-group-yesterday") < top(cx, &item("finished", yesterday)));
    assert!(top(cx, &item("finished", yesterday)) < top(cx, "inbox-group-month-2026-11"));
    assert!(top(cx, "inbox-group-month-2026-11") < top(cx, &item("finished", old)));
    let sections = window.read_with(cx, |window, cx| {
        window
            .inbox()
            .read(cx)
            .sections()
            .into_iter()
            .map(|section| (section.label, section.items.len()))
            .collect::<Vec<_>>()
    });
    assert_eq!(
        sections,
        [
            ("Today".to_owned(), 1),
            ("Yesterday".to_owned(), 1),
            ("November".to_owned(), 1)
        ]
    );

    // Under "Unread", a day with nothing unread has no header.
    click(cx, &item("finished", yesterday));
    until(cx, |cx| open_title(&window, cx) == Some(yesterday));
    open_inbox(&window, cx);
    click(cx, "inbox-filter-unread");
    until(cx, |cx| shows(cx, "inbox-filter-unread-checked".to_owned()));
    assert!(!shows(cx, "inbox-group-yesterday".to_owned()));
    assert!(shows(cx, "inbox-group-today".to_owned()));
}

#[gpui::test]
fn mark_as_read_marks_only_the_selected_notification(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("One."));
    env.server.reply(answer("Two."));
    let older = env.answered("First");
    let newer = env.answered("Second");
    let (window, cx) = env.open(cx);
    open_inbox(&window, cx);
    until(cx, |cx| {
        shows(cx, item("finished", older)) && shows(cx, item("finished", newer))
    });

    // The newest is selected first; ↓ selects the next one.
    assert!(shows(cx, format!("{}-selected", item("finished", newer))));
    cx.simulate_keystrokes("down");
    until(cx, |cx| {
        shows(cx, format!("{}-selected", item("finished", older)))
    });
    assert!(!shows(cx, format!("{}-selected", item("finished", newer))));

    click(cx, "inbox-footer-mark-read");
    until(cx, |_| kept_read(&env, older));
    until(cx, |cx| {
        !shows(cx, format!("{}-unread", item("finished", older)))
    });
    assert!(!kept_read(&env, newer));
    assert!(shows(cx, format!("{}-unread", item("finished", newer))));
    assert!(shows(cx, "inbox-popover".to_owned()));
    assert_eq!(open_title(&window, cx), None);
    assert_eq!(
        window.read_with(cx, |window, cx| window.inbox().read(cx).unread()),
        1
    );
    // A read notification has nothing left to mark.
    assert!(shows(cx, "inbox-footer-mark-read-disabled".to_owned()));
}

#[gpui::test]
fn cmd_enter_opens_the_selected_notification(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("One."));
    env.server.reply(answer("Two."));
    let older = env.answered("First");
    let newer = env.answered("Second");
    let (window, cx) = env.open(cx);
    open_inbox(&window, cx);
    until(cx, |cx| {
        shows(cx, item("finished", older)) && shows(cx, item("finished", newer))
    });

    cx.simulate_keystrokes("down");
    until(cx, |cx| {
        shows(cx, format!("{}-selected", item("finished", older)))
    });
    cx.simulate_keystrokes("up");
    until(cx, |cx| {
        shows(cx, format!("{}-selected", item("finished", newer)))
    });
    cx.simulate_keystrokes("down");
    until(cx, |cx| {
        shows(cx, format!("{}-selected", item("finished", older)))
    });
    inbox_shortcut(cx, "enter");
    until(cx, |cx| open_title(&window, cx) == Some(older));
    until(cx, |cx| !shows(cx, "inbox-popover".to_owned()));
    until(cx, |_| kept_read(&env, older));
    assert!(!kept_read(&env, newer));

    // The footer's "Open" opens the selected one too.
    open_inbox(&window, cx);
    until(cx, |cx| {
        shows(cx, format!("{}-selected", item("finished", newer)))
    });
    click(cx, "inbox-footer-open");
    until(cx, |cx| open_title(&window, cx) == Some(newer));
}

#[gpui::test]
fn inbox_selection_wraps_and_scrolls_into_view(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("Oldest."));
    let oldest = env.answered("Oldest");
    for index in 0..16 {
        env.server.reply(answer("More."));
        env.answered(&format!("Notification {index}"));
    }
    let (window, cx) = env.open(cx);
    open_inbox(&window, cx);
    let row = item("finished", oldest);
    until(cx, |cx| shows(cx, row.clone()));
    let list = bounds(cx, "inbox-items".to_owned());
    assert!(bounds(cx, row.clone()).top() >= list.bottom());

    cx.simulate_keystrokes("up");
    let selected = format!("{row}-selected");
    until(cx, |cx| shows(cx, selected.clone()));
    let list = bounds(cx, "inbox-items".to_owned());
    let selected = bounds(cx, selected);
    assert!(selected.top() >= list.top());
    assert!(selected.bottom() <= list.bottom());
    inbox_shortcut(cx, "enter");
    until(cx, |cx| open_title(&window, cx) == Some(oldest));
}

#[gpui::test]
fn mark_as_read_reads_an_open_request_without_answering_it(cx: &mut TestAppContext) {
    let env = Env::new();
    fs::write(
        env.settings_file(),
        json!({ "workspace": { "new_thread_checkout": "isolated" } }).to_string(),
    )
    .unwrap();
    let (window, cx) = env.open(cx);
    env.server.reply(merge_call());
    env.server.reply(answer("Merged."));
    let handle = env.start("Merge it");
    let thread = handle.thread();
    open_inbox(&window, cx);
    until(cx, |cx| {
        shows(cx, format!("{}-selected", item("request", thread)))
    });
    assert!(shows(cx, format!("{}-unread", item("request", thread))));

    click(cx, "inbox-footer-mark-read");
    until(cx, |cx| {
        !shows(cx, format!("{}-unread", item("request", thread)))
    });
    assert!(shows(cx, item("request", thread)));
    assert!(shows(cx, "inbox-footer-mark-read-disabled".to_owned()));
    assert_eq!(
        window.read_with(cx, |window, cx| window.inbox().read(cx).unread()),
        0
    );
    assert!(!shows(cx, "inbox-mark-read-error".to_owned()));
    drop(handle);
}
