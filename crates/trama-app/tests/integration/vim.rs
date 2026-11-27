//! The composer's Vim mode (#154, L38) in the GPUI test context: with `vim_mode` on, the composer
//! opens in normal mode and takes Zed's Vim keymap, ⌘↩ still sends and ⎋ in normal mode still
//! cancels the turn; with it off, the composer types as always.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext};
use trama_app::{ThreadView, TramaWindow};
use trama_core::{ThreadId, TurnState};

use crate::common::{Env, answer, bounds, hanging, until};

/// An instance whose settings file holds `settings`.
fn env_with(settings: &str) -> Env {
    let env = Env::new();
    std::fs::create_dir_all(env.runtime().instance().dir()).unwrap();
    std::fs::write(env.settings_file(), settings).unwrap();
    env
}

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

fn draft(view: &Entity<ThreadView>, cx: &VisualTestContext) -> String {
    view.read_with(cx, ThreadView::draft_text)
}

fn mode(view: &Entity<ThreadView>, cx: &mut VisualTestContext) -> Option<String> {
    view.update_in(cx, |view, window, cx| view.vim_mode(window, cx))
}

fn running(view: &Entity<ThreadView>, cx: &VisualTestContext) -> bool {
    view.read_with(cx, |view, cx| view.store().read(cx).is_running())
}

fn document(view: &Entity<ThreadView>, cx: &VisualTestContext) -> String {
    view.read_with(cx, |view, _| view.document().text.clone())
}

fn asked(env: &Env, text: &str) -> bool {
    env.server.requests().iter().any(|request| {
        request.path.starts_with("/v1/messages")
            && request.json()["messages"]
                .as_array()
                .and_then(|messages| messages.last())
                .is_some_and(|message| message.to_string().contains(text))
    })
}

fn last_state(env: &Env, thread: ThreadId) -> TurnState {
    let runtime = env.runtime().clone();
    env.tokio
        .block_on(env.host.spawn(async move {
            let transcript = runtime.transcript(thread).await.unwrap();
            transcript.turns.last().unwrap().turn.state.clone()
        }))
        .unwrap()
}

#[gpui::test]
fn with_vim_mode_on_the_composer_opens_in_normal_mode_and_takes_motions_operators_and_insert_keys(
    cx: &mut TestAppContext,
) {
    let env = env_with(r#"{ "vim_mode": true }"#);
    env.server.reply(answer("First answer."));
    let thread = env.answered("First");
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);

    assert_eq!(mode(&view, cx).as_deref(), Some("normal"));
    cx.simulate_keystrokes("x d d");
    assert_eq!(draft(&view, cx), "");

    cx.simulate_keystrokes("i");
    assert_eq!(mode(&view, cx).as_deref(), Some("insert"));
    cx.simulate_input("hello world");
    cx.simulate_keystrokes("escape");
    assert_eq!(mode(&view, cx).as_deref(), Some("normal"));
    assert_eq!(draft(&view, cx), "hello world");

    cx.simulate_keystrokes("0 d w");
    assert_eq!(draft(&view, cx), "world");

    cx.simulate_keystrokes("$ a");
    cx.simulate_input("!");
    cx.simulate_keystrokes("escape o");
    cx.simulate_input("next");
    cx.simulate_keystrokes("escape");
    assert_eq!(draft(&view, cx), "world!\nnext");

    cx.simulate_keystrokes("k 0 c w");
    cx.simulate_input("earth");
    cx.simulate_keystrokes("escape");
    assert_eq!(draft(&view, cx), "earth!\nnext");
}

#[gpui::test]
fn cmd_enter_still_sends_in_vim_mode_from_normal_and_from_insert_mode(cx: &mut TestAppContext) {
    let env = env_with(r#"{ "vim_mode": true }"#);
    env.server.reply(answer("First answer."));
    let thread = env.answered("First");
    env.server.reply(answer("Second answer."));
    env.server.reply(answer("Third answer."));
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);

    cx.simulate_keystrokes("i");
    cx.simulate_input("Second");
    cx.simulate_keystrokes("escape");
    assert_eq!(mode(&view, cx).as_deref(), Some("normal"));
    cx.simulate_keystrokes(trama_app::composer_settings::send_keys());
    until(cx, |cx| document(&view, cx).ends_with("Second answer."));
    assert_eq!(draft(&view, cx), "");
    assert!(asked(&env, "Second"));

    cx.simulate_keystrokes("i");
    cx.simulate_input("Third");
    assert_eq!(mode(&view, cx).as_deref(), Some("insert"));
    cx.simulate_keystrokes(trama_app::composer_settings::send_keys());
    until(cx, |cx| document(&view, cx).ends_with("Third answer."));
    assert_eq!(draft(&view, cx), "");
    assert!(asked(&env, "Third"));
}

#[gpui::test]
fn in_vim_mode_escape_leaves_insert_mode_first_and_cancels_the_turn_from_normal_mode(
    cx: &mut TestAppContext,
) {
    let env = env_with(r#"{ "vim_mode": true }"#);
    env.server.reply(answer("First answer."));
    let thread = env.answered("First");
    env.server.reply(hanging("Working on it"));
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);

    cx.simulate_keystrokes("i");
    cx.simulate_input("Second");
    cx.simulate_keystrokes(trama_app::composer_settings::send_keys());
    until(cx, |cx| document(&view, cx).contains("Working on"));

    cx.simulate_keystrokes("escape");
    assert_eq!(mode(&view, cx).as_deref(), Some("normal"));
    assert!(running(&view, cx));

    cx.simulate_keystrokes("escape");
    until(cx, |cx| !running(&view, cx));
    assert_eq!(last_state(&env, thread), TurnState::Cancelled);
}

#[gpui::test]
fn with_vim_mode_off_the_composer_types_as_always(cx: &mut TestAppContext) {
    let env = env_with(r#"{ "vim_mode": false }"#);
    env.server.reply(answer("First answer."));
    let thread = env.answered("First");
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);

    assert_eq!(mode(&view, cx), None);
    cx.simulate_keystrokes("i d w");
    assert_eq!(draft(&view, cx), "idw");
}

#[gpui::test]
fn without_the_setting_vim_mode_is_off(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("First answer."));
    let thread = env.answered("First");
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);

    assert_eq!(mode(&view, cx), None);
    cx.simulate_keystrokes("x");
    assert_eq!(draft(&view, cx), "x");
}

#[gpui::test]
fn a_settings_file_that_does_not_hold_valid_settings_leaves_vim_mode_off(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("First answer."));
    let thread = env.answered("First");
    std::fs::write(env.settings_file(), r#"{ "vim_mode": "yes" }"#).unwrap();
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);

    assert_eq!(mode(&view, cx), None);
    cx.simulate_keystrokes("x");
    assert_eq!(draft(&view, cx), "x");
}
