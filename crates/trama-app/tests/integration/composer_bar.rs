//! The model and context controls of the composer bar (#151, L64) in the GPUI test context,
//! with the runtime inside the app over the fake provider.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use gpui::{Entity, Focusable as _, Modifiers, VisualTestContext};
use serde_json::json;
use trama_app::{ThreadView, TramaWindow};
use trama_core::ThreadId;

use crate::common::{Env, Reply, answer, anthropic, bounds, held, shows, tool_use_block, until};

/// Opens the thread from the sidebar and waits for its transcript.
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
    until(cx, |cx| shows(cx, selector.to_owned()));
    let at = bounds(cx, selector.to_owned()).center();
    cx.simulate_click(at, Modifiers::none());
}

/// The catalog with two models of Anthropic, of a million tokens of context each.
fn two_models(env: &Env) {
    env.server.always(
        "GET",
        "/v1/models",
        anthropic::listing(vec![
            anthropic::listed("claude-opus-5-5", 32_000),
            anthropic::listed("claude-haiku-4-5", 32_000),
        ]),
    );
}

/// An answer whose request read `input` tokens.
fn read(text: &str, input: u64) -> Reply {
    Reply::sse(
        anthropic::message_start("msg_1", input)
            + &anthropic::text_block(0, &[text])
            + &anthropic::message_end("end_turn", 3),
    )
}

fn used(view: &Entity<ThreadView>, cx: &VisualTestContext) -> Option<u64> {
    view.read_with(cx, |view, cx| {
        view.store()
            .read(cx)
            .context_usage()
            .and_then(|usage| usage.used)
    })
}

#[gpui::test]
fn tab_moves_focus_from_read_only_transcript_text(cx: &mut gpui::TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("Done."));
    let thread = env.answered("Check the build");
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);
    until(cx, |cx| {
        view.read_with(cx, ThreadView::transcript_text)
            .contains("Check the build")
    });
    let editor = view.read_with(cx, |view, _| view.editor().clone());
    let text = view.read_with(cx, ThreadView::transcript_text);
    let inside_prompt = text.find("Check the build").unwrap() + 3;
    for keys in ["tab", "shift-tab"] {
        view.update_in(cx, |view, window, cx| {
            view.move_caret_to(inside_prompt, window, cx);
            window.focus(&editor.focus_handle(cx), cx);
        });
        cx.update(gpui::Window::simulate_next_frame);
        cx.simulate_keystrokes(keys);
        assert!(
            cx.update(|window, cx| !editor.focus_handle(cx).is_focused(window)),
            "{keys} moves focus out of the read-only transcript"
        );
        assert!(!shows(cx, "edit-warning".to_owned()));
    }
}

#[gpui::test]
fn the_selector_lists_models_and_agents_and_the_next_turn_runs_on_the_chosen_one(
    cx: &mut gpui::TestAppContext,
) {
    let env = Env::new();
    two_models(&env);
    std::fs::write(
        env.runtime().instance().settings(),
        json!({"agents": {"claude-agent": {"enabled": true}}}).to_string(),
    )
    .unwrap();
    env.server.reply(answer("Done."));
    let thread = env.answered("Check the build");
    let other = env.without_project();
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);
    until(cx, |cx| {
        shows(cx, "model-selector-claude-opus-5-5".to_owned())
    });

    let loads = |cx: &VisualTestContext| {
        view.read_with(cx, |view, cx| view.store().read(cx).catalog_loads())
    };
    let before = loads(cx);
    cx.simulate_keystrokes("cmd-alt-/");
    // Opening reads the catalog, and again after the probe of the local servers: the rows move
    // when a read arrives, so the click waits for both.
    until(cx, |cx| loads(cx) >= before + 2);
    click(cx, "model-anthropic/claude-haiku-4-5");

    until(cx, |cx| {
        shows(cx, "model-selector-claude-haiku-4-5".to_owned())
    });
    assert!(!view.read_with(cx, |view, _| view.model_menu_open()));
    click(cx, "model-selector");
    assert!(shows(cx, "model-anthropic/claude-opus-5-5".to_owned()));
    // The Claude Agent is on, and the test has none: its source, under "Other Agents", tells why
    // it did not start.
    assert!(shows(cx, "model-group-agents".to_owned()));
    click(cx, "model-source-claude-agent");
    until(cx, |cx| {
        shows(cx, "model-source-failure-claude-agent".to_owned())
    });
    assert!(!shows(cx, "model-anthropic/claude-opus-5-5".to_owned()));
    click(cx, "model-selector");
    open_thread(&window, other, cx);
    let view = open_thread(&window, thread, cx);
    assert!(shows(cx, "model-selector-claude-haiku-4-5".to_owned()));
    env.server.reply(answer("Done again."));
    view.update_in(cx, |view, window, cx| {
        view.set_draft("Go on", window, cx);
        view.send(window, cx);
    });
    until(cx, |_| {
        env.server.requests().iter().any(|request| {
            request.path.starts_with("/v1/messages")
                && request.json()["model"] == "claude-haiku-4-5"
        })
    });
}

