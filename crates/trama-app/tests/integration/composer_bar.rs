//! The model and context controls of the composer bar (#151, L64) in the GPUI test context,
//! with the runtime inside the app over the fake provider.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use gpui::{Entity, Focusable as _, Modifiers, VisualTestContext};
use trama_app::{ThreadView, TramaWindow};
use trama_core::ThreadId;

use crate::common::{Env, Reply, answer, anthropic, bounds, held, shows, until};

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
fn the_selector_lists_models_and_agents_and_the_next_turn_runs_on_the_chosen_one(
    cx: &mut gpui::TestAppContext,
) {
    let env = Env::new();
    two_models(&env);
    env.server.reply(answer("Done."));
    let thread = env.answered("Check the build");
    let other = env.without_project();
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);
    until(cx, |cx| {
        shows(cx, "model-selector-claude-opus-5-5".to_owned())
    });

    cx.simulate_keystrokes("cmd-alt-/");
    click(cx, "model-anthropic/claude-haiku-4-5");

    until(cx, |cx| {
        shows(cx, "model-selector-claude-haiku-4-5".to_owned())
    });
    assert!(!view.read_with(cx, |view, _| view.model_menu_open()));
    click(cx, "model-selector");
    // The test has no Claude Agent: the selector lists it with why it did not start.
    until(cx, |cx| {
        shows(cx, "model-source-failure-claude-agent".to_owned())
    });
    assert!(shows(cx, "model-anthropic/claude-opus-5-5".to_owned()));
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
    assert!(shows(cx, "context-usage-description".to_owned()));
    assert!(!shows(cx, "context-breakdown".to_owned()));
    click(cx, "context-breakdown-toggle");
    until(cx, |cx| shows(cx, "context-breakdown".to_owned()));
    assert!(shows(cx, "context-breakdown-User Messages".to_owned()));
    assert!(shows(cx, "context-breakdown-Compaction".to_owned()));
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
    // A source without a match has no header.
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
    assert!(!shows(cx, "model-source-anthropic".to_owned()));
}
