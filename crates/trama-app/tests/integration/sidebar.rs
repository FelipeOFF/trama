//! The sidebar in the GPUI test context, with the runtime inside the app over the fake provider:
//! the projects and threads of the instance, their status, live, and the choices kept in the
//! settings.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use gpui::{Modifiers, MouseButton, TestAppContext, point, px};
use std::sync::Arc;
use trama_app::sidebar::REREAD_INTERVAL;
use trama_app::sidebar_settings::{DEFAULT_WIDTH, SidebarSettings};
use trama_core::external::SessionId;
use trama_core::{FixedClock, ThreadId, Timestamp};
use trama_db::Db;

use crate::common::{Env, PATIENCE, Reply, answer, anthropic, bounds, held, shows, until};

fn row(thread: ThreadId) -> String {
    format!("thread-{thread}")
}

fn status(thread: ThreadId, name: &str) -> String {
    format!("thread-status-{thread}-{name}")
}

#[gpui::test]
fn opening_the_app_lists_the_projects_and_threads_with_their_status(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("Done."));
    env.server.reply(failure());
    let idle = env.answered("Check the build");
    let failed = env.answered("Break it");
    let workspace = env.workspace();

    let (window, cx) = env.open(cx);

    assert!(shows(cx, "section-projects".to_owned()));
    assert!(!shows(cx, "section-threads".to_owned()));
    assert!(shows(cx, format!("project-{workspace}")));
    assert!(shows(cx, row(idle)));
    assert!(shows(cx, row(failed)));
    assert!(shows(cx, status(failed, "failed")));
    assert!(!shows(cx, status(idle, "failed")));
    assert!(!shows(cx, status(idle, "running")));
    let projects = window.read_with(cx, |window, cx| window.sidebar().read(cx).data().clone());
    assert_eq!(projects.projects.len(), 1);
    assert_eq!(projects.projects[0].name, "project");
    assert_eq!(
        projects.projects[0]
            .threads
            .iter()
            .map(|thread| thread.id)
            .collect::<Vec<_>>(),
        [failed, idle]
    );
}

/// The reply of a turn that fails.
fn failure() -> Reply {
    anthropic::api_error(400, "invalid_request_error", "bad request")
}

#[gpui::test]
fn a_turn_of_the_app_changes_its_row_as_it_starts_and_ends(cx: &mut TestAppContext) {
    let env = Env::new();
    let (reply, release) = held("Done.");
    env.server.reply(reply);
    let (_window, cx) = env.open(cx);

    let handle = env.start("Check the build");
    let thread = handle.thread();

    until(cx, |cx| shows(cx, status(thread, "running")));
    release.notify_one();
    env.finish(handle);
    until(cx, |cx| !shows(cx, status(thread, "running")));
    assert!(shows(cx, row(thread)));
}

#[gpui::test]
fn a_turn_of_another_process_shows_after_the_reread(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("First."));
    let thread = env.answered("First");
    let (reply, release) = held("Second.");
    env.server.reply(reply);
    let (_window, cx) = env.open(cx);
    let other = env.other_runtime();

    let handle = env
        .tokio
        .block_on(other.prompt_thread(thread, trama_runtime::Prompt::text("Second")))
        .unwrap()
        .started()
        .unwrap();

    until(cx, |cx| {
        cx.executor().advance_clock(REREAD_INTERVAL);
        shows(cx, status(thread, "running"))
    });
    release.notify_one();
    env.finish(handle);
    until(cx, |cx| {
        cx.executor().advance_clock(REREAD_INTERVAL);
        !shows(cx, status(thread, "running"))
    });
}

#[gpui::test]
fn child_threads_sit_folded_below_their_parent(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("Done."));
    let parent = env.answered("Plan the work");
    let child = {
        let mut db = Db::open(
            &env.runtime().instance().database(),
            trama_core::SystemClock,
        )
        .unwrap();
        let version = db.thread(parent).unwrap().mutation_version;
        db.child_thread(parent, &SessionId::new("subagent-1"), version)
            .unwrap()
            .id
    };
    let (_window, cx) = env.open(cx);

    let chevron = format!("thread-children-{parent}");
    assert!(shows(cx, chevron.clone()));
    assert!(!shows(cx, row(child)));

    let at = bounds(cx, chevron).center();
    cx.simulate_click(at, Modifiers::none());
    until(cx, |cx| shows(cx, row(child)));

    let parent_row = bounds(cx, row(parent));
    let child_row = bounds(cx, row(child));
    assert!(child_row.origin.y > parent_row.origin.y);
}

