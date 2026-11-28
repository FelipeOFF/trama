//! The "Work In" menu of the checkout chip (#160), as the reference's: an empty thread of a
//! project chooses where its first turn works, in an isolated checkout or in the local checkout,
//! over the `workspace.new_thread_checkout` setting; once the agent used the project, the choice
//! is fixed, with the reference's note.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::PathBuf;

use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext};
use trama_app::ThreadView;
use trama_app::thread_view::WORK_IN_LOCKED;
use trama_core::ThreadId;
use trama_runtime::CheckoutMode;

use crate::common::{Env, answer, bounds, open_thread, shows, until};

fn click(cx: &mut VisualTestContext, selector: &str) {
    let at = bounds(cx, selector.to_owned()).center();
    cx.simulate_click(at, Modifiers::none());
}

/// An empty thread of the env's project.
fn empty_thread(env: &Env) -> ThreadId {
    env.workspace_checkout();
    let runtime = env.runtime().clone();
    let workspace = env.workspace();
    env.tokio
        .block_on(
            env.host
                .spawn(async move { runtime.create_thread(workspace).await.unwrap() }),
        )
        .unwrap()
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

fn work_in(view: &Entity<ThreadView>, cx: &VisualTestContext) -> Option<CheckoutMode> {
    view.read_with(cx, |view, cx| view.store().read(cx).work_in())
}

fn open_menu(cx: &mut VisualTestContext) {
    click(cx, "bar-checkout");
    until(cx, |cx| shows(cx, "work-in-menu".to_owned()));
}

fn send(view: &Entity<ThreadView>, text: &str, answered: &str, cx: &mut VisualTestContext) {
    cx.simulate_input(text);
    cx.simulate_keystrokes(trama_app::composer_settings::send_keys());
    until(cx, |cx| {
        view.read_with(cx, |view, cx| {
            !view.store().read(cx).is_running() && view.document().text.ends_with(answered)
        })
    });
}

#[gpui::test]
fn an_empty_thread_works_where_work_in_says(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("Done."));
    let thread = empty_thread(&env);
    let other = empty_thread(&env);
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);
    until(cx, |cx| work_in(&view, cx).is_some());
    // As the setting says, local by default.
    assert_eq!(work_in(&view, cx), Some(CheckoutMode::Local));

    open_menu(cx);
    assert!(shows(cx, "work-in-local-checked".to_owned()));
    assert!(shows(cx, "work-in-isolated".to_owned()));
    assert!(!shows(cx, "work-in-locked".to_owned()));
    click(cx, "work-in-isolated");
    until(cx, |cx| !shows(cx, "work-in-menu".to_owned()));
    assert_eq!(work_in(&view, cx), Some(CheckoutMode::Isolated));
    assert!(shows(cx, "bar-work-in-isolated".to_owned()));

    drop(view);
    open_thread(&window, other, cx);
    let view = open_thread(&window, thread, cx);
    until(cx, |cx| work_in(&view, cx) == Some(CheckoutMode::Isolated));

    view.update_in(cx, ThreadView::focus_composer);
    send(&view, "Fix the parser", "Done.", cx);
    let copy = isolation(&env, thread).expect("the first turn made the copy");
    let instance = env.runtime().instance().dir().canonicalize().unwrap();
    assert!(copy.starts_with(instance.join("checkouts")), "{copy:?}");

    // The agent used the project: the choice is fixed.
    until(cx, |cx| {
        view.read_with(cx, |view, cx| {
            let store = view.store().read(cx);
            store.work_in_locked() && store.place().is_some_and(|place| place.isolated)
        })
    });
    open_menu(cx);
    assert!(shows(cx, "work-in-isolated-checked".to_owned()));
    assert!(shows(cx, "work-in-locked".to_owned()));
    click(cx, "work-in-local");
    assert_eq!(work_in(&view, cx), Some(CheckoutMode::Isolated));
}

#[gpui::test]
fn work_in_starts_from_the_setting_and_local_overrides_it(cx: &mut TestAppContext) {
    let env = Env::new();
    std::fs::write(
        env.settings_file(),
        r#"{ "workspace": { "new_thread_checkout": "isolated" } }"#,
    )
    .unwrap();
    env.server.reply(answer("Done."));
    let thread = empty_thread(&env);
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);
    until(cx, |cx| work_in(&view, cx) == Some(CheckoutMode::Isolated));

    open_menu(cx);
    assert!(shows(cx, "work-in-isolated-checked".to_owned()));
    click(cx, "work-in-local");
    until(cx, |cx| work_in(&view, cx) == Some(CheckoutMode::Local));

    view.update_in(cx, ThreadView::focus_composer);
    send(&view, "Stay here", "Done.", cx);
    assert_eq!(isolation(&env, thread), None);
    until(cx, |cx| {
        view.read_with(cx, |view, cx| view.store().read(cx).work_in_locked())
    });
    assert_eq!(work_in(&view, cx), Some(CheckoutMode::Local));
}

#[gpui::test]
fn a_thread_the_agent_used_shows_why_work_in_cannot_change(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("Done."));
    let thread = env.answered("Look around");
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);
    until(cx, |cx| work_in(&view, cx).is_some());

    open_menu(cx);
    assert!(shows(cx, "work-in-local-checked".to_owned()));
    assert!(shows(cx, "work-in-locked".to_owned()));
    assert!(WORK_IN_LOCKED.contains("cannot be changed"));
    click(cx, "work-in-isolated");
    assert_eq!(work_in(&view, cx), Some(CheckoutMode::Local));
    assert_eq!(isolation(&env, thread), None);
}

#[gpui::test]
fn a_thread_without_a_project_has_no_work_in(cx: &mut TestAppContext) {
    let env = Env::new();
    let thread = env.without_project();
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);
    until(cx, |cx| {
        view.read_with(cx, |view, cx| view.store().read(cx).place().is_some())
    });
    assert_eq!(work_in(&view, cx), None);
    assert!(!shows(cx, "bar-checkout".to_owned()));
}

#[gpui::test]
fn the_work_in_menu_shows_the_isolated_copy_of_a_virtual_workspace(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("Done."));
    let runtime = env.runtime().clone();
    let project = env.project();
    let thread = env
        .tokio
        .block_on(env.host.spawn(async move {
            let workspace = runtime
                .create_virtual_workspace("Services", &[("service".to_owned(), project)])
                .await
                .unwrap()
                .opened
                .workspace
                .id;
            runtime.create_thread(workspace).await.unwrap().id
        }))
        .unwrap();
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);
    until(cx, |cx| work_in(&view, cx) == Some(CheckoutMode::Local));

    open_menu(cx);
    click(cx, "work-in-isolated");
    until(cx, |cx| !shows(cx, "work-in-menu".to_owned()));
    view.update_in(cx, ThreadView::focus_composer);
    send(&view, "Look at the service", "Done.", cx);
    assert!(isolation(&env, thread).is_some());

    until(cx, |cx| work_in(&view, cx) == Some(CheckoutMode::Isolated));
    open_menu(cx);
    assert!(shows(cx, "work-in-isolated-checked".to_owned()));
    assert!(shows(cx, "work-in-locked".to_owned()));
}
