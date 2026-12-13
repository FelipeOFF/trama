//! "New Thread in" a project (#156): the menu of the sidebar's "New Thread" button lists the
//! projects and "No Project", the context menu of a project has "New Thread in…", and the thread
//! is born empty in the project, with its isolated checkout born with its first turn.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::PathBuf;

use gpui::{
    Entity, Modifiers, MouseButton, ScrollDelta, ScrollEvent, ScrollSource, TestAppContext,
    TouchPhase, VisualTestContext, point, px,
};
use trama_app::{ThreadView, TramaWindow};
use trama_core::{ThreadId, WorkspaceId};

use crate::common::{Env, answer, bounds, shows, until};

/// The instance's settings: the new threads work in an isolated checkout.
fn isolated(env: &Env) {
    std::fs::write(
        env.settings_file(),
        r#"{ "workspace": { "new_thread_checkout": "isolated" } }"#,
    )
    .unwrap();
}

/// Opens the directory as a project of the instance, with no thread.
fn add_project(env: &Env, dir: PathBuf) -> WorkspaceId {
    std::fs::create_dir_all(&dir).unwrap();
    let runtime = env.runtime().clone();
    env.tokio
        .block_on(
            env.host
                .spawn(async move { runtime.open_workspace(dir).await.unwrap() }),
        )
        .unwrap()
        .opened
        .workspace
        .id
}

/// Where the thread's isolated checkout is, if it has one.
fn isolation(env: &Env, thread: ThreadId) -> Option<PathBuf> {
    let runtime = env.runtime().clone();
    env.tokio
        .block_on(
            env.host
                .spawn(async move { runtime.thread_isolation(thread).await.unwrap() }),
        )
        .unwrap()
        .map(|isolation| isolation.root)
}

fn open_view(window: &Entity<TramaWindow>, cx: &VisualTestContext) -> Option<Entity<ThreadView>> {
    window.read_with(cx, |window, _| window.thread_view().cloned())
}

fn open_thread(window: &Entity<TramaWindow>, cx: &VisualTestContext) -> Option<ThreadId> {
    open_view(window, cx).map(|view| view.read_with(cx, |view, cx| view.store().read(cx).thread()))
}

/// The projects of the sidebar with their threads, by id.
fn listed(
    window: &Entity<TramaWindow>,
    cx: &VisualTestContext,
) -> Vec<(WorkspaceId, Vec<ThreadId>)> {
    window.read_with(cx, |window, cx| {
        window
            .sidebar()
            .read(cx)
            .data()
            .projects
            .iter()
            .map(|project| {
                let threads = project.threads.iter().map(|row| row.id).collect();
                (project.id, threads)
            })
            .collect()
    })
}

/// Opens the "New Thread" menu of the Threads section, the header that has the button now that
/// the one of Projects adds projects (#216). The section shows once a thread has no project.
fn open_new_thread_menu(cx: &mut VisualTestContext) {
    until(cx, |cx| shows(cx, "section-threads".to_owned()));
    let top = bounds(cx, "section-projects".to_owned()).center();
    cx.simulate_event(ScrollEvent {
        position: top,
        delta: ScrollDelta::Pixels(point(px(0.), px(-20000.))),
        modifiers: Modifiers::none(),
        touch_phase: TouchPhase::Moved,
        source: ScrollSource::Pointer,
    });
    let height = cx.update(|window, _| window.viewport_size().height);
    until(cx, |cx| {
        bounds(cx, "section-threads".to_owned()).bottom() < height - px(40.)
    });
    let header = bounds(cx, "section-threads".to_owned()).center();
    cx.simulate_mouse_move(header, None, Modifiers::none());
    let button = bounds(cx, "sidebar-new-thread-threads".to_owned()).center();
    cx.simulate_click(button, Modifiers::none());
    until(cx, |cx| shows(cx, "new-thread-menu".to_owned()));
}

fn choice(workspace: WorkspaceId) -> String {
    format!("new-thread-project-{workspace}")
}

#[gpui::test]
fn new_thread_in_lists_the_projects_and_no_project(cx: &mut TestAppContext) {
    let env = Env::new();
    let project = add_project(&env, env.project());
    let other = add_project(&env, env.dir.path().join("other"));
    env.without_project();
    let (_window, cx) = env.open(cx);
    until(cx, |cx| shows(cx, format!("project-{other}")));

    open_new_thread_menu(cx);

    assert!(shows(cx, "new-thread-in".to_owned()));
    let first = bounds(cx, choice(other));
    let second = bounds(cx, choice(project));
    let none = bounds(cx, "new-thread-no-project".to_owned());
    assert!(
        first.origin.y < second.origin.y && second.origin.y < none.origin.y,
        "the projects, in the sidebar's order, and then No Project"
    );
}

#[gpui::test]
fn with_one_project_the_menu_has_it_and_no_project(cx: &mut TestAppContext) {
    let env = Env::new();
    let project = add_project(&env, env.project());
    let (window, cx) = env.open(cx);
    until(cx, |cx| shows(cx, format!("project-{project}")));
    assert!(!shows(cx, "section-threads".to_owned()));

    let header = bounds(cx, "section-projects".to_owned()).center();
    cx.simulate_mouse_move(header, None, Modifiers::none());
    until(cx, |cx| shows(cx, "sidebar-new-thread-projects".to_owned()));
    let button = bounds(cx, "sidebar-new-thread-projects".to_owned()).center();
    cx.simulate_click(button, Modifiers::none());
    until(cx, |cx| shows(cx, "new-thread-menu".to_owned()));

    assert!(shows(cx, choice(project)));
    let no_project = bounds(cx, "new-thread-no-project".to_owned()).center();
    cx.simulate_click(no_project, Modifiers::none());
    until(cx, |cx| {
        open_thread(&window, cx).is_some() && shows(cx, "section-threads".to_owned())
    });
}

