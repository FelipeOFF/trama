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

pub const TITLE: &str = "Audit retry handling";

pub fn db(env: &Env) -> Db {
    Db::open(
        &env.runtime().instance().database(),
        trama_core::SystemClock,
    )
    .unwrap()
}

/// A parent whose last turn spawned a native subagent, which ended its own turn as `child_end`
/// or, with `None`, still waits in the queue for a slot (#186).
pub fn spawned(env: &Env, child_end: impl Into<Option<TurnState>>) -> (ThreadId, ThreadId) {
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

pub fn click(cx: &mut VisualTestContext, selector: String) {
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

    crate::subagents::click_as_primary(cx, format!("subagent-activity-{child}"));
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

/// A reply of the agent that calls the tool once.
pub fn calling(name: &str, input: &serde_json::Value) -> crate::common::server::Reply {
    crate::common::server::Reply::sse(
        crate::common::anthropic::message_start("msg_1", 12)
            + &crate::common::tool_use_block(0, "toolu_1", name, input)
            + &crate::common::anthropic::message_end("tool_use", 3),
    )
}

#[gpui::test]
fn stop_subagent_on_the_card_stops_a_running_native_subagent(cx: &mut TestAppContext) {
    let env = Env::new();
    // The child's turn streams and hangs until it is stopped; the titles wait aside.
    env.server.side(
        |request| {
            crate::common::server::is_title_request(request)
                || String::from_utf8_lossy(&request.body).contains("## Subthread")
        },
        crate::common::hanging("Looking at the retries"),
    );
    env.server.reply(calling(
        "spawn_subthread",
        &json!({ "prompt": "Audit the retry handling.", "title": TITLE }),
    ));
    env.server.reply(answer("Delegated."));
    // The turn the report of the stopped child opens in the parent.
    env.server.reply(answer("Noted."));
    let parent = env.answered("Audit the retries");
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, parent, cx);
    let child = until_child(&view, cx);

    until(cx, |cx| {
        shows(cx, format!("subagent-state-{child}-running"))
    });
    click(cx, format!("stop-subagent-{child}"));

    until(cx, |cx| {
        shows(cx, format!("subagent-state-{child}-stopped"))
    });
    assert!(!shows(cx, format!("stop-subagent-{child}")));
    until(cx, |cx| {
        document(&view, cx).contains("Received a subthread report")
    });
    click(cx, format!("thread-children-{parent}"));
    until(cx, |cx| {
        shows(cx, format!("subagent-status-stopped-{child}"))
    });
}

#[gpui::test]
fn a_later_turn_waiting_for_a_slot_shows_queued_in_the_card_the_row_and_the_header(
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
    let view = open_thread(&window, parent, cx);
    until(cx, |cx| shows(cx, format!("subagent-state-{child}-done")));

    // A different database connection queues the child without sending an instance event.
    let mut db = db(&env);
    let version = db.thread(child).unwrap().mutation_version;
    let full = trama_db::SubagentLimits {
        per_thread: 1,
        total: 0,
    };
    let deferred = db
        .submit_subagent_prompt(
            (child, parent),
            vec![ContentBlock::Text {
                text: "Now check the timeouts.".to_owned(),
            }],
            &ModelRef::new("anthropic", "claude-opus-5-5"),
            (version, trama_core::LeaseOwnerId::new()),
            (full, Some(parent)),
        )
        .unwrap();
    assert!(matches!(deferred, trama_db::NativePrompt::Deferred(_)));
    until(cx, |cx| {
        cx.executor()
            .advance_clock(trama_app::sidebar::REREAD_INTERVAL);
        shows(cx, format!("subagent-status-queued-{child}"))
    });
    until(cx, |cx| shows(cx, format!("subagent-state-{child}-queued")));
    drop(view);
    open_thread(&window, child, cx);
    until(cx, |cx| shows(cx, format!("stop-subagent-header-{child}")));
}

#[gpui::test]
fn stop_subagent_in_the_header_stops_the_native_subagent(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.side(
        |request| {
            crate::common::server::is_title_request(request)
                || String::from_utf8_lossy(&request.body).contains("## Subthread")
        },
        crate::common::hanging("Looking at the retries"),
    );
    env.server.reply(calling(
        "spawn_subthread",
        &json!({ "prompt": "Audit the retry handling.", "title": TITLE }),
    ));
    env.server.reply(answer("Delegated."));
    env.server.reply(answer("Noted."));
    let parent = env.answered("Audit the retries");
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, parent, cx);
    let child = until_child(&view, cx);
    until(cx, |cx| {
        shows(cx, format!("subagent-state-{child}-running"))
    });
    click(cx, format!("thread-children-{parent}"));
    open_thread(&window, child, cx);
    until(cx, |cx| shows(cx, "subagent-header-controls".to_owned()));

    click(cx, format!("stop-subagent-header-{child}"));

    until(cx, |cx| !shows(cx, format!("stop-subagent-header-{child}")));
    let view = open_thread(&window, parent, cx);
    until(cx, |cx| {
        shows(cx, format!("subagent-state-{child}-stopped"))
    });
    until(cx, |cx| {
        document(&view, cx).contains("Received a subthread report")
    });
}