#[gpui::test]
fn without_an_open_thread_the_center_shows_the_tau(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("Done."));
    let thread = env.answered("Check the build");
    let (window, cx) = env.open(cx);

    assert!(shows(cx, "empty-state-logo".to_owned()));
    assert_eq!(
        window.read_with(cx, |window, _| window
            .open_thread_title()
            .map(str::to_owned)),
        None
    );

    let at = bounds(cx, row(thread)).center();
    cx.simulate_click(at, Modifiers::none());
    cx.run_until_parked();

    assert!(!shows(cx, "empty-state-logo".to_owned()));
    let selected = window.read_with(cx, |window, cx| window.sidebar().read(cx).selected());
    assert_eq!(selected, Some(thread));
    assert_eq!(
        window.read_with(cx, |window, _| window
            .open_thread_title()
            .map(str::to_owned)),
        Some(trama_app::sidebar_data::UNTITLED.to_owned())
    );
}

#[gpui::test]
fn the_open_thread_title_follows_the_sidebar_and_archiving_clears_it(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("Done."));
    let thread = env.answered("Check the build");
    let (window, cx) = env.open(cx);
    let at = bounds(cx, row(thread)).center();
    cx.simulate_click(at, Modifiers::none());

    let other = env.other_runtime();
    let mut db = Db::open(&other.instance().database(), trama_core::SystemClock).unwrap();
    let version = db.thread(thread).unwrap().mutation_version;
    db.rename_thread(thread, Some("Build checked"), version)
        .unwrap();
    until(cx, |cx| {
        cx.executor().advance_clock(REREAD_INTERVAL);
        window.read_with(cx, |window, _| {
            window.open_thread_title() == Some("Build checked")
        })
    });

    env.tokio.block_on(other.archive_thread(thread)).unwrap();
    until(cx, |cx| {
        cx.executor().advance_clock(REREAD_INTERVAL);
        shows(cx, "empty-state-logo".to_owned())
    });
    assert!(!shows(cx, row(thread)));
}

#[gpui::test]
fn folding_a_project_hides_its_threads_and_is_kept_in_the_settings(cx: &mut TestAppContext) {
    let env = Env::new();
    std::fs::create_dir_all(env.runtime().instance().dir()).unwrap();
    std::fs::write(env.settings_file(), r#"{ "auto_resume": false }"#).unwrap();
    env.server.reply(answer("Done."));
    let thread = env.answered("Check the build");
    env.seen(thread);
    let workspace = env.workspace();
    let (window, cx) = env.open(cx);

    let at = bounds(cx, format!("project-{workspace}")).center();
    cx.simulate_click(at, Modifiers::none());
    cx.run_until_parked();

    assert!(!shows(cx, row(thread)));
    let saved = SidebarSettings::load(env.settings_file());
    assert!(saved.is_collapsed(&workspace.to_string()));
    let file: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(env.settings_file()).unwrap()).unwrap();
    assert_eq!(file["auto_resume"], false);
    assert_eq!(file["sidebar"]["collapsed"][0], workspace.to_string());

    let at = bounds(cx, "section-projects".to_owned()).center();
    cx.simulate_click(at, Modifiers::none());
    cx.run_until_parked();
    assert!(!shows(cx, format!("project-{workspace}")));
    let folded = window.read_with(cx, |window, cx| {
        window.sidebar().read(cx).settings().collapsed.clone()
    });
    assert_eq!(folded.len(), 2);
}

#[gpui::test]
fn a_sidebar_opened_again_keeps_the_folded_groups(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("Done."));
    let thread = env.answered("Check the build");
    env.seen(thread);
    let workspace = env.workspace();
    std::fs::write(
        env.settings_file(),
        format!(r#"{{ "sidebar": {{ "collapsed": ["{workspace}"], "width": 300 }} }}"#),
    )
    .unwrap();

    let (window, cx) = env.open(cx);

    assert!(shows(cx, format!("project-{workspace}")));
    assert!(!shows(cx, row(thread)));
    let width = window.read_with(cx, |window, cx| window.sidebar().read(cx).width());
    assert!((width - 300.0).abs() < f32::EPSILON, "{width}");
}

