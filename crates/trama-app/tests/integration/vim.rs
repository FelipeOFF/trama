//! The composer's Vim mode (#154, L38) in the GPUI test context: with `vim_mode` on, the composer
//! opens in normal mode and takes Zed's Vim keymap, ⌘↩ still sends and ⎋ in normal mode still
//! cancels the turn; with it off, the composer types as always. `/` and `?` search the composer
//! forward and backward, and `n` and `N` repeat the search (#160).

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use gpui::{Entity, TestAppContext, VisualTestContext};
use trama_app::ThreadView;
use trama_core::{ThreadId, TurnState};

use crate::common::{
    Env, answer, asked, document, draft, hanging, open_thread, running, shows, until,
};

/// An instance whose settings file holds `settings`.
fn env_with(settings: &str) -> Env {
    let env = Env::new();
    std::fs::create_dir_all(env.runtime().instance().dir()).unwrap();
    std::fs::write(env.settings_file(), settings).unwrap();
    env
}

fn mode(view: &Entity<ThreadView>, cx: &mut VisualTestContext) -> Option<String> {
    view.update_in(cx, |view, window, cx| view.vim_mode(window, cx))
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
fn moving_in_an_earlier_prompt_only_starts_editing_when_text_is_typed_in_insert_mode(
    cx: &mut TestAppContext,
) {
    let env = env_with(r#"{ "vim_mode": true }"#);
    env.server.reply(answer("First answer."));
    let thread = env.answered("Hello world");
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);
    let start = view.read_with(cx, |view, _| view.document().prompts[0].range.start);
    view.update_in(cx, |view, window, cx| view.move_caret_to(start, window, cx));

    cx.simulate_keystrokes("w");
    assert!(!view.read_with(cx, ThreadView::shows_edit_warning));
    cx.simulate_keystrokes("i");
    assert!(!view.read_with(cx, ThreadView::shows_edit_warning));

    cx.simulate_input("wide ");
    assert!(view.read_with(cx, ThreadView::shows_edit_warning));
    assert_eq!(
        view.read_with(cx, ThreadView::edited_text).as_deref(),
        Some("Hello wide world")
    );
}

#[gpui::test]
fn vim_pane_shortcuts_do_not_wait_for_more_keys_outside_the_composer(cx: &mut TestAppContext) {
    let env = env_with(r#"{ "vim_mode": true }"#);
    let (window, cx) = env.open(cx);

    cx.simulate_keystrokes("g");
    window.update_in(cx, |_, window, _| {
        assert!(!window.has_pending_keystrokes());
    });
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

#[gpui::test]
fn slash_and_question_mark_search_the_composer_and_n_repeats_the_search(cx: &mut TestAppContext) {
    let env = env_with(r#"{ "vim_mode": true }"#);
    env.server.reply(answer("First answer."));
    let thread = env.answered("First");
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);
    cx.simulate_keystrokes("i");
    cx.simulate_input("abc xyz abc abc");
    cx.simulate_keystrokes("escape 0");

    cx.simulate_keystrokes("/");
    assert!(shows(cx, "vim-search-forward".to_owned()));
    cx.simulate_input("xyz");
    cx.simulate_keystrokes(trama_app::composer_settings::send_keys());
    cx.simulate_keystrokes(trama_app::composer_settings::fork_keys());
    assert_eq!(draft(&view, cx), "abc xyz abc abc");
    assert!(shows(cx, "vim-search-forward".to_owned()));
    cx.simulate_keystrokes("enter");
    assert!(!shows(cx, "vim-search-forward".to_owned()));
    assert_eq!(mode(&view, cx).as_deref(), Some("normal"));
    cx.simulate_keystrokes("x");
    assert_eq!(draft(&view, cx), "abc yz abc abc");

    // Backward from the "y", to the "abc" before it, whatever the case.
    cx.simulate_keystrokes("?");
    assert!(shows(cx, "vim-search-backward".to_owned()));
    cx.simulate_input("ABC");
    cx.simulate_keystrokes("enter");
    cx.simulate_keystrokes("x");
    assert_eq!(draft(&view, cx), "bc yz abc abc");

    // `n` searches backward again, and wraps past the start to the last "abc".
    cx.simulate_keystrokes("n x");
    assert_eq!(draft(&view, cx), "bc yz abc bc");
    // `N` searches the other way.
    cx.simulate_keystrokes("0 N x");
    assert_eq!(draft(&view, cx), "bc yz bc bc");

    // A forward search with an empty query keeps the pattern but changes `n` to forward.
    cx.simulate_keystrokes("0 ?");
    cx.simulate_input("bc");
    cx.simulate_keystrokes("enter / enter n x");
    assert_eq!(draft(&view, cx), "bc yz c bc");
}

#[gpui::test]
fn escape_closes_the_search_and_a_query_with_no_match_leaves_the_caret(cx: &mut TestAppContext) {
    let env = env_with(r#"{ "vim_mode": true }"#);
    env.server.reply(answer("First answer."));
    let thread = env.answered("First");
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);
    cx.simulate_keystrokes("i");
    cx.simulate_input("abc xyz");
    cx.simulate_keystrokes("escape 0");

    cx.simulate_keystrokes("/");
    cx.simulate_input("xyz");
    cx.simulate_keystrokes("escape");
    assert!(!shows(cx, "vim-search-forward".to_owned()));
    assert_eq!(mode(&view, cx).as_deref(), Some("normal"));
    cx.simulate_keystrokes("x");
    assert_eq!(draft(&view, cx), "bc xyz");

    cx.simulate_keystrokes("/");
    cx.simulate_input("nothing");
    cx.simulate_keystrokes("enter");
    assert!(shows(cx, "vim-search-not-found".to_owned()));
    cx.simulate_keystrokes("x");
    assert_eq!(draft(&view, cx), "c xyz");
    // An empty query searches the last one again.
    cx.simulate_keystrokes("/ enter");
    assert!(shows(cx, "vim-search-not-found".to_owned()));
}

#[gpui::test]
fn disabling_vim_returns_search_focus_to_the_composer(cx: &mut TestAppContext) {
    let env = env_with(r#"{ "vim_mode": true }"#);
    env.server.reply(answer("First answer."));
    let thread = env.answered("First");
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);
    cx.simulate_keystrokes("/");
    assert!(shows(cx, "vim-search-forward".to_owned()));

    std::fs::write(env.settings_file(), r#"{ "vim_mode": false }"#).unwrap();
    until(cx, |cx| mode(&view, cx).is_none());

    assert!(!shows(cx, "vim-search-forward".to_owned()));
    cx.simulate_input("back in the composer");
    assert_eq!(draft(&view, cx), "back in the composer");
}
