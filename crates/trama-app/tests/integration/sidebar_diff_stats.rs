//! The diff of the branch on a thread's row (#219, B9 of #164), as the reference's
//! `sidebar-branch-diff`: the lines added and deleted against the default branch, on the rows of
//! the threads the sidebar holds loaded.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::os::unix::fs::PermissionsExt as _;

use gpui::{Entity, TestAppContext, VisualTestContext};
use trama_app::TramaWindow;
use trama_app::sidebar::DIFF_REFRESH_INTERVAL;
use trama_core::ThreadId;
use trama_runtime::{BranchStats, LineCounts};

use crate::changes_support::repository;
use crate::common::{Env, answer, open_thread, shows, until};
use crate::file_pane::write;

/// An environment whose project is a repository on `main`, its default branch, with the setting
/// of the test.
fn project(shown: bool) -> Env {
    let env = Env::new();
    repository(&env.project(), &[("a.txt", "um\n")]);
    fs::write(
        env.settings_file(),
        format!(r#"{{"thread_list": {{"show_diff_stats": {shown}}}}}"#),
    )
    .unwrap();
    env
}

fn thread(env: &Env, prompt: &str) -> ThreadId {
    env.server.reply(answer("Done."));
    env.answered(prompt)
}

fn row(thread: ThreadId) -> String {
    format!("sidebar-branch-diff-{thread}")
}

fn counts(thread: ThreadId, added: usize, deleted: usize) -> String {
    format!("branch-diff-counts-{thread}-{added}-{deleted}")
}

fn stats(
    window: &Entity<TramaWindow>,
    thread: ThreadId,
    cx: &VisualTestContext,
) -> Option<BranchStats> {
    window.read_with(cx, |window, cx| {
        window.sidebar().read(cx).branch_stats(thread).cloned()
    })
}

/// Waits for the element, letting the sidebar's clock run.
#[track_caller]
fn await_shown(cx: &mut VisualTestContext, selector: &str) {
    until(cx, |cx| {
        cx.executor().advance_clock(DIFF_REFRESH_INTERVAL);
        shows(cx, selector.to_owned())
    });
}

#[gpui::test]
fn without_the_setting_no_row_has_the_stats_and_nothing_reads_them(cx: &mut TestAppContext) {
    let env = project(false);
    let id = thread(&env, "Plan the work");
    write(&env.project(), "a.txt", "um\ndois\n");
    let (window, cx) = env.open(cx);
    open_thread(&window, id, cx);

    cx.executor().advance_clock(DIFF_REFRESH_INTERVAL * 20);
    cx.run_until_parked();
    assert!(!shows(cx, row(id)));
    assert_eq!(stats(&window, id, cx), None);
}

#[gpui::test]
fn an_open_thread_shows_the_lines_of_its_branch_and_follows_the_disk(cx: &mut TestAppContext) {
    let env = project(true);
    let id = thread(&env, "Plan the work");
    write(&env.project(), "a.txt", "um\ndois\n");
    let (window, cx) = env.open(cx);
    assert!(!shows(cx, row(id)), "a thread not yet loaded has no stats");

    open_thread(&window, id, cx);
    await_shown(cx, &counts(id, 1, 0));
    assert!(shows(cx, row(id)));

    write(&env.project(), "new.txt", "n\n");
    await_shown(cx, &counts(id, 2, 0));
}

#[gpui::test]
fn a_thread_never_opened_has_no_stats_and_an_opened_one_keeps_them(cx: &mut TestAppContext) {
    let env = project(true);
    let first = thread(&env, "Plan the work");
    let second = thread(&env, "Fix the bug");
    let never = thread(&env, "Write the docs");
    write(&env.project(), "a.txt", "um\ndois\n");
    let (window, cx) = env.open(cx);

    open_thread(&window, first, cx);
    await_shown(cx, &counts(first, 1, 0));
    open_thread(&window, second, cx);
    await_shown(cx, &counts(second, 1, 0));
    assert!(shows(cx, counts(first, 1, 0)));
    assert!(!shows(cx, row(never)));
}

#[gpui::test]
fn a_branch_without_changes_shows_nothing(cx: &mut TestAppContext) {
    let env = project(true);
    let id = thread(&env, "Plan the work");
    let (window, cx) = env.open(cx);
    open_thread(&window, id, cx);

    let none = BranchStats::Counts(LineCounts::default());
    until(cx, |cx| {
        cx.executor().advance_clock(DIFF_REFRESH_INTERVAL);
        stats(&window, id, cx) == Some(none.clone())
    });
    assert!(!shows(cx, row(id)));
}

#[gpui::test]
fn without_a_default_branch_the_row_warns(cx: &mut TestAppContext) {
    let env = project(true);
    crate::changes_support::git(&env.project(), &["config", "--unset", "init.defaultBranch"]);
    let id = thread(&env, "Plan the work");
    let (window, cx) = env.open(cx);
    open_thread(&window, id, cx);

    await_shown(cx, &format!("branch-diff-unavailable-{id}"));
}

#[gpui::test]
fn turning_the_setting_off_drops_the_stats_and_stops_reading(cx: &mut TestAppContext) {
    let env = project(true);
    let id = thread(&env, "Plan the work");
    write(&env.project(), "a.txt", "um\ndois\n");
    let (window, cx) = env.open(cx);
    open_thread(&window, id, cx);
    await_shown(cx, &counts(id, 1, 0));

    let sidebar = window.read_with(cx, |window, _| window.sidebar().clone());
    sidebar.update(cx, |sidebar, cx| sidebar.set_show_diff_stats(false, cx));
    cx.executor().advance_clock(DIFF_REFRESH_INTERVAL * 20);
    cx.run_until_parked();
    assert!(!shows(cx, row(id)));
    assert_eq!(stats(&window, id, cx), None);
    assert!(
        fs::read_to_string(env.settings_file())
            .unwrap()
            .contains("\"show_diff_stats\": false")
    );

    sidebar.update(cx, |sidebar, cx| sidebar.set_show_diff_stats(true, cx));
    await_shown(cx, &counts(id, 1, 0));
}

#[gpui::test]
fn sidebar_diff_stats_publish_the_selection_while_a_later_checkout_is_blocked(
    cx: &mut TestAppContext,
) {
    let env = project(true);
    let idle = thread(&env, "Read the attached project");
    let selected = thread(&env, "Read the main project");
    let attached = fs::canonicalize(env.dir.path()).unwrap().join("attached");
    repository(&attached, &[("base.txt", "base\n")]);
    write(&env.project(), "a.txt", "um\ndois\n");
    write(&attached, "new.txt", "new\n");

    let (window, cx) = env.open(cx);
    open_thread(&window, idle, cx);
    open_thread(&window, selected, cx);
    env.tokio
        .block_on(env.runtime().attach_project(idle, &attached, None))
        .unwrap();

    let git_dir = attached.join(".git");
    let hook = git_dir.join("pause-diff");
    fs::write(
        &hook,
        r"#!/bin/sh
touch .git/diff-started
while [ ! -f .git/diff-release ]; do sleep 0.1; done
printf 'test\0'
",
    )
    .unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o700)).unwrap();
    crate::changes_support::git(
        &attached,
        &["config", "core.fsmonitor", hook.to_str().unwrap()],
    );
    crate::changes_support::git(&attached, &["config", "core.fsmonitorHookVersion", "2"]);

    until(cx, |cx| {
        cx.executor().advance_clock(DIFF_REFRESH_INTERVAL);
        git_dir.join("diff-started").is_file()
    });
    let selected_is_shown = shows(cx, counts(selected, 1, 0));
    let idle_is_waiting = stats(&window, idle, cx).is_none();
    fs::write(git_dir.join("diff-release"), "").unwrap();
    assert!(
        selected_is_shown,
        "the selected result must arrive before the slow checkout"
    );
    assert!(idle_is_waiting, "the slow checkout was still running");
    await_shown(cx, &counts(idle, 2, 0));
}