#[gpui::test]
fn the_saved_image_warning_appears_after_opening_the_thread(cx: &mut gpui::TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("Done."));
    let thread = env.answered("Check this image");
    let mut db = trama_db::Db::open(
        &env.runtime().instance().database(),
        trama_core::SystemClock,
    )
    .unwrap();
    let turn = db.load_transcript(thread).unwrap().turns[0].turn.id;
    assert!(db.record_images_not_sent(turn, 1).unwrap());
    drop(db);
    let other = env.without_project();
    let (window, cx) = env.open(cx);

    open_thread(&window, thread, cx);
    until(cx, |cx| shows(cx, "thread-notice".to_owned()));
    open_thread(&window, other, cx);
    until(cx, |cx| !shows(cx, "thread-notice".to_owned()));
    open_thread(&window, thread, cx);
    until(cx, |cx| shows(cx, "thread-notice".to_owned()));
}

#[gpui::test]
fn the_empty_context_breakdown_uses_the_selected_provider(cx: &mut gpui::TestAppContext) {
    let env = Env::new();
    let thread = env.without_project();
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);

    click(cx, "context-usage-trigger");
    click(cx, "context-breakdown-toggle");
    let definitions = "context-breakdown-Tool Definitions";
    until(cx, |cx| shows(cx, definitions.to_owned()));
    let store = view.read_with(cx, |view, _| view.store().clone());
    store.update(cx, |store, cx| {
        store.choose_model(
            trama_runtime::ModelSpec::new(trama_runtime::CLAUDE_AGENT, "default"),
            cx,
        );
    });
    until(cx, |cx| {
        shows(cx, "context-breakdown".to_owned()) && !shows(cx, definitions.to_owned())
    });
}

#[gpui::test]
fn the_ring_shows_the_last_request_and_compact_now_lowers_it(cx: &mut gpui::TestAppContext) {
    let env = Env::new();
    env.server.reply(read(&"word ".repeat(400), 300_000));
    let thread = env.answered("Explain the project");
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);

    until(cx, |cx| used(&view, cx) == Some(300_003));
    let share = view.read_with(cx, |view, cx| {
        trama_app::used_share(view.store().read(cx).context_usage().unwrap())
    });
    assert!(
        share.is_some_and(|share| (share - 0.3).abs() < 0.01),
        "{share:?}"
    );
    click(cx, "context-usage-trigger");
    assert!(shows(cx, "context-usage-numbers".to_owned()));
    assert!(!shows(cx, "context-breakdown".to_owned()));
    click(cx, "context-breakdown-toggle");
    until(cx, |cx| shows(cx, "context-breakdown".to_owned()));
    assert!(shows(cx, "context-breakdown-User Messages".to_owned()));
    assert!(
        !shows(cx, "context-breakdown-Compaction".to_owned()),
        "a category without bytes has no row"
    );
    assert!(view.read_with(cx, |view, _| view.shows_context_breakdown()));

    env.server
        .reply(answer("<summary>The project was explained.</summary>"));
    click(cx, "bottom-bar-compact-now");

    until(cx, |cx| {
        used(&view, cx).is_some_and(|used| used < 300_003)
            && !view.read_with(cx, |view, cx| view.store().read(cx).compacting())
    });
    let compaction = view.read_with(cx, |view, cx| {
        view.store()
            .read(cx)
            .context_usage()
            .unwrap()
            .breakdown
            .compaction
    });
    assert!(compaction > 0);
    assert!(!view.read_with(cx, |view, cx| view.store().read(cx).compacting()));
    click(cx, "bottom-bar-compact-now");
    until(cx, |cx| shows(cx, "thread-error".to_owned()));
    let error = view.read_with(cx, |view, cx| {
        view.store().read(cx).error().map(str::to_owned)
    });
    assert_eq!(
        error.as_deref(),
        Some("There are no messages available to compact.")
    );
}

