//! "Add Project to Thread" in the composer bar (#150, L31), in the GPUI test context with the
//! runtime inside the app: ⌘⇧A opens the menu of the other projects, choosing one attaches it and
//! the bar shows it, "Open Git Project…" attaches the folder the system dialog picks, a project the
//! thread already has is refused with the reference's message, a project attached by the runtime
//! shows too, and the chip's button takes the project out of the thread. "Search projects…"
//! filters the menu, and ↩ attaches the first project that matches (#160).

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::path::{Path, PathBuf};

use gpui::{Entity, Modifiers, VisualTestContext};
use trama_app::{ThreadView, TramaWindow};
use trama_core::ThreadId;

use crate::common::{Env, answer, bounds, shows, until};

/// Opens the thread from the sidebar and waits for its place.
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
                store.thread() == thread && store.loaded() && store.place().is_some()
            })
        })
    });
    window.read_with(cx, |window, _| window.thread_view().cloned().unwrap())
}

fn click(cx: &mut VisualTestContext, selector: &str) {
    let at = bounds(cx, selector.to_owned()).center();
    cx.simulate_click(at, Modifiers::none());
}

/// Another project of the instance, outside the thread's.
fn other_project(env: &Env, name: &str) -> PathBuf {
    let dir = fs::canonicalize(env.dir.path()).unwrap().join(name);
    fs::create_dir_all(&dir).unwrap();
    let runtime = env.runtime().clone();
    let opened = dir.clone();
    env.tokio
        .block_on(
            env.host
                .spawn(async move { runtime.open_workspace(opened).await }),
        )
        .unwrap()
        .unwrap();
    dir
}

/// The roots of the projects the runtime keeps attached to the thread.
fn attached(env: &Env, thread: ThreadId) -> Vec<PathBuf> {
    let runtime = env.runtime().clone();
    env.tokio
        .block_on(
            env.host
                .spawn(async move { runtime.thread_attachments(thread).await }),
        )
        .unwrap()
        .unwrap()
        .into_iter()
        .map(|member| member.root)
        .collect()
}

#[gpui::test]
fn cmd_shift_a_attaches_a_project_and_the_bar_shows_it(cx: &mut gpui::TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("Done."));
    let thread = env.answered("Look at both");
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);
    // A project added after the thread opened is offered too.
    let api = other_project(&env, "api");

    cx.simulate_keystrokes("cmd-shift-a");
    until(cx, |cx| shows(cx, "add-project-api".to_owned()));

    assert!(view.read_with(cx, |view, _| view.add_project_menu_open()));
    assert!(shows(cx, "add-project-open-folder".to_owned()));
    assert!(!shows(cx, "add-project-project".to_owned()));
    click(cx, "add-project-api");
    until(cx, |cx| shows(cx, "bar-attached-api".to_owned()));
    assert_eq!(attached(&env, thread), [api]);
    assert!(shows(cx, "bar-checkout".to_owned()));
}

#[gpui::test]
fn a_project_the_runtime_attaches_shows_and_its_button_takes_it_out(cx: &mut gpui::TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("Done."));
    let thread = env.answered("Look at both");
    let web = fs::canonicalize(env.dir.path()).unwrap().join("web");
    fs::create_dir_all(&web).unwrap();
    let (window, cx) = env.open(cx);
    open_thread(&window, thread, cx);
    assert!(!shows(cx, "bar-attached-web".to_owned()));

    let runtime = env.runtime().clone();
    let dir = web;
    env.tokio
        .block_on(
            env.host
                .spawn(async move { runtime.attach_project(thread, Path::new(&dir), None).await }),
        )
        .unwrap()
        .unwrap();
    until(cx, |cx| shows(cx, "bar-attached-web".to_owned()));

    click(cx, "remove-attached-web");
    until(cx, |cx| !shows(cx, "bar-attached-web".to_owned()));
    assert_eq!(attached(&env, thread), Vec::<PathBuf>::new());
}

#[gpui::test]
fn open_git_project_attaches_the_picked_folder_and_refuses_the_thread_own(
    cx: &mut gpui::TestAppContext,
) {
    let env = Env::new();
    env.server.reply(answer("Done."));
    let thread = env.answered("Look at both");
    let docs = fs::canonicalize(env.dir.path()).unwrap().join("my docs");
    fs::create_dir_all(&docs).unwrap();
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);
    other_project(&env, "new-project");

    click(cx, "bar-add-project");
    until(cx, |cx| shows(cx, "add-project-new-project".to_owned()));
    cx.simulate_keystrokes("down enter");
    until(cx, |cx| cx.did_prompt_for_paths());
    let picked = docs.clone();
    cx.simulate_path_prompt_response(move |options| {
        assert!(options.directories && !options.files);
        Some(vec![picked])
    });
    until(cx, |cx| shows(cx, "bar-attached-my-docs".to_owned()));
    assert_eq!(attached(&env, thread), [docs]);

    cx.simulate_keystrokes("cmd-shift-a");
    until(cx, |cx| shows(cx, "add-project-open-folder".to_owned()));
    click(cx, "add-project-open-folder");
    until(cx, |cx| cx.did_prompt_for_paths());
    let own = fs::canonicalize(env.project()).unwrap();
    cx.simulate_path_prompt_response(move |_| Some(vec![own]));
    until(cx, |cx| {
        view.read_with(cx, |view, cx| {
            view.store()
                .read(cx)
                .error()
                .is_some_and(|error| error.starts_with(trama_app::thread_store::ADD_PROJECT_FAILED))
        })
    });
    assert_eq!(attached(&env, thread).len(), 1);
}

