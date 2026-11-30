//! The native subagents of the Trama agent in the interface (#184): the child a `spawn_subthread`
//! started shows below its parent with the robot, as the external agent's subagent (#169), and as
//! a card in the parent's transcript, with the state its thread has, which opens it. Its own
//! thread is the person's to continue: the composer stays open.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use gpui::{Modifiers, TestAppContext, VisualTestContext};
use serde_json::json;
use trama_core::{ContentBlock, ModelRef, Role, StopReason, ThreadId, TurnState};
use trama_db::Db;

use crate::common::{Env, answer, bounds, document, open_thread, shows, until};

const TITLE: &str = "Audit retry handling";

fn db(env: &Env) -> Db {
    Db::open(
        &env.runtime().instance().database(),
        trama_core::SystemClock,
    )
    .unwrap()
}

/// A parent whose last turn spawned a native subagent, which ended its own turn as `child_end`
/// or, with `None`, still waits in the queue for a slot (#186).
fn spawned(env: &Env, child_end: impl Into<Option<TurnState>>) -> (ThreadId, ThreadId) {
    let child_end = child_end.into();
    env.server.reply(answer("Delegating."));
    let parent = env.answered("Audit the retries");
    let mut db = db(env);
    let version = db.thread(parent).unwrap().mutation_version;
    let child = db
        .create_native_child(parent, "worker", false, Some(TITLE), version, None)
        .unwrap()
        .id;
    let model = ModelRef::new("anthropic", "claude-opus-5-5");
    let version = db.thread(parent).unwrap().mutation_version;
    let (turn, _) = db
        .submit_prompt(
            parent,
            vec![ContentBlock::Text {
                text: "Delegate it".to_owned(),
            }],
            model.clone(),
            version,
        )
        .unwrap()
        .turn()
        .unwrap();
    let version = db.thread(parent).unwrap().mutation_version;
    db.advance_turn(turn.id, TurnState::Streaming, None, version)
        .unwrap();
    let version = db.thread(parent).unwrap().mutation_version;
    db.append_message(
        turn.id,
        Role::Assistant,
        vec![
            ContentBlock::ToolUse {
                id: "toolu_1".to_owned(),
                name: "spawn_subthread".to_owned(),
                input: json!({ "prompt": "Audit the retry handling.", "title": TITLE }),
            },
            ContentBlock::ToolUse {
                id: "toolu_2".to_owned(),
                name: "read_file".to_owned(),
                input: json!({ "path": "status.json" }),
            },
        ],
        version,
    )
    .unwrap();
    let result = json!({
        "thread_id": child.to_string(),
        "url": format!("trama://thread/{child}"),
        "status": if child_end.is_some() { "started" } else { "queued" },
    });
    let version = db.thread(parent).unwrap().mutation_version;
    db.append_message(
        turn.id,
        Role::User,
        vec![
            ContentBlock::ToolResult {
                tool_use_id: "toolu_1".to_owned(),
                content: format!("{result}\n\nA machine notice"),
                is_error: false,
            },
            ContentBlock::ToolResult {
                tool_use_id: "toolu_2".to_owned(),
                content: json!({
                    "thread_id": parent.to_string(),
                    "url": format!("trama://thread/{parent}"),
                    "status": "started",
                })
                .to_string(),
                is_error: false,
            },
        ],
        version,
    )
    .unwrap();
    let version = db.thread(parent).unwrap().mutation_version;
    db.close_turn(
        turn.id,
        None,
        TurnState::Completed {
            stop: StopReason::EndTurn,
        },
        None,
        version,
    )
    .unwrap();
    let Some(child_end) = child_end else {
        return (parent, child);
    };
    let version = db.thread(child).unwrap().mutation_version;
    let turn = db.start_child_turn(child, &model, version).unwrap();
    let version = db.thread(child).unwrap().mutation_version;
    db.close_turn(turn.id, None, child_end, None, version)
        .unwrap();
    (parent, child)
}

fn click(cx: &mut VisualTestContext, selector: String) {
    let at = bounds(cx, selector).center();
    cx.simulate_click(at, Modifiers::none());
    cx.run_until_parked();
}