#[gpui::test]
fn compact_now_during_a_turn_waits_for_it_to_end(cx: &mut gpui::TestAppContext) {
    let env = Env::new();
    env.server.reply(read(&"word ".repeat(400), 300_000));
    let thread = env.answered("Explain the project");
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);
    until(cx, |cx| used(&view, cx) == Some(300_003));
    let (reply, release) = held("More.");
    env.server.reply(reply);
    env.server
        .reply(answer("<summary>The project was explained.</summary>"));
    cx.simulate_input("And the tests?");
    cx.simulate_keystrokes(trama_app::composer_settings::send_keys());
    until(cx, |cx| {
        view.read_with(cx, |view, cx| view.store().read(cx).is_running())
    });

    view.update(cx, ThreadView::compact_now);

    assert!(view.read_with(cx, |view, cx| view.store().read(cx).compacting()));
    assert_eq!(
        view.read_with(cx, |view, cx| view
            .store()
            .read(cx)
            .error()
            .map(str::to_owned)),
        None
    );
    release.notify_one();
    // The summary request goes out once the turn ended, as the third request of the thread.
    until(cx, |cx| {
        !view.read_with(cx, |view, cx| view.store().read(cx).compacting())
            && env
                .server
                .requests()
                .iter()
                .filter(|request| request.path == "/v1/messages")
                .count()
                == 3
    });
    assert!(!view.read_with(cx, |view, cx| view.store().read(cx).is_running()));
    assert_eq!(
        view.read_with(cx, |view, cx| view
            .store()
            .read(cx)
            .error()
            .map(str::to_owned)),
        None
    );
}

#[gpui::test]
fn the_bar_has_no_runner_selector_until_the_remote_runner(cx: &mut gpui::TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("Done."));
    let thread = env.answered("Check the build");
    let (window, cx) = env.open(cx);
    open_thread(&window, thread, cx);
    until(cx, |cx| shows(cx, "context-usage-trigger".to_owned()));

    cx.simulate_keystrokes("cmd-alt-.");

    assert!(!shows(cx, "thread-runner-selector".to_owned()), "L64");
    assert!(!shows(cx, "runner-current-machine".to_owned()));
}

