//! The attribution highlights of a file tab (#209, L151, L37), in the GPUI test context: the "…"
//! menu offers "Show Attribution Highlights" once someone in the Trama wrote a line of the file;
//! on, each line takes the color of who wrote it, the thread's edit and the person's in the
//! editor apart, and a pointer resting on a line shows who wrote it.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use editor::{DisplayPoint, display_map::DisplayRow};
use gpui::{
    Entity, Focusable as _, Modifiers, Pixels, Point, TestAppContext, VisualTestContext, point, px,
};
use serde_json::json;
use trama_app::file_tab::{
    ATTRIBUTION_HOVER_DELAY, FileTab, HIDE_ATTRIBUTION_HIGHLIGHTS, SHOW_ATTRIBUTION_HIGHLIGHTS,
    YOU, display_option_labels, display_options_menu,
};
use trama_app::{ToggleAttributionHighlights, ToggleProjectPanel};
use ui::ContextMenu;

use crate::common::anthropic::{message_end, message_start};
use crate::common::{Env, Reply, answer, open_thread, shows, tool_use_block, until};
use crate::file_pane::{active, choose, open_in_tree, write};

/// The labels of the "…" menu of the tab.
fn menu_labels(tab: &Entity<FileTab>, cx: &VisualTestContext) -> Vec<&'static str> {
    tab.read_with(cx, |tab, _| {
        display_option_labels(tab.options(), tab.attribution_option())
    })
}

fn display_menu(tab: &Entity<FileTab>, cx: &mut VisualTestContext) -> Entity<ContextMenu> {
    let options = tab.read_with(cx, |tab, _| tab.options());
    let tab = tab.downgrade();
    cx.update(|window, cx| display_options_menu(tab, options, window, cx))
}

/// Where the pointer rests on the line of the file, counted from zero.
fn line_position(tab: &Entity<FileTab>, row: u32, cx: &mut VisualTestContext) -> Point<Pixels> {
    let editor = tab.read_with(cx, |tab, _| tab.editor().cloned()).unwrap();
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            let snapshot = editor.snapshot(window, cx);
            let at = DisplayPoint::new(DisplayRow(row), 0);
            let line = editor
                .display_to_pixel_point(at, &snapshot, window, cx)
                .unwrap();
            let bounds = *editor.last_bounds().unwrap();
            point(bounds.left() + px(60.), bounds.top() + line.y + px(4.))
        })
    })
}

fn rest_on(tab: &Entity<FileTab>, row: u32, cx: &mut VisualTestContext) {
    let at = line_position(tab, row, cx);
    cx.simulate_mouse_move(at, None, Modifiers::none());
    cx.run_until_parked();
    cx.executor().advance_clock(ATTRIBUTION_HOVER_DELAY);
    cx.run_until_parked();
}

#[gpui::test]
fn the_highlights_color_each_line_by_who_wrote_it_and_show_the_writer_on_hover(
    cx: &mut TestAppContext,
) {
    let env = Env::new();
    write(&env.project(), "notes.txt", "one\r\ntwo\r\nthree\r\n");
    write(&env.project(), "other.txt", "nobody wrote this\n");
    let edit =
        json!({ "path": "notes.txt", "edits": [{ "old_string": "two", "new_string": "2" }] });
    env.server.reply(Reply::sse(
        message_start("msg_1", 10)
            + &tool_use_block(0, "toolu_1", "edit_file", &edit)
            + &message_end("tool_use", 5),
    ));
    env.server.reply(answer("Edited."));
    let thread = env.answered("Edit the notes");
    let (window, cx) = env.open(cx);
    open_thread(&window, thread, cx);
    cx.dispatch_action(ToggleProjectPanel);
    until(cx, |cx| {
        shows(cx, "project-entry-other.txt".to_owned())
            && shows(cx, "project-entry-notes.txt".to_owned())
    });

    // A file nobody in the Trama wrote does not offer the highlights.
    open_in_tree(&window, cx, "other.txt");
    let other = active(&window, cx).unwrap();
    until(cx, |cx| {
        other.read_with(cx, |tab, cx| tab.text(cx).is_some())
    });
    cx.run_until_parked();
    assert_eq!(
        menu_labels(&other, cx),
        ["Hide Line Numbers", "Enable Soft-Wrap"]
    );

    open_in_tree(&window, cx, "notes.txt");
    let tab = active(&window, cx).unwrap();
    until(cx, |cx| {
        tab.read_with(cx, |tab, _| tab.attribution_available())
    });
    assert!(tab.read_with(cx, |tab, _| tab.attribution_highlights().is_empty()));
    assert_eq!(menu_labels(&tab, cx)[2], SHOW_ATTRIBUTION_HIGHLIGHTS);

    choose(&display_menu(&tab, cx), 2, cx);

    until(cx, |cx| tab.read_with(cx, |tab, _| tab.attribution_shown()));
    assert_eq!(
        tab.read_with(cx, |tab, _| tab.attribution_highlights()),
        [(1..2, 0)]
    );
    let writers = tab.read_with(cx, |tab, _| tab.attribution_writers());
    assert!(writers[0].is_none() && writers[2].is_none(), "{writers:?}");
    assert!(writers[1].as_deref().is_some_and(|name| name != YOU));
    assert_eq!(menu_labels(&tab, cx)[2], HIDE_ATTRIBUTION_HIGHLIGHTS);

    // Only a line with an author opens the attribution popover.
    rest_on(&tab, 1, cx);
    assert!(shows(cx, "file-attribution-popover".to_owned()));
    assert_eq!(
        tab.read_with(cx, |tab, _| tab.attribution_popover()),
        writers[1]
    );
    rest_on(&tab, 0, cx);
    assert!(!shows(cx, "file-attribution-popover".to_owned()));
    assert_eq!(tab.read_with(cx, |tab, _| tab.attribution_popover()), None);

    // The person's edit in the editor is hers, in a color of its own: the colors go in the order
    // the writers appear in the file.
    cx.update(|window, cx| window.focus(&tab.focus_handle(cx), cx));
    cx.simulate_input("typed ");
    until(cx, |_| {
        std::fs::read_to_string(env.project().join("notes.txt")).unwrap()
            == "typed one\r\n2\r\nthree\r\n"
    });
    until(cx, |cx| {
        tab.read_with(cx, |tab, _| {
            tab.attribution_highlights() == [(0..1, 0), (1..2, 1)]
        })
    });
    assert_eq!(
        tab.read_with(cx, |tab, _| tab.attribution_writers())[0].as_deref(),
        Some(YOU)
    );

    write(
        &env.project(),
        "notes.txt",
        "typed one\r\nchanged outside\r\nthree\r\n",
    );
    until(cx, |cx| {
        tab.read_with(cx, |tab, cx| {
            tab.text(cx)
                .is_some_and(|text| text.contains("changed outside"))
                && tab.attribution_highlights() == [(0..1, 0)]
        })
    });

    cx.dispatch_action(ToggleAttributionHighlights);
    until(cx, |cx| {
        tab.read_with(cx, |tab, _| !tab.attribution_shown())
    });
    assert!(tab.read_with(cx, |tab, _| tab.attribution_highlights().is_empty()));
    assert!(!shows(cx, "file-attribution-popover".to_owned()));
}