#[gpui::test]
fn a_long_project_menu_scrolls_to_no_project(cx: &mut TestAppContext) {
    let env = Env::new();
    let projects: Vec<_> = (0..60)
        .map(|i| add_project(&env, env.dir.path().join(format!("project-{i}"))))
        .collect();
    env.without_project();
    let (window, cx) = env.open(cx);
    until(cx, |cx| listed(&window, cx).len() == projects.len());

    open_new_thread_menu(cx);
    let menu = bounds(cx, "new-thread-menu".to_owned());
    let last = "new-thread-no-project".to_owned();
    assert!(bounds(cx, last.clone()).origin.y > menu.bottom());

    cx.simulate_event(ScrollEvent {
        position: menu.center(),
        delta: ScrollDelta::Pixels(point(px(0.), px(-4000.))),
        modifiers: Modifiers::none(),
        touch_phase: TouchPhase::Moved,
        source: ScrollSource::Pointer,
    });
    until(cx, |cx| bounds(cx, last.clone()).bottom() <= menu.bottom());
    let item = bounds(cx, last).center();
    cx.simulate_click(item, Modifiers::none());
    until(cx, |cx| open_thread(&window, cx).is_some());
    assert!(!shows(cx, "new-thread-menu".to_owned()));
}

#[gpui::test]
fn choosing_a_project_opens_an_empty_thread_whose_first_turn_isolates_it(cx: &mut TestAppContext) {
    let env = Env::new();
    isolated(&env);
    let project = add_project(&env, env.project());
    let other = add_project(&env, env.dir.path().join("other"));
    env.server.reply(answer("Done."));
    env.without_project();
    let (window, cx) = env.open(cx);
    until(cx, |cx| shows(cx, format!("project-{other}")));

    open_new_thread_menu(cx);
    let item = bounds(cx, choice(project)).center();
    cx.simulate_click(item, Modifiers::none());

    until(cx, |cx| open_thread(&window, cx).is_some());
    let thread = open_thread(&window, cx).unwrap();
    assert!(!shows(cx, "new-thread-menu".to_owned()));
    until(cx, |cx| {
        listed(&window, cx).contains(&(project, vec![thread]))
    });
    assert!(listed(&window, cx).contains(&(other, Vec::new())));
    assert!(shows(cx, format!("thread-{thread}")));
    assert!(window.read_with(cx, |window, _| window.open_thread_title()
        == Some("Untitled Thread")));
    assert_eq!(isolation(&env, thread), None, "an empty thread has no copy");

    let view = open_view(&window, cx).unwrap();
    until(cx, |cx| {
        view.read_with(cx, |view, cx| view.store().read(cx).loaded())
    });
    cx.simulate_input("Fix the parser");
    cx.simulate_keystrokes(trama_app::composer_settings::send_keys());
    until(cx, |cx| {
        view.read_with(cx, |view, cx| {
            !view.store().read(cx).is_running() && view.document().text.ends_with("Done.")
        })
    });

    let copy = isolation(&env, thread).expect("the first turn made the copy");
    let instance = env.runtime().instance().dir().canonicalize().unwrap();
    assert!(copy.starts_with(instance.join("checkouts")), "{copy:?}");
}

#[gpui::test]
fn new_thread_in_from_the_project_menu_creates_the_thread_in_that_project(cx: &mut TestAppContext) {
    let env = Env::new();
    let project = add_project(&env, env.project());
    let other = add_project(&env, env.dir.path().join("other"));
    let (window, cx) = env.open(cx);
    until(cx, |cx| shows(cx, format!("project-{other}")));

    let elsewhere = bounds(cx, format!("project-{project}")).center();
    cx.simulate_mouse_down(elsewhere, MouseButton::Right, Modifiers::none());
    until(cx, |cx| shows(cx, "project-menu-new-thread".to_owned()));
    let away = gpui::point(gpui::px(600.), gpui::px(300.));
    cx.simulate_mouse_down(away, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(away, MouseButton::Left, Modifiers::none());
    until(cx, |cx| !shows(cx, "project-menu-new-thread".to_owned()));

    let row = bounds(cx, format!("project-{other}")).center();
    cx.simulate_mouse_down(row, MouseButton::Right, Modifiers::none());
    cx.simulate_mouse_up(row, MouseButton::Right, Modifiers::none());
    until(cx, |cx| shows(cx, "project-menu-new-thread".to_owned()));
    let item = bounds(cx, "project-menu-new-thread".to_owned()).center();
    cx.simulate_click(item, Modifiers::none());

    until(cx, |cx| open_thread(&window, cx).is_some());
    let thread = open_thread(&window, cx).unwrap();
    assert!(!shows(cx, "project-menu-new-thread".to_owned()));
    until(cx, |cx| {
        listed(&window, cx).contains(&(other, vec![thread]))
    });
    assert!(listed(&window, cx).contains(&(project, Vec::new())));
}