#[gpui::test]
fn typing_in_the_selector_filters_the_models_and_enter_chooses_the_first(
    cx: &mut gpui::TestAppContext,
) {
    let env = Env::new();
    two_models(&env);
    env.server.reply(answer("Done."));
    let thread = env.answered("Check the build");
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);
    until(cx, |cx| {
        shows(cx, "model-selector-claude-opus-5-5".to_owned())
    });

    cx.simulate_keystrokes("cmd-alt-/");
    until(cx, |cx| {
        shows(cx, "model-anthropic/claude-opus-5-5".to_owned())
            && shows(cx, "model-anthropic/claude-haiku-4-5".to_owned())
    });
    assert!(shows(cx, "model-source-anthropic".to_owned()));
    cx.simulate_input("HAIKU");
    until(cx, |cx| {
        !shows(cx, "model-anthropic/claude-opus-5-5".to_owned())
    });
    assert!(shows(cx, "model-anthropic/claude-haiku-4-5".to_owned()));
    assert!(shows(cx, "model-source-anthropic".to_owned()));
    // The Claude Agent is off: it is not a source.
    assert!(!shows(cx, "model-source-claude-agent".to_owned()));

    cx.simulate_keystrokes("enter");
    until(cx, |cx| {
        shows(cx, "model-selector-claude-haiku-4-5".to_owned())
    });
    assert!(!view.read_with(cx, |view, _| view.model_menu_open()));
    // The focus goes back to the composer.
    assert!(view.update_in(cx, |view, window, cx| {
        view.editor().focus_handle(cx).is_focused(window)
    }));

    cx.simulate_keystrokes("cmd-alt-/");
    until(cx, |cx| {
        shows(cx, "model-anthropic/claude-opus-5-5".to_owned())
    });
    cx.simulate_input("nothing like it");
    until(cx, |cx| shows(cx, "model-no-matches".to_owned()));
    assert!(!shows(cx, "model-section-models".to_owned()));
}

/// A call of the model to the tool.
fn call(id: &str, tool: &str, input: &serde_json::Value) -> Reply {
    Reply::sse(
        anthropic::message_start("msg_1", 10)
            + &tool_use_block(0, id, tool, input)
            + &anthropic::message_end("tool_use", 5),
    )
}

/// A thread whose model read a long file and then listed four folders, so the long result is old
/// enough for soft compaction.
fn worked(env: &Env) -> ThreadId {
    let line = format!("{}\n", "x".repeat(99));
    std::fs::write(env.project().join("big.txt"), line.repeat(130)).unwrap();
    env.server.reply(call(
        "toolu_read",
        "read_file",
        &json!({ "path": "big.txt" }),
    ));
    for list in 1..=4 {
        let folder = format!("folder{list}");
        std::fs::create_dir_all(env.project().join(&folder)).unwrap();
        env.server.reply(call(
            &format!("toolu_list_{list}"),
            "list_directory",
            &json!({ "path": folder }),
        ));
    }
    env.server.reply(read("Read it.", 300_000));
    env.answered("Read big.txt")
}

fn conversation_requests(env: &Env) -> usize {
    env.server
        .requests()
        .iter()
        .filter(|request| request.path == "/v1/messages")
        .count()
}

#[gpui::test]
fn the_menu_shows_the_bar_the_trigger_and_the_breakdown_by_tool(cx: &mut gpui::TestAppContext) {
    let env = Env::new();
    let thread = worked(&env);
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);
    until(cx, |cx| used(&view, cx).is_some());

    click(cx, "context-usage-trigger");

    for part in [
        "context-usage-bar",
        "context-usage-bar-fill",
        "context-usage-marker",
        "context-usage-numbers",
        "context-compact-at",
        "bottom-bar-compact-now",
        "bottom-bar-soft-compaction",
        "bottom-bar-auto-compaction-check",
    ] {
        assert!(shows(cx, part.to_owned()), "{part}");
    }
    let usage = view.read_with(cx, |view, cx| {
        view.store().read(cx).context_usage().cloned().unwrap()
    });
    assert_eq!(usage.compact_at, Some(750_000));
    assert_eq!(trama_app::trigger_share(&usage), Some(0.75));
    let rows = trama_app::breakdown_rows(&usage.breakdown);
    let names: Vec<&str> = rows.iter().map(|row| row.name.as_str()).collect();
    assert!(
        rows.windows(2).all(|pair| pair[0].bytes >= pair[1].bytes),
        "the largest first: {names:?}"
    );
    assert!(!names.contains(&"Compaction"), "{names:?}");
    let outputs = rows.iter().find(|row| row.name == "Tool Outputs").unwrap();
    let tools: Vec<&str> = outputs
        .tools
        .iter()
        .map(|tool| tool.name.as_str())
        .collect();
    assert_eq!(tools, ["read_file", "list_directory"]);
    let total: f32 = rows.iter().map(|row| row.share).sum();
    assert!((total - 1.).abs() < 0.001, "{total}");

    click(cx, "context-breakdown-toggle");

    until(cx, |cx| shows(cx, "context-breakdown".to_owned()));
    for part in [
        "context-breakdown-Tool Outputs",
        "context-breakdown-tool-read_file",
        "context-breakdown-tool-list_directory",
        "context-breakdown-User Messages",
        "context-usage-bar-Tool Outputs",
        "context-usage-bar-User Messages",
    ] {
        assert!(shows(cx, part.to_owned()), "{part}");
    }
    assert!(!shows(cx, "context-usage-bar-fill".to_owned()));
    assert_eq!(trama_app::byte_size(1_945), "1.9KB");
    assert_eq!(trama_app::byte_size(512), "512B");
    // Decimal, as the reference's breakdown, which formats with Zed's
    // `util::size::format_file_size(bytes, true)` (#180).
    assert_eq!(trama_app::byte_size(1_000), "1.0KB");
    assert_eq!(trama_app::byte_size(1_024), "1.0KB");
    assert_eq!(trama_app::byte_size(999), "999B");
    assert_eq!(trama_app::byte_size(999_999), "1000.0KB");
    assert_eq!(trama_app::byte_size(3_000_000), "3.0MB");
    assert_eq!(trama_app::percent(0.364), "36.4%");
}

