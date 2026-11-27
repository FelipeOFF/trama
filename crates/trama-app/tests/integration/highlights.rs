//! The Destaques of a thread and the right-side drawer (#149, L34), in the GPUI test context: the
//! transcript's menu keeps the selected excerpt as a highlight, with or without a note; the
//! Highlights panel of the drawer lists the thread's highlights and jumps to each one; and
//! "Delete Highlight" takes one out of the panel.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use gpui::{Entity, Modifiers, MouseButton, TestAppContext, VisualTestContext, point, px};
use trama_app::{ThreadView, TramaWindow};
use trama_core::{Highlight, ThreadId};

use crate::common::{Env, answer, bounds, shows, until};

const ANSWER: &str = "The parser reads one token at a time.";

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
                let view = view.read(cx);
                view.store().read(cx).thread() == thread && view.document().text.ends_with(ANSWER)
            })
        })
    });
    window.read_with(cx, |window, _| window.thread_view().cloned().unwrap())
}

/// The thread's highlights, as the runtime keeps them.
fn kept(env: &Env, thread: ThreadId) -> Vec<Highlight> {
    let runtime = env.runtime().clone();
    env.tokio
        .block_on(
            env.host
                .spawn(async move { runtime.highlights(thread).await }),
        )
        .unwrap()
        .unwrap()
}

/// Selects the text of the transcript and opens its menu over it, as a right click does.
fn select_and_open_menu(view: &Entity<ThreadView>, text: &str, cx: &mut VisualTestContext) {
    view.update_in(cx, |view, window, cx| {
        let start = view.document().text.find(text).unwrap();
        view.select_transcript(start..start + text.len(), window, cx);
        view.open_thread_menu(start, point(px(240.), px(120.)), cx);
    });
    until(cx, |cx| shows(cx, "thread-menu".to_owned()));
}

fn click(cx: &mut VisualTestContext, selector: &str) {
    let at = bounds(cx, selector.to_owned()).center();
    cx.simulate_click(at, Modifiers::none());
}

fn open_drawer(cx: &mut VisualTestContext) {
    click(cx, "toggle-right-sidebar");
    until(cx, |cx| shows(cx, "highlights-panel".to_owned()));
}

#[gpui::test]
fn a_highlighted_selection_is_listed_in_the_panel_which_jumps_to_it(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer(ANSWER));
    let thread = env.answered("How does the parser work?");
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);
    open_drawer(cx);
    assert!(shows(cx, "highlights-empty".to_owned()));

    select_and_open_menu(&view, "one token", cx);
    click(cx, "thread-menu-highlight-selection");

    until(cx, |_| kept(&env, thread).len() == 1);
    let highlight = kept(&env, thread).remove(0);
    assert_eq!(highlight.excerpt, "one token");
    assert_eq!(highlight.note, None);
    let entry = format!("highlight-{}", highlight.id);
    until(cx, |cx| shows(cx, entry.clone()));
    assert!(!shows(cx, "highlights-empty".to_owned()));
    assert!(!view.read_with(cx, |view, _| view.thread_menu_open()));

    view.update_in(cx, |view, window, cx| view.move_caret_to(0, window, cx));
    click(cx, &entry);

    until(cx, |cx| {
        view.read_with(cx, ThreadView::selected_text) == "one token"
    });
}

#[gpui::test]
fn a_highlight_with_a_note_keeps_the_note_typed_for_it(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer(ANSWER));
    let thread = env.answered("How does the parser work?");
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);
    open_drawer(cx);

    select_and_open_menu(&view, "The parser", cx);
    click(cx, "thread-menu-highlight-selection-with-note");
    until(cx, |cx| shows(cx, "highlight-note-editor".to_owned()));
    cx.simulate_input("Check the lexer too");
    cx.simulate_keystrokes("enter");

    until(cx, |_| kept(&env, thread).len() == 1);
    let highlight = kept(&env, thread).remove(0);
    assert_eq!(highlight.excerpt, "The parser");
    assert_eq!(highlight.note.as_deref(), Some("Check the lexer too"));
    until(cx, |cx| {
        shows(cx, format!("highlight-note-{}", highlight.id))
    });
    assert!(!shows(cx, "highlight-note-editor".to_owned()));
}

#[gpui::test]
fn escape_on_the_note_keeps_no_highlight(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer(ANSWER));
    let thread = env.answered("How does the parser work?");
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);

    select_and_open_menu(&view, "The parser", cx);
    click(cx, "thread-menu-highlight-selection-with-note");
    until(cx, |cx| shows(cx, "highlight-note-editor".to_owned()));
    cx.simulate_input("Never mind");
    cx.simulate_keystrokes("escape");

    until(cx, |cx| !shows(cx, "highlight-note-editor".to_owned()));
    assert!(kept(&env, thread).is_empty());
}

