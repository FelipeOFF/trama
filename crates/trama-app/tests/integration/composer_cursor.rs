//! The caret of the composer (#237): a new thread draws the caret where the person types, however
//! it was created and whatever thread or subthread tab was open before.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use gpui::{Entity, Focusable as _, Modifiers, TestAppContext, VisualTestContext};
use trama_app::{ThreadView, TramaWindow};
use trama_core::{StopReason, ThreadId, TurnState};

use crate::common::{Env, bounds, open_thread, shows, until};
use crate::native_subagents::spawned;

/// The thread the main column shows.
fn primary(window: &Entity<TramaWindow>, cx: &VisualTestContext) -> Option<ThreadId> {
    window.read_with(cx, |window, cx| {
        window
            .thread_view()
            .map(|view| view.read(cx).store().read(cx).thread())
    })
}

/// Waits for the main column to show a thread other than `before`.
fn until_new_thread(
    window: &Entity<TramaWindow>,
    before: Option<ThreadId>,
    cx: &mut VisualTestContext,
) {
    until(cx, |cx| {
        primary(window, cx).is_some_and(|thread| Some(thread) != before)
    });
}

/// Types in the composer of the main column and checks that the visible editor holds the text,
/// has the focus and draws its caret.
fn types_with_the_caret(window: &Entity<TramaWindow>, text: &str, cx: &mut VisualTestContext) {
    cx.simulate_input(text);
    cx.run_until_parked();
    let view = window
        .read_with(cx, |window, _| window.thread_view().cloned())
        .expect("a thread is open");
    let typed = view.read_with(cx, ThreadView::transcript_text);
    assert!(
        typed.ends_with(text),
        "the composer holds {text:?}: {typed:?}"
    );
    let editor = view.read_with(cx, |view, _| view.editor().clone());
    let (focused, caret) = editor.update_in(cx, |editor, window, cx| {
        (
            editor.focus_handle(cx).is_focused(window),
            editor.show_local_cursors(window, cx),
        )
    });
    assert!(focused, "the visible composer has the focus");
    assert!(caret, "the visible composer draws its caret");
}

#[gpui::test]
fn a_new_thread_draws_the_caret_where_the_person_types(cx: &mut TestAppContext) {
    let env = Env::new();
    let (window, cx) = env.open(cx);

    cx.simulate_keystrokes("cmd-n");
    until_new_thread(&window, None, cx);

    types_with_the_caret(&window, "Aqui", cx);
}

#[gpui::test]
fn a_new_thread_after_an_open_thread_draws_the_caret(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(crate::common::answer("Done."));
    let thread = env.answered("Check the build");
    let (window, cx) = env.open(cx);
    open_thread(&window, thread, cx);

    cx.simulate_keystrokes("cmd-n");
    until_new_thread(&window, Some(thread), cx);

    types_with_the_caret(&window, "Aqui", cx);
}

#[gpui::test]
fn a_new_thread_from_the_sidebar_menu_draws_the_caret(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(crate::common::answer("Done."));
    let thread = env.answered("Check the build");
    let (window, cx) = env.open(cx);
    open_thread(&window, thread, cx);

    let header = bounds(cx, "section-projects".to_owned()).center();
    cx.simulate_mouse_move(header, None, Modifiers::none());
    let button = bounds(cx, "sidebar-new-thread-projects".to_owned()).center();
    cx.simulate_click(button, Modifiers::none());
    until(cx, |cx| shows(cx, "new-thread-menu".to_owned()));
    let no_project = bounds(cx, "new-thread-no-project".to_owned()).center();
    cx.simulate_click(no_project, Modifiers::none());
    until_new_thread(&window, Some(thread), cx);

    types_with_the_caret(&window, "Aqui", cx);
}

#[gpui::test]
fn a_new_thread_after_a_subthread_tab_draws_the_caret(cx: &mut TestAppContext) {
    let env = Env::new();
    let (parent, child) = spawned(
        &env,
        TurnState::Completed {
            stop: StopReason::EndTurn,
        },
    );
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, parent, cx);
    until(cx, |cx| shows(cx, format!("subagent-activity-{child}")));
    let card = view.read_with(cx, |view, _| {
        view.document()
            .text
            .find(crate::native_subagents::TITLE)
            .expect("the card's line")
    });
    view.update_in(cx, |view, window, cx| view.move_caret_to(card, window, cx));
    cx.simulate_keystrokes("alt-shift-enter");
    until(cx, |cx| shows(cx, format!("file-tab-subthread-{child}")));

    cx.simulate_keystrokes("cmd-n");
    until_new_thread(&window, Some(parent), cx);

    types_with_the_caret(&window, "Aqui", cx);
}

#[gpui::test]
fn going_back_to_a_thread_from_the_sidebar_draws_the_caret_in_its_composer(
    cx: &mut TestAppContext,
) {
    let env = Env::new();
    env.server.reply(crate::common::answer("Done."));
    let thread = env.answered("Check the build");
    let (window, cx) = env.open(cx);
    open_thread(&window, thread, cx);
    cx.simulate_keystrokes("cmd-n");
    until_new_thread(&window, Some(thread), cx);
    let fresh = primary(&window, cx);

    open_thread(&window, thread, cx);
    let at = bounds(cx, format!("thread-{}", fresh.unwrap())).center();
    cx.simulate_click(at, Modifiers::none());
    until(cx, |cx| primary(&window, cx) == fresh);

    types_with_the_caret(&window, "Aqui", cx);
}