#[gpui::test]
fn soft_and_automatic_compaction_are_modes_of_the_open_thread(cx: &mut gpui::TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("Hello."));
    let other = env.answered("Another thread");
    let thread = worked(&env);
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);
    until(cx, |cx| used(&view, cx).is_some());
    let usage = |view: &Entity<ThreadView>, cx: &VisualTestContext| {
        view.read_with(cx, |view, cx| {
            view.store()
                .read(cx)
                .context_usage()
                .map(|usage| (usage.soft, usage.automatic))
        })
    };
    let settings = || std::fs::read_to_string(env.settings_file()).unwrap_or_default();
    let kept = settings();
    let requests = conversation_requests(&env);

    click(cx, "context-usage-trigger");
    assert!(!shows(cx, "bottom-bar-soft-compaction-check".to_owned()));
    assert!(shows(cx, "bottom-bar-auto-compaction-check".to_owned()));
    // "Soft Compaction" turns the thread's mode on, as the reference's, without compacting now.
    click(cx, "bottom-bar-soft-compaction");
    until(cx, |cx| {
        shows(cx, "bottom-bar-soft-compaction-check".to_owned())
    });
    assert_eq!(usage(&view, cx), Some((true, true)));
    click(cx, "bottom-bar-auto-compaction");
    until(cx, |cx| {
        !shows(cx, "bottom-bar-auto-compaction-check".to_owned())
    });
    assert_eq!(usage(&view, cx), Some((true, false)));
    assert_eq!(conversation_requests(&env), requests, "no model request");
    assert_eq!(
        settings(),
        kept,
        "the thread keeps its modes, not the settings"
    );

    // The other thread keeps its own modes (#180).
    let other_view = open_thread(&window, other, cx);
    until(cx, |cx| usage(&other_view, cx) == Some((false, true)));
    click(cx, "context-usage-trigger");
    until(cx, |cx| {
        shows(cx, "bottom-bar-auto-compaction-check".to_owned())
    });
    assert!(!shows(cx, "bottom-bar-soft-compaction-check".to_owned()));

    let view = open_thread(&window, thread, cx);
    until(cx, |cx| usage(&view, cx) == Some((true, false)));
    click(cx, "context-usage-trigger");
    click(cx, "bottom-bar-soft-compaction");
    until(cx, |cx| {
        !shows(cx, "bottom-bar-soft-compaction-check".to_owned())
    });
    assert_eq!(usage(&view, cx), Some((false, false)));
}

