//! The Destaques of a thread and the right-side drawer (#149, L34), in the GPUI test context: the
//! transcript's menu keeps the selected excerpt as a highlight, with or without a note; the
//! Highlights panel of the drawer lists the thread's highlights and jumps to each one; and
//! "Delete Highlight" takes one out of the panel.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use gpui::{Entity, Modifiers, MouseButton, TestAppContext, VisualTestContext, point, px};
use trama_app::{
    ThreadView, ToggleHighlightsPanel, TramaWindow, sidebar::REREAD_INTERVAL, transcript::Block,
};
use trama_core::{Highlight, ThreadId};
use trama_runtime::{NewHighlight, Prompt};

use crate::common::{
    Env, Reply, answer, anthropic, bounds, character, shows, thinking_block, until,
};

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

/// Opens the main window with the drawer on its Highlights panel, as the person left it: the
/// panel's button opens it only on a thread with highlights (L152).
fn open_with_highlights_panel<'a>(
    env: &Env,
    cx: &'a mut TestAppContext,
) -> (Entity<TramaWindow>, &'a mut VisualTestContext) {
    trama_runtime::edit_settings_file(&env.settings_file(), |root| {
        root.insert(
            "right_drawer".to_owned(),
            serde_json::json!({ "open": true, "panel": "highlights" }),
        );
    })
    .unwrap();
    env.open(cx)
}

fn open_drawer(cx: &mut VisualTestContext) {
    until(cx, |cx| shows(cx, "highlights-panel".to_owned()));
}

fn delete_entry(cx: &mut VisualTestContext, entry: &str) {
    let at = bounds(cx, entry.to_owned()).center();
    cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
    cx.simulate_mouse_up(at, MouseButton::Right, Modifiers::none());
    until(cx, |cx| shows(cx, "highlight-menu-delete".to_owned()));
    click(cx, "highlight-menu-delete");
}

fn set_thinking_open(view: &Entity<ThreadView>, cx: &mut VisualTestContext, open: bool) {
    view.update_in(cx, |view, window, cx| {
        let (key, was_open) = view
            .document()
            .blocks
            .iter()
            .find_map(|placed| match &placed.block {
                Block::Fold {
                    key, label, open, ..
                } if label == "Thinking" => Some((key.clone(), *open)),
                _ => None,
            })
            .expect("the transcript has a thinking fold");
        if open != was_open {
            view.toggle_fold(&key, window, cx);
        }
    });
}

#[gpui::test]
fn a_highlighted_selection_is_listed_in_the_panel_which_jumps_to_it(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer(ANSWER));
    let thread = env.answered("How does the parser work?");
    let (window, cx) = open_with_highlights_panel(&env, cx);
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
    let (window, cx) = open_with_highlights_panel(&env, cx);
    let view = open_thread(&window, thread, cx);
    open_drawer(cx);

    select_and_open_menu(&view, "The parser", cx);
    click(cx, "thread-menu-highlight-selection-with-note");
    until(cx, |cx| shows(cx, "highlight-note-editor".to_owned()));
    cx.simulate_input("Replace this provisional note");
    cx.simulate_keystrokes("cmd-a");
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
    let (window, cx) = open_with_highlights_panel(&env, cx);
    let view = open_thread(&window, thread, cx);
    open_drawer(cx);
    select_and_open_menu(&view, "one token", cx);
    click(cx, "thread-menu-highlight-selection");
    until(cx, |_| kept(&env, thread).len() == 1);
    let entry = format!("highlight-{}", kept(&env, thread)[0].id);
    until(cx, |cx| shows(cx, entry.clone()));

    delete_entry(cx, &entry);

    until(cx, |_| kept(&env, thread).is_empty());
    until(cx, |cx| !shows(cx, entry.clone()));
    assert!(shows(cx, "highlights-empty".to_owned()));
}

#[gpui::test]
fn deleting_an_already_deleted_highlight_refreshes_the_panel(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer(ANSWER));
    let thread = env.answered("How does the parser work?");
    let (window, cx) = open_with_highlights_panel(&env, cx);
    let view = open_thread(&window, thread, cx);
    open_drawer(cx);
    select_and_open_menu(&view, "one token", cx);
    click(cx, "thread-menu-highlight-selection");
    until(cx, |_| kept(&env, thread).len() == 1);
    let id = kept(&env, thread)[0].id;
    let entry = format!("highlight-{id}");
    until(cx, |cx| shows(cx, entry.clone()));

    let other = env.other_runtime();
    assert!(
        env.tokio
            .block_on(other.delete_highlight(thread, id))
            .unwrap()
    );

    delete_entry(cx, &entry);
    until(cx, |cx| shows(cx, "highlights-empty".to_owned()));
}

