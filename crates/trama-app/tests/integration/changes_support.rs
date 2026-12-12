//! The support of the diff tests (#206, #207): a repository, the window's changes and diff tab,
//! the keys and clicks on them, the branch picker, and a restart of the app.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use gpui::{Entity, Modifiers, MouseButton, TestAppContext, VisualTestContext};
use trama_app::TramaWindow;
use trama_app::diff_tab::{DiffRow, DiffTab};
use trama_app::thread_changes::ThreadChanges;
use trama_core::ThreadId;
use trama_runtime::DiffBase;

use crate::common::{Env, PERSON, answer, bounds, open_thread, open_window, shows, until};
use crate::file_pane::{choose, write};

pub fn git(dir: &Path, args: &[&str]) {
    let status = Command::new("git")
        .args([
            "-c",
            "user.name=Trama",
            "-c",
            "user.email=trama@example.com",
        ])
        .args(args)
        .current_dir(dir)
        .env_remove("GIT_DIR")
        .env_remove("GIT_INDEX_FILE")
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

/// A repository on `main` with one commit of the files.
pub fn repository(root: &Path, files: &[(&str, &str)]) {
    for (path, text) in files {
        write(root, path, text);
    }
    git(root, &["init", "-q", "-b", "main"]);
    // Without a remote, the default branch is the one `init.defaultBranch` names.
    git(root, &["config", "init.defaultBranch", "main"]);
    git(root, &["add", "."]);
    git(root, &["commit", "-q", "-m", "First"]);
}

pub fn numbered(count: usize) -> String {
    (1..=count)
        .map(|line| "line ".to_owned() + &line.to_string() + "\n")
        .collect()
}

pub fn press(cx: &mut VisualTestContext, keys: &str) {
    cx.simulate_keystrokes(keys);
    cx.run_until_parked();
}

pub fn click(cx: &mut VisualTestContext, selector: &str) {
    until(cx, |cx| shows(cx, selector.to_owned()));
    crate::file_pane::click(cx, selector);
}

pub fn modifier(key: &str) -> String {
    crate::file_pane::modifier(key)
}

/// Opens the thread, then the Changes panel, and waits for its first read.
pub fn open_changes<'a>(
    env: &Env,
    cx: &'a mut TestAppContext,
) -> (Entity<TramaWindow>, &'a mut VisualTestContext) {
    env.server.reply(answer("Done."));
    let thread = env.answered("Change the parser");
    let (window, cx) = env.open(cx);
    open_thread(&window, thread, cx);
    cx.dispatch_action(trama_app::ToggleChangesPanel);
    until(cx, |cx| {
        changes(&window, cx)
            .is_some_and(|changes| changes.read_with(cx, |changes, _| changes.diff().is_some()))
            && shows(cx, "diff-tab".to_owned())
    });
    (window, cx)
}

pub fn changes(
    window: &Entity<TramaWindow>,
    cx: &VisualTestContext,
) -> Option<Entity<ThreadChanges>> {
    window.read_with(cx, |window, _| window.open_thread_changes().cloned())
}

pub fn file_menu(
    window: &Entity<TramaWindow>,
    cx: &mut VisualTestContext,
    selector: &str,
) -> Entity<ui::ContextMenu> {
    until(cx, |cx| shows(cx, selector.to_owned()));
    let at = bounds(cx, selector.to_owned()).center();
    cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
    cx.simulate_mouse_up(at, MouseButton::Right, Modifiers::none());
    cx.run_until_parked();
    window
        .read_with(cx, |window, cx| {
            window.changes_panel().read(cx).context_menu().cloned()
        })
        .expect("the right click opens the menu")
}

pub fn diff(window: &Entity<TramaWindow>, cx: &VisualTestContext) -> Entity<DiffTab> {
    window.read_with(cx, |window, cx| {
        window
            .file_pane()
            .and_then(|pane| pane.read(cx).diff_tab().cloned())
            .expect("the diff tab is open")
    })
}

pub fn labels(window: &Entity<TramaWindow>, cx: &VisualTestContext) -> Vec<String> {
    window.read_with(cx, |window, cx| {
        window
            .changes_panel()
            .read(cx)
            .rows()
            .iter()
            .map(|row| row.label.clone())
            .collect()
    })
}

