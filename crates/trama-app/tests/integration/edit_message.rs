//! Editing an earlier prompt in place (L17, #141), in the GPUI test context: typing in the prompt
//! shows the reference's warning, ⎋ leaves the transcript as it was, and sending removes the later
//! messages and opens a turn with the new text, after stopping the turn under way.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext};
use trama_app::{ThreadView, TramaWindow};
use trama_core::ThreadId;

use crate::common::{Env, answer, bounds, hanging, shows, until};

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

fn document(view: &Entity<ThreadView>, cx: &VisualTestContext) -> String {
    view.read_with(cx, |view, _| view.document().text.clone())
}

fn transcript(view: &Entity<ThreadView>, cx: &VisualTestContext) -> String {
    view.read_with(cx, ThreadView::transcript_text)
}

fn running(view: &Entity<ThreadView>, cx: &VisualTestContext) -> bool {
    view.read_with(cx, |view, cx| view.store().read(cx).is_running())
}

/// Puts the caret at the end of the transcript's prompt with the index, then types `text` there.
fn type_in_prompt(
    view: &Entity<ThreadView>,
    prompt: usize,
    text: &str,
    cx: &mut VisualTestContext,
) {
    let end = view.read_with(cx, |view, _| view.document().prompts[prompt].range.end);
    view.update_in(cx, |view, window, cx| view.move_caret_to(end, window, cx));
    cx.simulate_keystrokes("space");
    cx.simulate_input(text);
}

/// The messages of the fake provider's last turn request.
fn last_asked(env: &Env) -> String {
    env.server
        .requests()
        .iter()
        .rev()
        .find(|request| request.path.starts_with("/v1/messages"))
        .map(|request| request.json()["messages"].to_string())
        .unwrap_or_default()
}

/// A thread whose prompts "First" and "Second" were answered "One" and "Two".
fn two_turns(env: &Env) -> ThreadId {
    env.server.reply(answer("One"));
    let thread = env.answered("First");
    env.server.reply(answer("Two"));
    env.prompt(thread, "Second");
    thread
}

#[gpui::test]
fn typing_in_an_earlier_prompt_warns_and_escape_leaves_the_transcript_as_it_was(
    cx: &mut TestAppContext,
) {
    let env = Env::new();
    let thread = two_turns(&env);
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);
    until(cx, |cx| document(&view, cx).ends_with("Two"));
    let before = transcript(&view, cx);
    assert!(!shows(cx, "edit-warning".to_owned()));

    type_in_prompt(&view, 0, "please", cx);

    until(cx, |cx| shows(cx, "edit-warning".to_owned()));
    assert!(view.read_with(cx, ThreadView::shows_edit_warning));
    assert_eq!(
        view.read_with(cx, ThreadView::edited_text),
        Some("First please".to_owned())
    );
    assert!(transcript(&view, cx).starts_with("First please\n\nOne\n\nSecond"));
    assert!(shows(cx, "send-button-enabled".to_owned()));

    cx.simulate_keystrokes("escape");
    cx.run_until_parked();

    assert!(!shows(cx, "edit-warning".to_owned()));
    assert_eq!(view.read_with(cx, |view, _| view.edited_message()), None);
    assert_eq!(transcript(&view, cx), before);
    assert!(document(&view, cx).starts_with("First\n\nOne\n\nSecond"));
}

#[gpui::test]
fn sending_the_edit_removes_the_later_messages_and_opens_a_turn_with_the_new_text(
    cx: &mut TestAppContext,
) {
    let env = Env::new();
    let thread = two_turns(&env);
    env.server.reply(answer("Edited reply"));
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);
    until(cx, |cx| document(&view, cx).ends_with("Two"));

    type_in_prompt(&view, 0, "and only first", cx);
    cx.simulate_keystrokes(trama_app::composer_settings::send_keys());

    until(cx, |cx| {
        !running(&view, cx) && document(&view, cx) == "First and only first\n\nEdited reply"
    });
    assert!(!shows(cx, "edit-warning".to_owned()));
    let asked = last_asked(&env);
    assert!(asked.contains("First and only first"), "{asked}");
    assert!(!asked.contains("Second"), "{asked}");
    let runtime = env.runtime().clone();
    let turns = env
        .tokio
        .block_on(
            env.host
                .spawn(async move { runtime.transcript(thread).await.unwrap().turns.len() }),
        )
        .unwrap();
    assert_eq!(turns, 1);
}