#[gpui::test]
fn an_edit_in_another_runtime_removes_the_highlights_of_the_deleted_messages(
    cx: &mut TestAppContext,
) {
    let env = Env::new();
    env.server.reply(answer(ANSWER));
    let thread = env.answered("How does the parser work?");
    let (window, cx) = open_with_highlights_panel(&env, cx);
    let view = open_thread(&window, thread, cx);
    open_drawer(cx);
    select_and_open_menu(&view, "one token", cx);
    click(cx, "thread-menu-highlight-selection");
    until(cx, |_| kept(&env, thread).len() == 1);
    let entry = format!("highlight-{}", kept(&env, thread)[0].id);
    until(cx, |cx| shows(cx, entry.clone()));

    let prompt = view.read_with(cx, |view, _| view.document().prompts[0].message);
    env.server.reply(answer("The parser has changed."));
    let other = env.other_runtime();
    let handle = env
        .tokio
        .block_on(other.edit_message(thread, prompt, Prompt::text("How did the parser change?")))
        .unwrap()
        .started()
        .unwrap();
    env.finish(handle);

    until(cx, |cx| {
        cx.executor().advance_clock(REREAD_INTERVAL);
        !shows(cx, entry.clone())
    });
    assert!(shows(cx, "highlights-empty".to_owned()));
}

#[gpui::test]
fn the_drawer_key_shows_and_hides_the_drawer(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer(ANSWER));
    let thread = env.answered("How does the parser work?");
    let (window, cx) = env.open(cx);
    open_thread(&window, thread, cx);
    assert!(!shows(cx, "right-drawer".to_owned()));

    let keys = if cfg!(target_os = "macos") {
        "cmd-r"
    } else {
        "ctrl-r"
    };
    cx.simulate_keystrokes(keys);
    until(cx, |cx| shows(cx, "right-drawer".to_owned()));
    assert!(window.read_with(cx, |window, _| window.right_drawer_open()));

    cx.simulate_keystrokes(keys);
    until(cx, |cx| !shows(cx, "right-drawer".to_owned()));
}

#[gpui::test]
fn the_panel_jumps_to_the_highlight_when_occurrences_overlap(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("Read aaaa."));
    let thread = env.answered("How does the parser work?");
    let (window, cx) = open_with_highlights_panel(&env, cx);
    let at = bounds(cx, format!("thread-{thread}")).center();
    cx.simulate_click(at, Modifiers::none());
    until(cx, |cx| {
        window.read_with(cx, |window, cx| {
            window
                .thread_view()
                .is_some_and(|view| view.read(cx).document().text.ends_with("aaaa."))
        })
    });
    let view = window.read_with(cx, |window, _| window.thread_view().cloned().unwrap());
    open_drawer(cx);
    let middle = view.read_with(cx, |view, _| view.document().text.find("aaaa").unwrap() + 1);

    view.update_in(cx, |view, window, cx| {
        view.select_transcript(middle..middle + 2, window, cx);
        view.open_thread_menu(middle, point(px(240.), px(120.)), cx);
    });
    click(cx, "thread-menu-highlight-selection");
    until(cx, |_| kept(&env, thread).len() == 1);
    let entry = format!("highlight-{}", kept(&env, thread)[0].id);
    until(cx, |cx| shows(cx, entry.clone()));
    view.update_in(cx, |view, window, cx| view.move_caret_to(0, window, cx));
    click(cx, &entry);

    until(cx, |cx| {
        view.read_with(cx, ThreadView::selected_range) == (middle..middle + 2)
    });
}