#[gpui::test]
fn a_source_that_failed_tells_why_and_retry_checks_the_agent_again(cx: &mut gpui::TestAppContext) {
    let env = Env::new();
    let directory = env.project().join(".trama");
    std::fs::create_dir(&directory).unwrap();
    std::fs::write(
        directory.join("settings.json"),
        json!({"agents": {"claude-agent": {"enabled": true}}}).to_string(),
    )
    .unwrap();
    env.server.reply(answer("Done."));
    let thread = env.answered("Check the build");
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);
    until(cx, |cx| {
        shows(cx, "model-selector-claude-opus-5-5".to_owned())
    });
    let claude = |env: &Env| {
        env.runtime()
            .agent_states()
            .unwrap()
            .into_iter()
            .find(|agent| agent.id == "claude-agent")
            .unwrap()
    };
    assert_eq!(claude(&env).login, trama_runtime::LoginState::Unchecked);

    click(cx, "model-selector");
    click(cx, "model-source-claude-agent");
    until(cx, |cx| {
        shows(cx, "model-source-failure-claude-agent".to_owned())
    });
    let loads = |cx: &VisualTestContext| {
        view.read_with(cx, |view, cx| view.store().read(cx).catalog_loads())
    };
    let before = loads(cx);
    let retry = bounds(cx, "model-source-retry-claude-agent".to_owned()).center();
    cx.simulate_click(retry, Modifiers::none());
    cx.simulate_click(retry, Modifiers::none());
    // The agent of this test fails at once, so the retry may end before the next frame: the
    // "retrying" state is not waited for here, only its outcome below.

    // Only "Retry" checks the agent: the test runs no detection.
    until(cx, |_| {
        matches!(claude(&env).login, trama_runtime::LoginState::Failed { .. })
    });
    until(cx, |cx| {
        loads(cx) > before && shows(cx, "model-source-retry-claude-agent".to_owned())
    });
}

/// The fake Claude Agent's process that starts and never lists its models: it offers the
/// options of a new session and does not answer `session/options`.
fn never_lists_its_models() -> Vec<serde_json::Value> {
    vec![
        json!({"expect": "initialize"}),
        json!({"reply": {
            "protocolVersion": 2,
            "info": {"name": "@agentclientprotocol/claude-agent-acp", "version": "0.107.0"},
            "capabilities": {"session": {"options": {}}},
        }}),
        json!({"expect": "session/options"}),
    ]
}

#[gpui::test]
fn a_source_that_does_not_answer_fails_after_its_timeout_while_the_others_are_listed(
    cx: &mut gpui::TestAppContext,
) {
    let agent = crate::common::agent::FakeAgent::launches(vec![
        never_lists_its_models(),
        never_lists_its_models(),
        never_lists_its_models(),
        never_lists_its_models(),
    ]);
    let env = Env::with_agent(&agent);
    two_models(&env);
    let file = env.runtime().instance().settings();
    let mut settings: serde_json::Value = std::fs::read_to_string(&file)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_else(|| json!({}));
    settings["model_picker"] = json!({"load_timeout": 2});
    std::fs::write(&file, settings.to_string()).unwrap();
    env.server.reply(answer("Done."));
    let thread = env.answered("Check the build");
    let (window, cx) = env.open(cx);
    let _view = open_thread(&window, thread, cx);
    until(cx, |cx| {
        shows(cx, "model-selector-claude-opus-5-5".to_owned())
    });

    click(cx, "model-selector");

    until(cx, |cx| shows(cx, "model-source-anthropic".to_owned()));
    assert!(shows(cx, "model-source-claude-agent".to_owned()));
    click(cx, "model-source-claude-agent");
    until(cx, |cx| {
        shows(cx, "model-source-failure-claude-agent".to_owned())
    });
    assert!(shows(cx, "model-source-retry-claude-agent".to_owned()));
    click(cx, "model-source-anthropic");
    until(cx, |cx| {
        shows(cx, "model-anthropic/claude-haiku-4-5".to_owned())
    });
}