#[gpui::test]
fn sending_an_edit_stops_the_turn_under_way_first(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("One"));
    let thread = env.answered("First");
    env.server.reply(hanging("Working on it"));
    env.server.reply(answer("Edited reply"));
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);
    cx.simulate_input("Second");
    cx.simulate_keystrokes(trama_app::composer_settings::send_keys());
    until(cx, |cx| document(&view, cx).contains("Working on"));

    type_in_prompt(&view, 0, "instead", cx);
    assert!(shows(cx, "edit-warning".to_owned()));
    cx.simulate_keystrokes(trama_app::composer_settings::send_keys());

    until(cx, |cx| {
        !running(&view, cx) && document(&view, cx) == "First instead\n\nEdited reply"
    });
    let asked = last_asked(&env);
    assert!(asked.contains("First instead"), "{asked}");
    assert!(!asked.contains("Working"), "{asked}");
}

#[gpui::test]
fn the_warning_stays_hidden_after_dont_show_this_again(cx: &mut TestAppContext) {
    let env = Env::new();
    let thread = two_turns(&env);
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);
    until(cx, |cx| document(&view, cx).ends_with("Two"));
    type_in_prompt(&view, 1, "now", cx);
    until(cx, |cx| {
        shows(cx, "dismiss-history-edit-warning".to_owned())
    });

    let dismiss = bounds(cx, "dismiss-history-edit-warning".to_owned()).center();
    cx.simulate_click(dismiss, Modifiers::none());
    cx.run_until_parked();
    assert!(!shows(cx, "edit-warning".to_owned()));
    assert!(view.read_with(cx, |view, _| view.edited_message().is_some()));

    cx.simulate_keystrokes("escape");
    type_in_prompt(&view, 0, "again", cx);
    cx.run_until_parked();
    assert!(view.read_with(cx, |view, _| view.edited_message().is_some()));
    assert!(!shows(cx, "edit-warning".to_owned()));
}

#[gpui::test]
fn an_edit_whose_prompt_changed_elsewhere_ends_with_the_reference_notice(cx: &mut TestAppContext) {
    let env = Env::new();
    let thread = two_turns(&env);
    env.server.reply(answer("Changed elsewhere"));
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);
    until(cx, |cx| document(&view, cx).ends_with("Two"));
    let first = view.read_with(cx, |view, _| view.document().prompts[0].message);
    type_in_prompt(&view, 1, "too", cx);
    assert!(view.read_with(cx, |view, _| view.edited_message().is_some()));

    let runtime = env.runtime().clone();
    let handle = env
        .tokio
        .block_on(env.host.spawn(async move {
            runtime
                .edit_message(thread, first, trama_runtime::Prompt::text("Elsewhere"))
                .await
                .unwrap()
                .started()
                .unwrap()
        }))
        .unwrap();
    env.finish(handle);

    until(cx, |cx| {
        view.read_with(cx, |view, _| view.edited_message().is_none())
    });
    until(cx, |cx| document(&view, cx).starts_with("Elsewhere"));
    assert_eq!(
        view.read_with(cx, |view, cx| view
            .store()
            .read(cx)
            .error()
            .map(str::to_owned)),
        Some(trama_app::thread_store::STALE_EDIT.to_owned())
    );
    assert!(shows(cx, "thread-error".to_owned()));
    assert!(!shows(cx, "edit-warning".to_owned()));
}