#[gpui::test]
fn delete_highlight_takes_it_out_of_the_panel(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer(ANSWER));
    let thread = env.answered("How does the parser work?");
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);
    open_drawer(cx);
    select_and_open_menu(&view, "one token", cx);
    click(cx, "thread-menu-highlight-selection");
    until(cx, |_| kept(&env, thread).len() == 1);
    let entry = format!("highlight-{}", kept(&env, thread)[0].id);
    until(cx, |cx| shows(cx, entry.clone()));

    let at = bounds(cx, entry.clone()).center();
    cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
    cx.simulate_mouse_up(at, MouseButton::Right, Modifiers::none());
    until(cx, |cx| shows(cx, "highlight-menu-delete".to_owned()));
    click(cx, "highlight-menu-delete");

    until(cx, |cx| !shows(cx, entry.clone()));
    assert!(kept(&env, thread).is_empty());
    assert!(shows(cx, "highlights-empty".to_owned()));
}

#[gpui::test]
fn the_drawer_key_shows_and_hides_the_drawer_with_its_highlights_panel(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer(ANSWER));
    let thread = env.answered("How does the parser work?");
    let (window, cx) = env.open(cx);
    open_thread(&window, thread, cx);
    assert!(!shows(cx, "right-drawer".to_owned()));

    cx.simulate_keystrokes(if cfg!(target_os = "macos") {
        "cmd-r"
    } else {
        "ctrl-r"
    });
    until(cx, |cx| shows(cx, "highlights-panel".to_owned()));
    assert!(window.read_with(cx, |window, _| window.right_drawer_open()));

    click(cx, "toggle-highlights-panel");
    until(cx, |cx| !shows(cx, "highlights-panel".to_owned()));
    assert!(shows(cx, "right-drawer".to_owned()));
    click(cx, "toggle-highlights-panel");
    until(cx, |cx| shows(cx, "highlights-panel".to_owned()));

    click(cx, "toggle-right-sidebar");
    until(cx, |cx| !shows(cx, "right-drawer".to_owned()));
}

#[gpui::test]
fn the_panel_jumps_to_the_occurrence_highlighted_when_the_text_repeats(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server
        .reply(answer("Read one token, then one token more."));
    let thread = env.answered("How does the parser work?");
    let (window, cx) = env.open(cx);
    let at = bounds(cx, format!("thread-{thread}")).center();
    cx.simulate_click(at, Modifiers::none());
    until(cx, |cx| {
        window.read_with(cx, |window, cx| {
            window
                .thread_view()
                .is_some_and(|view| view.read(cx).document().text.ends_with("token more."))
        })
    });
    let view = window.read_with(cx, |window, _| window.thread_view().cloned().unwrap());
    open_drawer(cx);
    let second = view.read_with(cx, |view, _| {
        view.document().text.rfind("one token").unwrap()
    });

    view.update_in(cx, |view, window, cx| {
        view.select_transcript(second..second + "one token".len(), window, cx);
        view.open_thread_menu(second, point(px(240.), px(120.)), cx);
    });
    click(cx, "thread-menu-highlight-selection");
    until(cx, |_| kept(&env, thread).len() == 1);
    let entry = format!("highlight-{}", kept(&env, thread)[0].id);
    until(cx, |cx| shows(cx, entry.clone()));
    view.update_in(cx, |view, window, cx| view.move_caret_to(0, window, cx));
    click(cx, &entry);

    until(cx, |cx| {
        view.read_with(cx, ThreadView::selected_range) == (second..second + 9)
    });
}

#[gpui::test]
fn a_right_click_on_the_selection_offers_to_highlight_it(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer(ANSWER));
    let thread = env.answered("How does the parser work?");
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);
    view.update_in(cx, |view, window, cx| {
        view.select_transcript(0.."How does the parser".len(), window, cx);
    });

    let inside = bounds(cx, "transcript-editor".to_owned()).origin + point(px(4.), px(8.));
    cx.simulate_mouse_down(inside, MouseButton::Right, Modifiers::none());
    cx.simulate_mouse_up(inside, MouseButton::Right, Modifiers::none());
    until(cx, |cx| {
        shows(cx, "thread-menu-highlight-selection".to_owned())
    });
    click(cx, "thread-menu-highlight-selection");

    until(cx, |_| kept(&env, thread).len() == 1);
    assert_eq!(kept(&env, thread)[0].excerpt, "How does the parser");
}