#[gpui::test]
fn dragging_the_edge_resizes_the_sidebar_and_keeps_the_width(cx: &mut TestAppContext) {
    let env = Env::new();
    let (window, cx) = env.open(cx);
    let handle = bounds(cx, "sidebar-resize-handle".to_owned()).center();
    let target = point(px(340.), handle.y);

    cx.simulate_mouse_down(handle, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(
        point(px(300.), handle.y),
        MouseButton::Left,
        Modifiers::none(),
    );
    cx.simulate_mouse_move(target, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(target, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();

    let width = window.read_with(cx, |window, cx| window.sidebar().read(cx).width());
    assert!((width - 340.0).abs() < 1.0, "{width}");
    assert!((width - DEFAULT_WIDTH).abs() > 1.0);
    let saved = SidebarSettings::load(env.settings_file());
    assert!((saved.width - 340.0).abs() < 1.0, "{}", saved.width);
}

#[gpui::test]
fn the_footer_shows_the_person_and_a_disabled_sign_in(cx: &mut TestAppContext) {
    let env = Env::new();
    let (_window, cx) = env.open(cx);

    assert!(shows(cx, "footer-name-Felipe Oliveira".to_owned()));
    assert!(shows(cx, "footer-initials-FO".to_owned()));
    let sign_in = bounds(cx, "sign-in".to_owned()).center();
    assert!(!shows(cx, "sign-in-note".to_owned()));

    cx.simulate_mouse_move(sign_in, None, Modifiers::none());
    until(cx, |cx| {
        cx.executor().advance_clock(PATIENCE / 60);
        shows(cx, "sign-in-note".to_owned())
    });
}

#[gpui::test]
fn cmd_b_hides_the_sidebar_and_the_title_bar_button_brings_it_back(cx: &mut TestAppContext) {
    let env = Env::new();
    let (window, cx) = env.open(cx);
    assert!(shows(cx, "sidebar".to_owned()));

    cx.simulate_keystrokes("cmd-b");
    assert!(!shows(cx, "sidebar".to_owned()));
    assert!(!window.read_with(cx, |window, _| window.sidebar_open()));
    assert!(shows(cx, "empty-state-logo".to_owned()));

    let reopen = bounds(cx, "reopen-sidebar".to_owned()).center();
    cx.simulate_click(reopen, Modifiers::none());
    cx.run_until_parked();
    assert!(shows(cx, "sidebar".to_owned()));
}

#[gpui::test]
fn threads_without_a_project_show_under_threads_with_their_status(cx: &mut TestAppContext) {
    let clock = Arc::new(FixedClock::at(Timestamp::from_millis(1_000)));
    let env = Env::with(|options| options.with_clock(Arc::clone(&clock)));
    env.server.reply(failure());
    let idle = env.without_project();
    clock.advance(1_000);
    let failed = env.without_project();
    env.prompt(failed, "Break it");
    env.seen(failed);
    let child = {
        let mut db = Db::open(
            &env.runtime().instance().database(),
            trama_core::SystemClock,
        )
        .unwrap();
        let version = db.thread(idle).unwrap().mutation_version;
        db.child_thread(idle, &SessionId::new("subagent-1"), version)
            .unwrap()
            .id
    };

    let (window, cx) = env.open(cx);

    assert!(shows(cx, "section-threads".to_owned()));
    assert!(!shows(cx, "section-projects".to_owned()));
    assert!(shows(cx, row(idle)));
    assert!(shows(cx, status(failed, "failed")));
    assert!(!shows(cx, status(idle, "failed")));
    assert!(shows(cx, format!("thread-children-{idle}")));
    assert!(!shows(cx, row(child)));
    let data = window.read_with(cx, |window, cx| window.sidebar().read(cx).data().clone());
    assert!(data.projects.is_empty());
    let listed: Vec<_> = data
        .threads
        .iter()
        .map(|thread| (thread.id, thread.depth))
        .collect();
    assert_eq!(listed, [(failed, 0), (idle, 0), (child, 1)]);
    let header = bounds(cx, "section-threads".to_owned());
    assert!(bounds(cx, row(failed)).origin.y > header.origin.y);
}

#[gpui::test]
fn the_threads_section_goes_away_with_its_last_thread(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("Done."));
    env.answered("Check the build");
    let thread = env.without_project();
    let (_window, cx) = env.open(cx);
    assert!(shows(cx, row(thread)));
    assert!(shows(cx, "section-threads".to_owned()));

    let runtime = env.runtime().clone();
    env.tokio
        .block_on(
            env.host
                .spawn(async move { runtime.delete_thread(thread).await }),
        )
        .unwrap()
        .unwrap();

    until(cx, |cx| !shows(cx, "section-threads".to_owned()));
    assert!(!shows(cx, row(thread)));
    assert!(shows(cx, "section-projects".to_owned()));
}

/// The thread the window has open, once its view read it.
fn open_thread(
    window: &gpui::Entity<trama_app::TramaWindow>,
    cx: &gpui::VisualTestContext,
) -> Option<ThreadId> {
    window.read_with(cx, |window, cx| {
        window
            .thread_view()
            .map(|view| view.read(cx).store().read(cx).thread())
    })
}

#[gpui::test]
fn the_empty_sidebar_can_open_and_dismiss_the_no_project_menu(cx: &mut TestAppContext) {
    let env = Env::new();
    let (window, cx) = env.open(cx);
    assert!(!shows(cx, "section-projects".to_owned()));
    assert!(!shows(cx, "section-threads".to_owned()));

    let button = bounds(cx, "sidebar-new-thread-empty".to_owned()).center();
    cx.simulate_click(button, Modifiers::none());
    until(cx, |cx| shows(cx, "new-thread-no-project".to_owned()));
    cx.simulate_click(button, Modifiers::none());
    until(cx, |cx| !shows(cx, "new-thread-menu".to_owned()));

    cx.simulate_click(button, Modifiers::none());
    until(cx, |cx| shows(cx, "new-thread-no-project".to_owned()));
    let choice = bounds(cx, "new-thread-no-project".to_owned()).center();
    cx.simulate_click(choice, Modifiers::none());
    until(cx, |cx| open_thread(&window, cx).is_some());
    assert!(shows(cx, "section-threads".to_owned()));
}

#[gpui::test]
fn no_project_in_the_new_thread_menu_opens_a_thread_without_a_project(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("Done."));
    env.answered("Check the build");
    let first = env.without_project();
    let (window, cx) = env.open(cx);
    assert!(!shows(cx, "new-thread-menu".to_owned()));

    // The header of Projects adds projects (#216); the Threads section has the "New Thread" menu.
    until(cx, |cx| shows(cx, "section-threads".to_owned()));
    assert!(!shows(cx, "sidebar-new-thread-projects".to_owned()));
    let header = bounds(cx, "section-threads".to_owned()).center();
    cx.simulate_mouse_move(header, None, Modifiers::none());
    let button = bounds(cx, "sidebar-new-thread-threads".to_owned()).center();
    cx.simulate_click(button, Modifiers::none());
    until(cx, |cx| shows(cx, "new-thread-menu".to_owned()));
    assert!(shows(cx, "new-thread-in".to_owned()));
    let choice = bounds(cx, "new-thread-no-project".to_owned()).center();
    cx.simulate_click(choice, Modifiers::none());

    until(cx, |cx| open_thread(&window, cx).is_some());
    let thread = open_thread(&window, cx).unwrap();
    assert_ne!(thread, first);
    assert!(!shows(cx, "new-thread-menu".to_owned()));
    assert!(shows(cx, row(thread)));
    assert!(shows(cx, "section-threads".to_owned()));
    let data = window.read_with(cx, |window, cx| window.sidebar().read(cx).data().clone());
    let listed: Vec<_> = data.threads.iter().map(|row| row.id).collect();
    assert!(
        listed.contains(&thread) && listed.contains(&first),
        "{listed:?}"
    );
    let row = data.threads.iter().find(|row| row.id == thread).unwrap();
    assert_eq!(row.title, "Untitled Thread");
    let folder = env.runtime().instance().threads().join(thread.to_string());
    assert!(folder.is_dir());
    assert!(!folder.join(".git").exists());
    assert!(window.read_with(cx, |window, _| window.open_thread_title()
        == Some("Untitled Thread")));
}

#[gpui::test]
fn the_new_empty_thread_shortcut_opens_a_thread_without_a_project(cx: &mut TestAppContext) {
    let env = Env::new();
    let (window, cx) = env.open(cx);
    assert!(!shows(cx, "section-threads".to_owned()));

    cx.simulate_keystrokes("secondary-shift-n");

    until(cx, |cx| open_thread(&window, cx).is_some());
    let thread = open_thread(&window, cx).unwrap();
    assert!(shows(cx, row(thread)));
    assert!(shows(cx, "section-threads".to_owned()));
}
