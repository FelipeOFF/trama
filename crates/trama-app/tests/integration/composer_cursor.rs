//! The caret of the composer (#237): a new thread draws the caret where the person types, however
//! it was created and whatever thread or subthread tab was open before. The tests read where the
//! editor laid out its caret and inspect the painted quads when the last layout position can be stale.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use editor::{Editor, MultiBufferOffset, SelectionEffects};
use gpui::{
    BorrowAppContext as _, Entity, EntityInputHandler as _, Modifiers, Point, Quad, TestAppContext,
    VisualTestContext, Window, point, px, solid_background,
};
use language::CursorShape;
use trama_app::{ThreadView, TramaWindow};
use trama_core::{StopReason, ThreadId, TurnState};
use workspace::Item as _;

use crate::common::{Env, bounds, character, open_thread, shows, until};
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

fn draw(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
    });
}

/// The middle of the cell of the newest cursor that the editor laid out.
fn laid_out_caret(editor: &Entity<Editor>, cx: &mut VisualTestContext) -> Point<gpui::Pixels> {
    draw(cx);
    editor
        .read_with(cx, Editor::pixel_position_of_cursor)
        .expect("the editor lays out its own caret")
}

/// The cursor-color quads painted inside this editor in the current frame.
fn painted_carets(editor: &Entity<Editor>, cx: &mut VisualTestContext) -> Vec<Quad> {
    draw(cx);
    let (color, bounds) = editor.update(cx, |editor, cx| {
        (
            editor.style(cx).local_player.cursor,
            *editor.last_bounds().unwrap(),
        )
    });
    cx.update(|window, _| {
        let viewport = bounds.scale(window.scale_factor());
        window
            .painted_quads()
            .into_iter()
            .filter(|quad| {
                viewport.contains(&quad.bounds.center())
                    && (quad.background == solid_background(color) || quad.border_color == color)
            })
            .collect()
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
    let caret = laid_out_caret(&editor, cx);
    let avatar = cx
        .debug_bounds("composer-avatar")
        .expect("the draft has its avatar");
    assert!((caret.y - avatar.center().y).abs() < px(0.5));
    assert_eq!(painted_carets(&editor, cx).len(), 1);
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
    // The "New Thread" menu is in the Threads header, which shows with a thread without project.
    env.without_project();
    let (window, cx) = env.open(cx);
    open_thread(&window, thread, cx);

    until(cx, |cx| shows(cx, "section-threads".to_owned()));
    let header = bounds(cx, "section-threads".to_owned()).center();
    cx.simulate_mouse_move(header, None, Modifiers::none());
    let button = bounds(cx, "sidebar-new-thread-threads".to_owned()).center();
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
    let after_four = laid_out_caret(&editor, cx);
    cx.simulate_input("mm");
    let after_six = laid_out_caret(&editor, cx);
    assert!(
        after_six.x > after_four.x,
        "the caret moved right with the text: {after_four:?} then {after_six:?}"
    );
    assert_eq!(after_six.y, after_four.y, "and stayed on the same line");

    cx.simulate_keystrokes("left left left left left left");
    let at_start = laid_out_caret(&editor, cx);
    assert!(at_start.x < after_four.x, "and followed the keys back");
}

/// All three lines use the same inset and the same native cursor geometry.
fn the_caret_of_the_first_line_sits_where_the_editor_puts_it_on_the_next_ones(
    window: &Entity<TramaWindow>,
    cx: &mut VisualTestContext,
) {
    let view = focused_view(window, cx);
    let editor = view.read_with(cx, |view, _| view.editor().clone());
    view.update_in(cx, |view, window, cx| {
        view.set_draft("aaa\naaa\naaa", window, cx);
    });

    let first_line = caret_at(&view, &editor, 1, cx);
    let first_line_next = caret_at(&view, &editor, 2, cx);
    let second_line = caret_at(&view, &editor, 5, cx);
    let second_line_next = caret_at(&view, &editor, 6, cx);
    let third_line = caret_at(&view, &editor, 9, cx);
    assert_eq!(first_line.x, second_line.x);
    assert_eq!(first_line_next.x, second_line_next.x);
    assert!(first_line_next.x > first_line.x);
    assert!(((second_line.y - first_line.y) - (third_line.y - second_line.y)).abs() < px(0.5));
    let avatar = cx
        .debug_bounds("composer-avatar")
        .expect("the draft has its avatar");
    assert!(
        (first_line.y - avatar.center().y).abs() < px(0.5),
        "the caret and the avatar are on the same line: {first_line:?} and {avatar:?}"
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

/// Puts the caret at the byte offset in the draft and draws the window.
fn caret_at(
    view: &Entity<ThreadView>,
    editor: &Entity<Editor>,
    offset: usize,
    cx: &mut VisualTestContext,
) -> Point<gpui::Pixels> {
    view.update_in(cx, |view, window, cx| {
        let start = view.transcript_text(cx).len() - view.draft_text(cx).len();
        view.move_caret_to(start + offset, window, cx);
    });
    laid_out_caret(editor, cx)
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
        painted_carets(&editor, cx).len() == 1,
        "the focused composer draws it"
    );

    cx.update(Window::blur);
    cx.run_until_parked();
    assert!(
        painted_carets(&editor, cx).is_empty(),
        "the composer without the focus draws none"
    );

    view.update_in(cx, ThreadView::focus_composer);
    cx.run_until_parked();
    assert_eq!(painted_carets(&editor, cx).len(), 1, "and draws it again");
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

    let message = view.read_with(cx, |view, _| view.document().prompts[0].message);
    view.update_in(cx, |view, window, cx| {
        view.move_caret_to(0, window, cx);
        view.edit_prompt(message, window, cx);
    });
    cx.simulate_input("Re");
    let caret = laid_out_caret(&editor, cx);
    let avatar = bounds(cx, "user-avatar".to_owned());
    assert!((caret.y - avatar.center().y).abs() < px(0.5));
    assert!(
        view.read_with(cx, ThreadView::transcript_text)
            .starts_with("ReCheck the build")
    );
    assert_eq!(painted_carets(&editor, cx).len(), 1);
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

    for (view, other) in [(&first, &second), (&second, &first)] {
        let editor = view.read_with(cx, |view, _| view.editor().clone());
        let other_editor = other.read_with(cx, |view, _| view.editor().clone());
        view.update_in(cx, |view, window, cx| {
            view.focus_composer(window, cx);
            view.move_caret_to(0, window, cx);
        });
        assert_eq!(painted_carets(&editor, cx).len(), 1);
        assert!(painted_carets(&other_editor, cx).is_empty());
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
    cx.simulate_input("a");
    cx.simulate_keystrokes("left");
    let size_of = |shape, cx: &mut VisualTestContext| {
        editor.update(cx, |editor, cx| editor.set_cursor_shape(shape, cx));
        painted_carets(&editor, cx)
            .into_iter()
            .map(|quad| quad.bounds)
            .reduce(|bounds, next| bounds.union(&next))
            .expect("the cursor paints a quad")
            .size
    };

    let bar = size_of(CursorShape::Bar, cx);
    let block = size_of(CursorShape::Block, cx);
    let hollow = size_of(CursorShape::Hollow, cx);
    let underline = size_of(CursorShape::Underline, cx);

    let two_pixels = cx.update(|window, _| px(2.).scale(window.scale_factor()));
    assert_eq!(bar.width, two_pixels, "the bar is two pixels wide");
    assert!(block.width > bar.width, "the block covers a letter");
    assert_eq!(block, hollow, "the hollow one has the block's size");
    assert_eq!(
        underline.height, two_pixels,
        "the underline is two pixels high"
    );
    assert!(underline.height < bar.height);
}

#[gpui::test]
fn selections_across_the_first_line_draw_their_heads(cx: &mut TestAppContext) {
    let env = Env::new();
    let thread = env.without_project();
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);
    let editor = view.read_with(cx, |view, _| view.editor().clone());
    view.update_in(cx, |view, window, cx| {
        view.set_draft("abcd\nabcd", window, cx);
    });
    let first_line = caret_at(&view, &editor, 1, cx);
    let second_line = caret_at(&view, &editor, 6, cx);

    cx.simulate_keystrokes("shift-left shift-left shift-left shift-left shift-left");
    assert_eq!(view.read_with(cx, ThreadView::selected_range), 1..6);
    assert_eq!(laid_out_caret(&editor, cx), first_line);
    assert_eq!(painted_carets(&editor, cx).len(), 1);

    caret_at(&view, &editor, 1, cx);
    cx.simulate_keystrokes("shift-right shift-right shift-right shift-right shift-right");
    assert_eq!(view.read_with(cx, ThreadView::selected_range), 1..6);
    assert_eq!(laid_out_caret(&editor, cx), second_line);
    assert_eq!(painted_carets(&editor, cx).len(), 1);
}

#[gpui::test]
fn two_carets_paint_on_the_first_line_of_the_draft(cx: &mut TestAppContext) {
    let env = Env::new();
    let thread = env.without_project();
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);
    let editor = view.read_with(cx, |view, _| view.editor().clone());
    view.update_in(cx, |view, window, cx| view.set_draft("abcd", window, cx));
    editor.update_in(cx, |editor, window, cx| {
        editor.change_selections(SelectionEffects::no_scroll(), window, cx, |selections| {
            selections.select_ranges([1, 3].map(|byte| {
                let at = MultiBufferOffset(byte);
                at..at
            }));
        });
    });

    let carets = painted_carets(&editor, cx);
    assert_eq!(carets.len(), 2);
    assert_eq!(carets[0].bounds.top(), carets[1].bounds.top());
    assert_ne!(carets[0].bounds.left(), carets[1].bounds.left());
}

#[gpui::test]
fn the_caret_is_drawn_during_and_after_ime_composition(cx: &mut TestAppContext) {
    let env = Env::new();
    let thread = env.without_project();
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);
    let editor = view.read_with(cx, |view, _| view.editor().clone());
    let empty = laid_out_caret(&editor, cx);
    editor.update_in(cx, |editor, window, cx| {
        editor.replace_and_mark_text_in_range(None, "a", Some(1..1), window, cx);
        assert_eq!(editor.marked_text_range(window, cx), Some(0..1));
    });
    let marked = laid_out_caret(&editor, cx);
    assert_eq!(marked.y, empty.y);
    assert!(marked.x > empty.x);
    assert_eq!(painted_carets(&editor, cx).len(), 1);

    editor.update_in(cx, |editor, window, cx| {
        editor.replace_text_in_range(None, "á", window, cx);
        assert_eq!(editor.marked_text_range(window, cx), None);
    });
    assert_eq!(view.read_with(cx, ThreadView::draft_text), "á");
    assert_eq!(laid_out_caret(&editor, cx).y, marked.y);
    assert_eq!(painted_carets(&editor, cx).len(), 1);
}

#[gpui::test]
fn the_avatar_stays_on_the_first_visual_line_when_the_draft_wraps_and_scrolls(
    cx: &mut TestAppContext,
) {
    let env = Env::new();
    let thread = env.without_project();
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);
    let editor = view.read_with(cx, |view, _| view.editor().clone());
    let draft = "linha longa ".repeat(240);
    view.update_in(cx, |view, window, cx| view.set_draft(&draft, window, cx));

    let first = caret_at(&view, &editor, 1, cx);
    let avatar = bounds(cx, "composer-avatar".to_owned());
    assert!((first.y - avatar.center().y).abs() < px(0.5));
    let wrapped = caret_at(&view, &editor, 140, cx);
    assert!(wrapped.y > first.y);
    assert_eq!(bounds(cx, "composer-avatar".to_owned()), avatar);
    assert_eq!(painted_carets(&editor, cx).len(), 1);

    editor.update_in(cx, |editor, window, cx| {
        editor.set_scroll_position(point(0., 4.5), window, cx);
    });
    draw(cx);
    assert!(cx.debug_bounds("composer-avatar").is_none());
    assert!(painted_carets(&editor, cx).is_empty());

    let returned = caret_at(&view, &editor, 1, cx);
    let first_character = character(&view, 0, cx);
    let avatar = bounds(cx, "composer-avatar".to_owned());
    assert!((returned.y - avatar.center().y).abs() < px(0.5));
    assert!(avatar.right() < first_character.left());
}

#[gpui::test]
fn the_caret_on_the_first_line_blinks_with_the_editor(cx: &mut TestAppContext) {
    let clock = cx.executor();
    let env = Env::new();
    let thread = env.without_project();
    let (window, cx) = env.open(cx);
    cx.update(|window, cx| {
        window.activate_window();
        cx.update_global(|store: &mut settings::SettingsStore, cx| {
            let mut settings: serde_json::Value =
                serde_json::from_str(trama_app::style::SETTINGS).unwrap();
            settings["cursor_blink"] = true.into();
            store
                .set_user_settings(&settings.to_string(), cx)
                .result()
                .unwrap();
        });
    });
    let view = open_thread(&window, thread, cx);
    let editor = view.read_with(cx, |view, _| view.editor().clone());
    assert_eq!(painted_carets(&editor, cx).len(), 1);

    // Advance the test executor's clock by one Zed blink interval, without a real-time wait.
    let interval = std::time::Duration::from_millis(500);
    clock.advance_clock(interval);
    assert!(painted_carets(&editor, cx).is_empty());
    clock.advance_clock(interval);
    assert_eq!(painted_carets(&editor, cx).len(), 1);
}