#[gpui::test]
fn search_projects_filters_the_menu_and_enter_attaches_the_first_match(
    cx: &mut gpui::TestAppContext,
) {
    let env = Env::new();
    env.server.reply(answer("Done."));
    let thread = env.answered("Look at both");
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);
    other_project(&env, "api");
    let web = other_project(&env, "web-app");
    other_project(&env, "web-app-tools");

    cx.simulate_keystrokes("cmd-shift-a");
    until(cx, |cx| {
        shows(cx, "add-project-api".to_owned()) && shows(cx, "add-project-web-app".to_owned())
    });
    assert!(shows(cx, "add-project-header".to_owned()));
    assert_eq!(trama_app::thread_view::SEARCH_PROJECTS, "Search projects…");
    cx.simulate_input("web app");
    until(cx, |cx| !shows(cx, "add-project-api".to_owned()));
    assert!(shows(cx, "add-project-web-app".to_owned()));
    assert!(shows(cx, "add-project-web-app-tools".to_owned()));
    assert!(shows(cx, "add-project-open-folder".to_owned()));

    cx.simulate_keystrokes("enter");
    until(cx, |cx| shows(cx, "bar-attached-web-app".to_owned()));
    assert_eq!(attached(&env, thread), [web]);
    assert!(!view.read_with(cx, |view, _| view.add_project_menu_open()));

    // Nothing matches: no project is listed, and the folder picker stays.
    cx.simulate_keystrokes("cmd-shift-a");
    until(cx, |cx| shows(cx, "add-project-api".to_owned()));
    cx.simulate_input("zzz");
    until(cx, |cx| shows(cx, "add-project-no-matches".to_owned()));
    assert!(!shows(cx, "add-project-api".to_owned()));
    assert!(shows(cx, "add-project-open-folder".to_owned()));
    cx.simulate_keystrokes("escape");
    until(cx, |cx| {
        !view.read_with(cx, |view, _| view.add_project_menu_open())
    });
    assert_eq!(attached(&env, thread).len(), 1);
}

#[gpui::test]
fn the_arrows_move_over_the_projects_of_the_menu(cx: &mut gpui::TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("Done."));
    let thread = env.answered("Look at both");
    let (window, cx) = env.open(cx);
    open_thread(&window, thread, cx);
    let api = other_project(&env, "api");
    other_project(&env, "web-app");

    cx.simulate_keystrokes("cmd-shift-a");
    until(cx, |cx| {
        shows(cx, "add-project-api".to_owned()) && shows(cx, "add-project-web-app".to_owned())
    });
    // The most recently opened first: "web-app", then "api", then the folder picker.
    cx.simulate_keystrokes("down down up enter");
    until(cx, |cx| shows(cx, "bar-attached-api".to_owned()));
    assert_eq!(attached(&env, thread), [api]);
}

#[gpui::test]
fn the_arrows_scroll_the_selected_project_into_view(cx: &mut gpui::TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("Done."));
    let thread = env.answered("Look at both");
    other_project(&env, "project-first");
    for index in 0..18 {
        other_project(&env, &format!("project-{index:02}"));
    }
    // The menu lists the most recently opened first; projects opened in the same millisecond
    // come in any order, so the last row is whichever the runtime lists last.
    let runtime = env.runtime().clone();
    let bottom = env
        .tokio
        .block_on(
            env.host
                .spawn(async move { runtime.attachable_projects(thread).await }),
        )
        .unwrap()
        .unwrap()
        .pop()
        .unwrap();
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);
    // ⌘⇧A opens the menu of the bar's button, which comes with the thread's place (#180).
    until(cx, |cx| shows(cx, "bar-add-project".to_owned()));

    cx.simulate_keystrokes("cmd-shift-a");
    let last = format!("add-project-{}", bottom.name);
    // The arrows move the menu's selection once the menu has the keyboard, which it takes when
    // it is drawn, a frame that a loaded machine draws late (#180).
    until(cx, |cx| {
        shows(cx, last.clone())
            && cx.update(|window, cx| view.read(cx).add_project_menu_focused(window, cx))
    });
    let list = bounds(cx, "search-menu-rows".to_owned());
    assert!(bounds(cx, last.clone()).top() >= list.bottom());

    cx.simulate_keystrokes("down ".repeat(18).trim_end());
    // The list scrolls on a later frame, which a loaded machine draws late.
    until(cx, |cx| {
        let list = bounds(cx, "search-menu-rows".to_owned());
        let selected = bounds(cx, last.clone());
        selected.top() >= list.top() && selected.bottom() <= list.bottom()
    });
    cx.simulate_keystrokes("enter");
    until(cx, |cx| shows(cx, format!("bar-attached-{}", bottom.name)));
    assert_eq!(attached(&env, thread), [bottom.root]);
}