/// The native subagent whose card the parent's view shows.
pub fn until_child(
    view: &gpui::Entity<trama_app::ThreadView>,
    cx: &mut VisualTestContext,
) -> ThreadId {
    let mut found = None;
    until(cx, |cx| {
        found = view.read_with(cx, |view, cx| {
            view.store()
                .read(cx)
                .subagents()
                .into_iter()
                .find_map(|card| match card.key {
                    trama_app::transcript::SubagentKey::Thread(thread) => Some(thread),
                    trama_app::transcript::SubagentKey::Session(_) => None,
                })
        });
        found.is_some()
    });
    found.unwrap()
}

#[gpui::test]
fn a_message_from_another_agent_shows_its_text_beside_the_agent(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("Started."));
    let thread = env.answered("Look around");
    let sender = ThreadId::new();
    let mut db = db(&env);
    let version = db.thread(thread).unwrap().mutation_version;
    let (turn, _) = db
        .submit_prompt(
            thread,
            vec![ContentBlock::Text {
                text: format!(
                    "<agent-message from=\"Audit retry handling\" sender_id=\"{sender}\">\n\
                     Which branch holds the fix?\n</agent-message>"
                ),
            }],
            ModelRef::new("anthropic", "claude-opus-5-5"),
            version,
        )
        .unwrap()
        .turn()
        .unwrap();
    let version = db.thread(thread).unwrap().mutation_version;
    db.advance_turn(turn.id, TurnState::Streaming, None, version)
        .unwrap();
    let version = db.thread(thread).unwrap().mutation_version;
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

    let view = open_thread(&window, thread, cx);

    until(cx, |cx| {
        document(&view, cx).contains("Which branch holds the fix?")
    });
    assert!(!document(&view, cx).contains("<agent-message"));
    assert!(shows(cx, "agent-avatar".to_owned()));
}

/// A thread imported from the Delta with one turn: the person's message and the given blocks of
/// the assistant.
fn imported(
    db: &mut Db,
    checkout: trama_core::CheckoutId,
    id: &str,
    title: &str,
    answer: Vec<ContentBlock>,
) -> ThreadId {
    use trama_db::{ImportedSegment, ImportedThread, ImportedTurn};
    let at = trama_core::Timestamp::from_millis(1_764_000_000_000);
    let segment = |key: &str, role, content| ImportedSegment {
        key: key.to_owned(),
        role,
        content,
        created_at: at,
    };
    let thread = ImportedThread {
        source: "delta".to_owned(),
        source_id: id.to_owned(),
        checkout,
        primary: None,
        title: Some(title.to_owned()),
        archived: false,
        created_at: at,
        metadata: None,
        tag: None,
        turns: vec![ImportedTurn {
            model: ModelRef::new("custom-kimi", "kimi-for-coding"),
            state: TurnState::Completed {
                stop: StopReason::EndTurn,
            },
            started_at: at,
            finished_at: at,
            segments: vec![
                segment(
                    "u1",
                    Role::User,
                    vec![ContentBlock::Text {
                        text: "Audit the retries".to_owned(),
                    }],
                ),
                segment("a1", Role::Assistant, answer),
            ],
        }],
        additions: Vec::new(),
        read_only: None,
    };
    db.import_thread(&thread).unwrap().thread()
}

#[gpui::test]
fn an_imported_subagent_shows_below_its_parent_and_as_the_card_of_its_spawn(
    cx: &mut TestAppContext,
) {
    use trama_core::external::{ExternalBlock, ExternalToolCall};
    let env = Env::new();
    env.server.reply(answer("Hello."));
    let anchor = env.answered("Hello");
    let mut db = db(&env);
    let checkout = db.thread(anchor).unwrap().checkout_id;
    let done = ContentBlock::Text {
        text: "All paths back off.".to_owned(),
    };
    let child = imported(&mut db, checkout, "delta-child", TITLE, vec![done]);
    let mut spawn = ExternalToolCall::new("call-spawn");
    spawn.name = Some("spawn_subthread".to_owned());
    spawn.raw_output = Some(serde_json::Value::String(
        json!({
            "thread_id": child.to_string(),
            "url": format!("trama://thread/{child}"),
            "status": "started",
        })
        .to_string(),
    ));
    let parent = imported(
        &mut db,
        checkout,
        "delta-parent",
        "Delegate",
        vec![ContentBlock::External(ExternalBlock::ToolCall(spawn))],
    );
    let link = trama_db::ImportedLink::Subagent {
        profile: "worker".to_owned(),
    };
    db.link_imported_thread(child, parent, &link).unwrap();
    let (window, cx) = env.open(cx);

    click(cx, format!("thread-children-{parent}"));
    until(cx, |cx| shows(cx, format!("attached-subagent-{child}")));
    open_thread(&window, parent, cx);

    until(cx, |cx| shows(cx, format!("subagent-state-{child}-done")));
    assert!(shows(cx, format!("subagent-activity-{child}")));
    assert!(
        !shows(cx, format!("stop-subagent-{child}")),
        "the imported subagent has no live work to stop"
    );
}