#[gpui::test]
fn revealing_a_highlight_opens_its_fold_even_if_another_message_contains_the_text(
    cx: &mut TestAppContext,
) {
    let env = Env::new();
    env.server.reply(Reply::sse(
        anthropic::message_start("msg_1", 12)
            + &thinking_block(0, "Check the parser")
            + &anthropic::text_block(1, &[ANSWER])
            + &anthropic::message_end("end_turn", 3),
    ));
    let thread = env.answered("Check the parser");
    let (window, cx) = open_with_highlights_panel(&env, cx);
    let view = open_thread(&window, thread, cx);
    open_drawer(cx);

    set_thinking_open(&view, cx, false);
    select_and_open_menu(&view, "one token", cx);
    click(cx, "thread-menu-highlight-selection");
    until(cx, |_| kept(&env, thread).len() == 1);
    let prose_entry = format!("highlight-{}", kept(&env, thread)[0].id);
    until(cx, |cx| shows(cx, prose_entry.clone()));

    set_thinking_open(&view, cx, true);
    view.update_in(cx, |view, window, cx| view.move_caret_to(0, window, cx));
    click(cx, &prose_entry);
    until(cx, |cx| {
        view.read_with(cx, ThreadView::selected_text) == "one token"
    });

    view.update_in(cx, |view, window, cx| {
        let text = "Check the parser";
        let start = view.document().text.rfind(text).unwrap();
        assert_ne!(start, 0);
        view.select_transcript(start..start + text.len(), window, cx);
        view.open_thread_menu(start, point(px(240.), px(120.)), cx);
    });
    click(cx, "thread-menu-highlight-selection");
    until(cx, |_| kept(&env, thread).len() == 2);
    let entry = format!("highlight-{}", kept(&env, thread)[0].id);
    until(cx, |cx| shows(cx, entry.clone()));

    set_thinking_open(&view, cx, false);
    view.update_in(cx, |view, window, cx| {
        view.move_caret_to(0, window, cx);
        assert_eq!(view.document().text.matches("Check the parser").count(), 1);
        assert!(view.selected_range(cx).is_empty());
    });
    click(cx, &entry);
    until(cx, |cx| {
        view.read_with(cx, |view, cx| {
            view.selected_range(cx).start > 0 && view.selected_text(cx) == "Check the parser"
        })
    });
}

#[gpui::test]
fn a_selection_across_two_messages_cannot_create_a_highlight(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer(ANSWER));
    let thread = env.answered("How does the parser work?");
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);

    view.update_in(cx, |view, window, cx| {
        view.select_transcript(0..view.document().text.len(), window, cx);
        view.open_thread_menu(0, point(px(240.), px(120.)), cx);
    });
    until(cx, |cx| shows(cx, "thread-menu".to_owned()));
    assert!(!shows(cx, "thread-menu-highlight-selection".to_owned()));
    assert!(kept(&env, thread).is_empty());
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

    let inside = character(&view, 4, cx).center();
    cx.simulate_mouse_down(inside, MouseButton::Right, Modifiers::none());
    cx.simulate_mouse_up(inside, MouseButton::Right, Modifiers::none());
    until(cx, |cx| {
        shows(cx, "thread-menu-highlight-selection".to_owned())
    });
    click(cx, "thread-menu-highlight-selection");

    until(cx, |_| kept(&env, thread).len() == 1);
    assert_eq!(kept(&env, thread)[0].excerpt, "How does the parser");
}

fn selected_highlight(
    window: &Entity<TramaWindow>,
    cx: &VisualTestContext,
) -> Option<trama_core::HighlightId> {
    window.read_with(cx, |window, cx| {
        window.highlights_panel().read(cx).selected(cx)
    })
}