#[gpui::test]
fn a_native_subagent_shows_below_its_parent_and_as_a_card_that_opens_its_thread(
    cx: &mut TestAppContext,
) {
    let env = Env::new();
    let (parent, child) = spawned(
        &env,
        TurnState::Completed {
            stop: StopReason::EndTurn,
        },
    );
    let (window, cx) = env.open(cx);

    click(cx, format!("thread-children-{parent}"));
    until(cx, |cx| shows(cx, format!("attached-subagent-{child}")));
    assert!(shows(cx, format!("subagent-guide-{child}")));

    open_thread(&window, parent, cx);
    until(cx, |cx| shows(cx, format!("subagent-state-{child}-done")));
    assert!(shows(cx, format!("subagent-activity-{child}")));
    assert!(
        !shows(cx, format!("stop-subagent-{child}")),
        "a finished subagent has nothing to stop"
    );
    let view = window.read_with(cx, |window, _| window.thread_view().cloned().unwrap());
    let titles: Vec<String> = view.read_with(cx, |view, cx| {
        view.store()
            .read(cx)
            .subagents()
            .into_iter()
            .map(|card| card.title)
            .collect()
    });
    assert_eq!(titles, [TITLE]);

    click(cx, format!("subagent-activity-{child}"));
    until(cx, |cx| {
        window.read_with(cx, |window, cx| {
            window
                .thread_view()
                .is_some_and(|view| view.read(cx).store().read(cx).thread() == child)
        })
    });
    until(cx, |cx| shows(cx, "parent-thread-navigation".to_owned()));
    assert!(
        !shows(cx, "subagent-read-only".to_owned()),
        "the person can continue a native subagent's thread"
    );
    let view = window.read_with(cx, |window, _| window.thread_view().cloned().unwrap());
    assert_eq!(
        view.read_with(cx, |view, cx| view.store().read(cx).subagent_parent()),
        None
    );
}

#[gpui::test]
fn the_card_of_a_native_subagent_says_it_failed(cx: &mut TestAppContext) {
    let env = Env::new();
    let (parent, child) = spawned(
        &env,
        TurnState::Failed {
            category: trama_core::FailureCategory::Internal,
            message: "the isolated checkout of the subthread could not be made".to_owned(),
            resume_at: None,
        },
    );
    let (window, cx) = env.open(cx);

    open_thread(&window, parent, cx);

    until(cx, |cx| shows(cx, format!("subagent-state-{child}-failed")));
}

#[gpui::test]
fn the_report_of_a_native_subagent_shows_as_one_line_in_the_parent(cx: &mut TestAppContext) {
    let env = Env::new();
    let (parent, child) = spawned(
        &env,
        TurnState::Completed {
            stop: StopReason::EndTurn,
        },
    );
    let report = format!(
        "<subagent-completion from=\"{child}\" status=\"completed\">\nAll paths back off.\n\
         </subagent-completion>"
    );
    let mut db = db(&env);
    let version = db.thread(parent).unwrap().mutation_version;
    let (turn, _) = db
        .submit_prompt(
            parent,
            vec![ContentBlock::Text { text: report }],
            ModelRef::new("anthropic", "claude-opus-5-5"),
            version,
        )
        .unwrap()
        .turn()
        .unwrap();
    let version = db.thread(parent).unwrap().mutation_version;
    db.advance_turn(turn.id, TurnState::Streaming, None, version)
        .unwrap();
    let version = db.thread(parent).unwrap().mutation_version;
    db.close_turn(
        turn.id,
        None,
        TurnState::Completed {
            stop: StopReason::EndTurn,
        },
        None,
        version,
    )
    .unwrap();
    let (window, cx) = env.open(cx);

    let view = open_thread(&window, parent, cx);

    until(cx, |cx| {
        document(&view, cx).contains("Received a subthread report")
    });
    assert!(!document(&view, cx).contains("<subagent-completion"));
}

#[gpui::test]
fn a_native_subagent_waiting_for_a_slot_shows_queued_in_its_card_and_row(cx: &mut TestAppContext) {
    let env = Env::new();
    let (parent, child) = spawned(&env, None::<TurnState>);
    let (window, cx) = env.open(cx);

    click(cx, format!("thread-children-{parent}"));
    until(cx, |cx| {
        shows(cx, format!("subagent-status-queued-{child}"))
    });
    assert!(shows(cx, format!("subagent-icon-queued-{child}")));

    open_thread(&window, parent, cx);
    until(cx, |cx| shows(cx, format!("subagent-state-{child}-queued")));
}
