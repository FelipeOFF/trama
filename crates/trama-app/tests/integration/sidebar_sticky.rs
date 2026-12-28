//! The section header pinned at the top of the scrolled list (B7 of #164,
//! `m6-reference-shell.md` §5.1), as the reference's `sticky_header`: the header of the rows at the
//! top, pushed up by the next one, clickable with its controls, in the History too.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use gpui::{
    Entity, Modifiers, ScrollDelta, ScrollEvent, TestAppContext, VisualTestContext, point, px, size,
};
use trama_app::TramaWindow;
use trama_core::{ThreadId, WorkspaceId};

use crate::common::{Env, bounds, shows, until};

const STICKY: &str = "sticky-section-header";
/// The height of a header row, which the next one pushes the pinned copy by.
const HEADER: f32 = 27.0;

fn threads_in_the_project(env: &Env, project: WorkspaceId, count: usize) -> Vec<ThreadId> {
    (0..count)
        .map(|_| {
            let runtime = env.runtime().clone();
            env.tokio
                .block_on(
                    env.host
                        .spawn(async move { runtime.create_thread(project).await.unwrap().id }),
                )
                .unwrap()
        })
        .collect()
}

/// Scrolls the list until the top of the row is `below` pixels under the top of the list, where a
/// negative value is above it.
fn scroll_to(cx: &mut VisualTestContext, row: &str, below: f32) {
    let list = bounds(cx, "sidebar-list".to_owned());
    let at = bounds(cx, row.to_owned());
    let delta = list.top() + px(below) - at.top();
    cx.simulate_event(ScrollEvent {
        position: list.center(),
        delta: ScrollDelta::Pixels(point(px(0.), delta)),
        ..Default::default()
    });
    cx.run_until_parked();
}

fn click(cx: &mut VisualTestContext, selector: &str) {
    until(cx, |cx| shows(cx, selector.to_owned()));
    let at = bounds(cx, selector.to_owned()).center();
    cx.simulate_click(at, Modifiers::none());
    cx.run_until_parked();
}

/// A project with threads and as many threads without one, in a window too short for them.
struct Scrolled {
    project: WorkspaceId,
    window: Entity<TramaWindow>,
}

fn scrolled<'a>(env: &Env, cx: &'a mut TestAppContext) -> (Scrolled, &'a mut VisualTestContext) {
    env.workspace_checkout();
    let project = env.workspace();
    threads_in_the_project(env, project, 12);
    for _ in 0..12 {
        env.without_project();
    }
    let (window, cx) = env.open(cx);
    cx.simulate_resize(size(px(1000.), px(360.)));
    until(cx, |cx| shows(cx, format!("project-{project}")));
    (Scrolled { project, window }, cx)
}

#[gpui::test]
fn the_header_of_the_rows_at_the_top_stays_pinned_and_the_next_one_pushes_it(
    cx: &mut TestAppContext,
) {
    let env = Env::new();
    let (Scrolled { project, .. }, cx) = scrolled(&env, cx);
    let row = format!("project-{project}");
    let pinned = format!("sticky-project-{project}");
    assert!(!shows(cx, STICKY.to_owned()));

    // Only "Projects" is scrolled off: it is not pinned.
    scroll_to(cx, &row, 2.);
    assert!(!shows(cx, STICKY.to_owned()));

    scroll_to(cx, &row, -40.);
    let list = bounds(cx, "sidebar-list".to_owned());
    assert_eq!(bounds(cx, STICKY.to_owned()).top(), list.top());
    assert!(shows(cx, pinned.clone()));

    // The "Threads" header arrives: it pushes the project's up.
    scroll_to(cx, "section-threads", 10.);
    let pushed = bounds(cx, STICKY.to_owned());
    assert_eq!(pushed.top(), list.top() + px(10. - HEADER));
    assert!(shows(cx, pinned.clone()));

    scroll_to(cx, "section-threads", -20.);
    assert!(shows(cx, "sticky-section-threads".to_owned()));
    assert!(!shows(cx, pinned));
}

#[gpui::test]
fn the_pinned_header_folds_its_section_and_keeps_its_menus(cx: &mut TestAppContext) {
    let env = Env::new();
    let (Scrolled { project, window }, cx) = scrolled(&env, cx);

    scroll_to(cx, "section-threads", -60.);
    let header = bounds(cx, "sticky-section-threads".to_owned());
    cx.simulate_mouse_move(header.center(), None, Modifiers::none());
    click(cx, "sidebar-new-thread-threads");
    assert!(window.read_with(cx, |window, cx| {
        window.sidebar().read(cx).new_thread_menu_open()
    }));
    cx.simulate_keystrokes("escape");
    cx.simulate_click(point(px(700.), px(200.)), Modifiers::none());
    cx.run_until_parked();

    scroll_to(cx, &format!("project-{project}"), -40.);
    click(cx, &format!("sticky-project-{project}"));
    assert!(window.read_with(cx, |window, cx| {
        window
            .sidebar()
            .read(cx)
            .settings()
            .is_collapsed(&project.to_string())
    }));
}

#[gpui::test]
fn the_history_pins_its_time_sections_too(cx: &mut TestAppContext) {
    let env = Env::new();
    for _ in 0..20 {
        env.without_project();
    }
    let (_window, cx) = env.open(cx);
    cx.simulate_resize(size(px(1000.), px(360.)));
    cx.simulate_keystrokes("cmd-y");
    until(cx, |cx| shows(cx, "section-today".to_owned()));

    let list = bounds(cx, "history-list".to_owned());
    cx.simulate_event(ScrollEvent {
        position: list.center(),
        delta: ScrollDelta::Pixels(point(px(0.), px(-100.))),
        ..Default::default()
    });
    cx.run_until_parked();

    assert!(shows(cx, "sticky-section-today".to_owned()));
}