#[gpui::test]
fn the_panel_keys_select_the_highlights_and_open_the_selected_one(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer(ANSWER));
    let thread = env.answered("How does the parser work?");
    let (window, cx) = open_with_highlights_panel(&env, cx);
    let view = open_thread(&window, thread, cx);
    open_drawer(cx);
    for excerpt in ["parser", "one token"] {
        select_and_open_menu(&view, excerpt, cx);
        click(cx, "thread-menu-highlight-selection");
        until(cx, |cx| {
            !view.read_with(cx, |view, _| view.thread_menu_open())
        });
    }
    until(cx, |_| kept(&env, thread).len() == 2);
    // The panel lists the newest first, as the runtime.
    // Two highlights kept in the same millisecond may list in either order.
    let (listed, excerpts): (Vec<_>, Vec<_>) = kept(&env, thread)
        .into_iter()
        .map(|kept| (kept.id, kept.excerpt))
        .unzip();
    until(cx, |cx| {
        listed.iter().all(|id| shows(cx, format!("highlight-{id}")))
    });

    // The Highlights button takes the keys to the panel, as the reference's `HighlightsPanel`
    // context: ↓/^N and ↑/^P move, Home and End jump, ↩ opens.
    // Its first press hides the drawer; the second shows the panel again, with the keys.
    click(cx, "toggle-highlights-panel");
    until(cx, |cx| !shows(cx, "highlights-panel".to_owned()));
    cx.dispatch_action(ToggleHighlightsPanel);
    until(cx, |cx| shows(cx, "highlights-panel".to_owned()));
    cx.simulate_keystrokes("up");
    until(cx, |cx| selected_highlight(&window, cx) == Some(listed[0]));
    assert!(shows(cx, format!("highlight-{}-selected", listed[0])));
    assert_eq!(view.read_with(cx, ThreadView::selected_text), excerpts[0]);
    cx.simulate_keystrokes("down");
    until(cx, |cx| selected_highlight(&window, cx) == Some(listed[1]));
    assert_eq!(view.read_with(cx, ThreadView::selected_text), excerpts[1]);
    cx.simulate_keystrokes("end");
    until(cx, |cx| selected_highlight(&window, cx) == Some(listed[1]));
    // Past the last, the next is the first again, as in the Inbox (#180).
    cx.simulate_keystrokes("ctrl-n");
    until(cx, |cx| selected_highlight(&window, cx) == Some(listed[0]));
    cx.simulate_keystrokes("ctrl-n");
    until(cx, |cx| selected_highlight(&window, cx) == Some(listed[1]));
    cx.simulate_keystrokes("ctrl-p");
    until(cx, |cx| selected_highlight(&window, cx) == Some(listed[0]));
    // Before the first, the previous is the last.
    cx.simulate_keystrokes("ctrl-p");
    until(cx, |cx| selected_highlight(&window, cx) == Some(listed[1]));
    cx.simulate_keystrokes("home");
    until(cx, |cx| selected_highlight(&window, cx) == Some(listed[0]));
    cx.simulate_keystrokes("up");
    until(cx, |cx| selected_highlight(&window, cx) == Some(listed[1]));
    cx.simulate_keystrokes("down");
    until(cx, |cx| selected_highlight(&window, cx) == Some(listed[0]));

    view.update_in(cx, |view, window, cx| view.move_caret_to(0, window, cx));
    let opened = kept(&env, thread)
        .into_iter()
        .find(|kept| kept.id == listed[0])
        .unwrap()
        .excerpt;
    // Moving the caret took the focus to the transcript; the button brings it back.
    click(cx, "toggle-highlights-panel");
    cx.dispatch_action(ToggleHighlightsPanel);
    until(cx, |cx| shows(cx, "highlights-panel".to_owned()));
    cx.simulate_keystrokes("enter");
    until(cx, |cx| {
        view.read_with(cx, ThreadView::selected_text) == opened
    });
}

#[gpui::test]
fn the_panel_scrolls_to_keep_the_keyboard_selection_visible(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer(ANSWER));
    let prompt = "How does the parser work? ".repeat(3);
    let thread = env.answered(&prompt);
    let (window, cx) = open_with_highlights_panel(&env, cx);
    let view = open_thread(&window, thread, cx);
    let message = view.read_with(cx, |view, _| view.document().prompts[0].message);
    let runtime = env.runtime().clone();
    env.tokio.block_on(async {
        for (offset, character) in prompt.char_indices().filter(|(_, ch)| !ch.is_whitespace()) {
            runtime
                .add_highlight(
                    thread,
                    NewHighlight {
                        message,
                        excerpt: character.to_string(),
                        offset,
                        note: Some("Check this excerpt".to_owned()),
                    },
                )
                .await
                .unwrap();
        }
    });
    let listed = kept(&env, thread);
    let last = format!("highlight-{}", listed.last().unwrap().id);
    open_drawer(cx);
    until(cx, |cx| shows(cx, last.clone()));
    click(cx, "toggle-highlights-panel");
    cx.dispatch_action(ToggleHighlightsPanel);
    until(cx, |cx| shows(cx, last.clone()));

    let viewport = bounds(cx, "highlights-panel".to_owned());
    let last_bounds = bounds(cx, last.clone());
    assert!(
        last_bounds.top() >= viewport.bottom(),
        "the last row {last_bounds:?} starts below the viewport {viewport:?}"
    );
    cx.simulate_keystrokes("end");
    until(cx, |cx| {
        bounds(cx, last.clone()).bottom() <= viewport.bottom()
    });
    cx.simulate_keystrokes("home");
    let first = format!("highlight-{}", listed.first().unwrap().id);
    until(cx, |cx| bounds(cx, first.clone()).top() >= viewport.top());
}