pub fn files(window: &Entity<TramaWindow>, cx: &VisualTestContext) -> Vec<PathBuf> {
    diff(window, cx).read_with(cx, |diff, _| {
        diff.files().into_iter().map(|(_, path)| path).collect()
    })
}

pub fn cursor_row(window: &Entity<TramaWindow>, cx: &VisualTestContext) -> DiffRow {
    diff(window, cx).read_with(cx, |diff, _| diff.rows()[diff.cursor()].clone())
}

pub fn seen_of(window: &Entity<TramaWindow>, cx: &VisualTestContext) -> Vec<bool> {
    let tab = diff(window, cx);
    tab.read_with(cx, |tab, cx| {
        tab.files()
            .iter()
            .map(|(checkout, path)| tab.is_seen(*checkout, path, cx))
            .collect()
    })
}

pub fn folded_of(window: &Entity<TramaWindow>, cx: &VisualTestContext) -> Vec<bool> {
    let tab = diff(window, cx);
    tab.read_with(cx, |tab, _| {
        tab.files()
            .iter()
            .map(|(checkout, path)| tab.is_folded(*checkout, path))
            .collect()
    })
}

pub fn kept_marks(env: &Env, thread: trama_core::ThreadId) -> usize {
    let runtime = env.runtime().clone();
    env.tokio
        .block_on(
            env.host
                .spawn(async move { runtime.seen_files(thread).await }),
        )
        .unwrap()
        .unwrap()
        .len()
}

/// The base of the open thread's changes.
pub fn base_of(window: &Entity<TramaWindow>, cx: &VisualTestContext) -> DiffBase {
    changes(window, cx)
        .expect("the window made the changes")
        .read_with(cx, |changes, _| changes.base().clone())
}

/// The base the thread kept, as the runtime reads it.
pub fn kept_base(env: &Env, thread: ThreadId) -> Option<DiffBase> {
    let runtime = env.runtime().clone();
    env.tokio
        .block_on(
            env.host
                .spawn(async move { runtime.thread_diff_base(thread).await }),
        )
        .unwrap()
        .unwrap()
}

/// Opens the thread and its diff tab, and waits for the first read of the diff.
pub fn review(window: &Entity<TramaWindow>, thread: ThreadId, cx: &mut VisualTestContext) {
    open_thread(window, thread, cx);
    window.update_in(cx, |window, w, cx| window.review_changes(None, true, w, cx));
    until(cx, |cx| {
        shows(cx, "diff-tab".to_owned())
            && changes(window, cx).is_some_and(|changes| {
                changes.read_with(cx, |changes, _| {
                    changes.thread() == thread && changes.knows_base() && changes.diff().is_some()
                })
            })
    });
}

/// Picks the branch in the diff's branch picker.
pub fn pick_branch(window: &Entity<TramaWindow>, branch: &str, cx: &mut VisualTestContext) {
    let tab = diff(window, cx);
    click(cx, "branch-base-picker");
    until(cx, |cx| {
        tab.read_with(cx, |tab, _| tab.local_branches().is_some())
    });
    let index = tab
        .read_with(cx, |tab, _| {
            tab.local_branches()
                .and_then(|found| found.iter().position(|name| name == branch))
        })
        .expect("the picker lists the branch");
    let menu = tab.read_with(cx, |tab, _| tab.open_branch_menu()).unwrap();
    choose(&menu, index, cx);
    until(cx, |cx| {
        let base = base_of(window, cx);
        tab.read_with(cx, |tab, _| {
            tab.files().first().map(|(checkout, _)| *checkout)
        })
        .is_some_and(|checkout| base.branch_for(checkout) == Some(branch))
    });
}

/// Opens the app again on the same instance, as after a restart.
pub fn restart<'a>(
    env: &Env,
    cx: &'a mut VisualTestContext,
) -> (Entity<TramaWindow>, &'a mut VisualTestContext) {
    let account = Arc::new(trama_app::LocalAccount::named(PERSON));
    open_window(&mut cx.cx, env.restarted_host(), account)
}
