//! The caret of the composer (#237): a new thread draws the caret where the person types, however
//! it was created and whatever thread or subthread tab was open before. The tests read where the
//! editor laid its caret out, which is what it paints: that the editor may draw a caret
//! (`show_local_cursors`) is not enough, because it draws none on the row of a block.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use editor::Editor;
use gpui::{
    Entity, Focusable as _, Modifiers, Point, TestAppContext, VisualTestContext, Window, px,
};
use language::CursorShape;
use trama_app::{ThreadView, TramaWindow};
use trama_core::{StopReason, ThreadId, TurnState};
use workspace::Item as _;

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

/// The caret the editor draws, as the middle of its cell: where its layout put the caret, or the
/// block that draws it on the row of an avatar. `None` when no caret is drawn.
fn drawn_caret(editor: &Entity<Editor>, cx: &mut VisualTestContext) -> Option<Point<gpui::Pixels>> {
    // The focus changes are seen by the draw, and the caret's block follows them in the next one.
    for _ in 0..2 {
        cx.update(|window, cx| {
            window.refresh();
            window.draw(cx).clear(cx);
        });
        cx.run_until_parked();
    }
    let laid_out = editor.read_with(cx, Editor::pixel_position_of_cursor);
    laid_out.or_else(|| {
        cx.debug_bounds("composer-caret")
            .map(|caret| caret.center())
    })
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
    let caret = drawn_caret(&editor, cx).expect("the visible composer lays its caret out");
    // On the row of the avatar the caret is on the line the avatar is centered on.
    if let Some(avatar) = cx.debug_bounds("composer-avatar") {
        assert!(
            (caret.y - avatar.center().y).abs() < px(0.5),
            "the caret {caret:?} is on the line of the avatar {avatar:?}"
        );
    }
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

/// The view the main column shows, with the composer focused.
fn focused_view(window: &Entity<TramaWindow>, cx: &mut VisualTestContext) -> Entity<ThreadView> {
    let view = window
        .read_with(cx, |window, _| window.thread_view().cloned())
        .expect("a thread is open");
    view.update_in(cx, ThreadView::focus_composer);
    cx.run_until_parked();
    view
}

#[gpui::test]
fn a_thread_with_messages_draws_the_caret_on_the_first_line_of_its_draft(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(crate::common::answer("Done."));
    let thread = env.answered("Check the build");
    let (window, cx) = env.open(cx);
    open_thread(&window, thread, cx);

    types_with_the_caret(&window, "Aqui", cx);
}

#[gpui::test]
fn the_caret_follows_the_text_typed_on_the_first_line(cx: &mut TestAppContext) {
    let env = Env::new();
    let (window, cx) = env.open(cx);
    cx.simulate_keystrokes("cmd-n");
    until_new_thread(&window, None, cx);
    let view = focused_view(&window, cx);
    let editor = view.read_with(cx, |view, _| view.editor().clone());

    cx.simulate_input("Aqui");
    let after_four = drawn_caret(&editor, cx).expect("the caret is drawn after \"Aqui\"");
    cx.simulate_input("mm");
    let after_six = drawn_caret(&editor, cx).expect("the caret is drawn after \"Aquimm\"");
    assert!(
        after_six.x > after_four.x,
        "the caret moved right with the text: {after_four:?} then {after_six:?}"
    );
    assert_eq!(after_six.y, after_four.y, "and stayed on the same line");

    cx.simulate_keystrokes("left left left left left left");
    let at_start = drawn_caret(&editor, cx).expect("the caret is drawn at the start of the line");
    assert!(at_start.x < after_four.x, "and followed the keys back");
}

/// A draft of three lines, whose first has the avatar: the caret a block draws there sits on the
/// line, a margin right of where the editor reports its own caret for the next lines, and moves
/// with the column.
fn the_caret_of_the_first_line_sits_where_the_editor_puts_it_on_the_next_ones(
    window: &Entity<TramaWindow>,
    cx: &mut VisualTestContext,
) {
    let view = focused_view(window, cx);
    let editor = view.read_with(cx, |view, _| view.editor().clone());
    view.update_in(cx, |view, window, cx| {
        view.set_draft("aaa\naaa\naaa", window, cx);
    });

    // The editor lays out the caret of the second and the third lines itself: their middles tell
    // the width of a letter and the height of a line.
    let second_line = caret_at(&view, &editor, (1, 1), cx);
    let second_line_next = caret_at(&view, &editor, (1, 2), cx);
    let third_line = caret_at(&view, &editor, (2, 1), cx);
    let letter = second_line_next.x - second_line.x;
    let line = third_line.y - second_line.y;

    // A block draws the caret of the first line. The position the editor reports for
    // its own caret leaves out the margin of the gutter, so the block sits that far right of it,
    // the same at every column, and its top is a line above the second line's.
    caret_at(&view, &editor, (0, 1), cx);
    let one_letter_in = cx
        .debug_bounds("composer-caret")
        .expect("a block draws the caret of the first line");
    caret_at(&view, &editor, (0, 2), cx);
    let two_letters_in = cx
        .debug_bounds("composer-caret")
        .expect("a block draws the caret after the second letter");
    let margin = one_letter_in.left() - (second_line.x - letter / 2.);
    assert!(
        margin > px(0.) && margin < letter,
        "the block is a margin right of where the editor reports the caret: {margin:?}"
    );
    assert!(
        (two_letters_in.left() - one_letter_in.left() - letter).abs() < px(0.5),
        "and a letter further for a column further: {one_letter_in:?} then {two_letters_in:?}"
    );
    assert!(
        (one_letter_in.center().y - (second_line.y - line)).abs() < px(0.5),
        "the block is a line above the second line's caret: {one_letter_in:?} against {second_line:?}"
    );
    let avatar = cx
        .debug_bounds("composer-avatar")
        .expect("the draft has its avatar");
    assert!(
        (one_letter_in.center().y - avatar.center().y).abs() < px(0.5),
        "the caret is on the line the avatar is centered on: {one_letter_in:?} against {avatar:?}"
    );
}

#[gpui::test]
fn the_caret_of_the_first_line_of_an_empty_thread_sits_on_the_line(cx: &mut TestAppContext) {
    let env = Env::new();
    let (window, cx) = env.open(cx);
    cx.simulate_keystrokes("cmd-n");
    until_new_thread(&window, None, cx);

    the_caret_of_the_first_line_sits_where_the_editor_puts_it_on_the_next_ones(&window, cx);
}

#[gpui::test]
fn the_caret_of_the_first_line_of_a_draft_after_the_messages_sits_on_the_line(
    cx: &mut TestAppContext,
) {
    let env = Env::new();
    env.server.reply(crate::common::answer("Done."));
    let thread = env.answered("Check the build");
    let (window, cx) = env.open(cx);
    open_thread(&window, thread, cx);

    the_caret_of_the_first_line_sits_where_the_editor_puts_it_on_the_next_ones(&window, cx);
}

/// Puts the caret at the row and the column of the draft and draws the window.
fn caret_at(
    view: &Entity<ThreadView>,
    editor: &Entity<Editor>,
    (row, column): (usize, usize),
    cx: &mut VisualTestContext,
) -> Point<gpui::Pixels> {
    view.update_in(cx, |view, window, cx| {
        let draft = view.draft_text(cx);
        let before: usize = draft.split('\n').take(row).map(|line| line.len() + 1).sum();
        let start = view.transcript_text(cx).len() - draft.len();
        view.move_caret_to(start + before + column, window, cx);
    });
    cx.run_until_parked();
    drawn_caret(editor, cx).expect("the caret is drawn")
}

#[gpui::test]
fn the_caret_of_the_first_line_goes_away_with_the_focus_and_comes_back_with_it(
    cx: &mut TestAppContext,
) {
    let env = Env::new();
    let (window, cx) = env.open(cx);
    // The focus listeners run for a window that is active.
    cx.update(|window, _| window.activate_window());
    cx.simulate_keystrokes("cmd-n");
    until_new_thread(&window, None, cx);
    let view = focused_view(&window, cx);
    let editor = view.read_with(cx, |view, _| view.editor().clone());
    cx.simulate_input("Aqui");
    assert!(
        drawn_caret(&editor, cx).is_some(),
        "the focused composer draws it"
    );

    cx.update(Window::blur);
    cx.run_until_parked();
    assert!(
        drawn_caret(&editor, cx).is_none(),
        "the composer without the focus draws none"
    );

    view.update_in(cx, ThreadView::focus_composer);
    cx.run_until_parked();
    assert!(drawn_caret(&editor, cx).is_some(), "and draws it again");
}

#[gpui::test]
fn the_caret_in_the_first_line_of_a_message_of_the_person_is_drawn(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(crate::common::answer("Done."));
    let thread = env.answered("Check the build");
    let (window, cx) = env.open(cx);
    open_thread(&window, thread, cx);
    let view = focused_view(&window, cx);
    let editor = view.read_with(cx, |view, _| view.editor().clone());

    view.update_in(cx, |view, window, cx| view.move_caret_to(0, window, cx));
    cx.run_until_parked();

    assert!(drawn_caret(&editor, cx).is_some());
}

/// The view of the thread in the active tab of the file pane.
fn tab_view(window: &Entity<TramaWindow>, cx: &VisualTestContext) -> Entity<ThreadView> {
    window.read_with(cx, |window, cx| {
        let pane = window.file_pane().unwrap().read(cx);
        let tab = pane.active_item().unwrap().subthread().unwrap();
        tab.read(cx).view().clone()
    })
}

#[gpui::test]
fn the_views_of_a_thread_in_two_panes_draw_the_caret_where_each_has_it(cx: &mut TestAppContext) {
    let env = Env::new();
    let (parent, child) = spawned(
        &env,
        TurnState::Completed {
            stop: StopReason::EndTurn,
        },
    );
    let (window, cx) = env.open(cx);
    open_thread(&window, parent, cx);
    until(cx, |cx| shows(cx, format!("subagent-activity-{child}")));
    crate::native_subagents::click(cx, format!("subagent-activity-{child}"));
    until(cx, |cx| {
        window.read_with(cx, |window, cx| {
            window.file_pane().is_some_and(|pane| {
                pane.read(cx)
                    .active_item()
                    .is_some_and(|item| item.subthread().is_some())
            })
        })
    });
    let first = tab_view(&window, cx);
    let pane = window.read_with(cx, |window, _| window.file_pane().cloned().unwrap());
    pane.update_in(cx, |pane, window, cx| {
        let leaf = pane.active_leaf();
        pane.split_tab(
            leaf,
            0,
            trama_app::pane_layout::Direction::Right,
            window,
            cx,
        );
    });
    let second = tab_view(&window, cx);
    assert_ne!(first, second, "the split shows another view");

    for view in [&first, &second] {
        let editor = view.read_with(cx, |view, _| view.editor().clone());
        view.update_in(cx, |view, window, cx| {
            view.focus_composer(window, cx);
            view.move_caret_to(0, window, cx);
        });
        cx.run_until_parked();
        assert!(
            drawn_caret(&editor, cx).is_some(),
            "the view with the focus draws its caret"
        );
    }
}

#[gpui::test]
fn the_caret_of_the_first_line_takes_the_shape_of_the_editor_cursor(cx: &mut TestAppContext) {
    let env = Env::new();
    let (window, cx) = env.open(cx);
    cx.simulate_keystrokes("cmd-n");
    until_new_thread(&window, None, cx);
    let view = focused_view(&window, cx);
    let editor = view.read_with(cx, |view, _| view.editor().clone());
    let size_of = |shape, cx: &mut VisualTestContext| {
        editor.update(cx, |editor, cx| editor.set_cursor_shape(shape, cx));
        cx.simulate_input("a");
        drawn_caret(&editor, cx).expect("the caret is drawn");
        cx.debug_bounds("composer-caret")
            .expect("a block draws the caret")
            .size
    };

    let bar = size_of(CursorShape::Bar, cx);
    let block = size_of(CursorShape::Block, cx);
    let hollow = size_of(CursorShape::Hollow, cx);
    let underline = size_of(CursorShape::Underline, cx);

    assert_eq!(bar.width, px(2.), "the bar is two pixels wide");
    assert!(block.width > bar.width, "the block covers a letter");
    assert_eq!(block, hollow, "the hollow one has the block's size");
    assert_eq!(underline.height, px(2.), "the underline is two pixels high");
    assert!(underline.height < bar.height);
}
