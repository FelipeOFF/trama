//! Captures the diff of the branch on a thread's row (#219): the counts, the warning when the
//! default branch cannot be found, and the counts in the narrowest sidebar.

use std::path::Path;
use std::time::Instant;

use gpui::{
    Modifiers, ScrollDelta, ScrollEvent, ScrollSource, TouchPhase, VisualTestAppContext,
    WindowHandle, point, px,
};
use trama_app::TramaWindow;
use trama_app::sidebar::DIFF_REFRESH_INTERVAL;
use trama_app::sidebar_settings::MIN_WIDTH;
use trama_core::ThreadId;
use trama_runtime::{BranchStats, LineCounts};

use super::{PATIENCE, Result, Seeded, save, scene_git};

/// The last screens: it leaves the thread's checkout on a branch of its own.
pub fn capture(
    cx: &mut VisualTestAppContext,
    window: WindowHandle<TramaWindow>,
    seeded: &Seeded,
    out: &Path,
) -> Result<()> {
    let thread = seeded.open;
    window.update(cx, |window, _, cx| {
        window
            .sidebar()
            .update(cx, |sidebar, cx| sidebar.select(thread, cx));
    })?;
    let root = root(cx, window, thread)?;
    branch_with_changes(&root)?;
    window.update(cx, |window, _, cx| {
        window
            .sidebar()
            .update(cx, |sidebar, cx| sidebar.set_show_diff_stats(true, cx));
    })?;
    scroll_to_top(cx, window);
    let changed = |stats: &BranchStats| matches!(stats, BranchStats::Counts(counts) if *counts != LineCounts::default());
    settle(cx, window, thread, changed)?;
    save(cx, window, &out.join("sidebar-diff-stats.png"))?;

    window.update(cx, |window, _, cx| {
        window
            .sidebar()
            .update(cx, |sidebar, cx| sidebar.resize(MIN_WIDTH, cx));
    })?;
    cx.run_until_parked();
    window.update(cx, |_, window, _| window.refresh())?;
    cx.run_until_parked();
    save(cx, window, &out.join("sidebar-diff-stats-narrow.png"))?;

    scene_git(&root, &["config", "init.defaultBranch", "missing"])?;
    let remotes = std::process::Command::new("git")
        .args(["remote"])
        .current_dir(&root)
        .output()?;
    if !remotes.stdout.is_empty() {
        scene_git(&root, &["remote", "set-head", "origin", "-d"])?;
    }
    window.update(cx, |window, _, cx| {
        window
            .sidebar()
            .update(cx, |sidebar, cx| sidebar.resize(276., cx));
    })?;
    settle(cx, window, thread, |stats| {
        matches!(stats, BranchStats::Unavailable(_))
    })?;
    save(cx, window, &out.join("sidebar-diff-stats-error.png"))
}

/// The checkout of the thread, once its view is up.
fn root(
    cx: &mut VisualTestAppContext,
    window: WindowHandle<TramaWindow>,
    thread: ThreadId,
) -> Result<std::path::PathBuf> {
    super::wait(cx, window, |window, cx| {
        window.thread_view().is_some_and(|view| {
            let store = view.read(cx).store().read(cx);
            store.thread() == thread && store.place().is_some()
        })
    })?;
    window
        .read_with(cx, |window, cx| {
            window
                .project_panel()
                .read(cx)
                .root()
                .map(Path::to_path_buf)
        })?
        .ok_or_else(|| "the thread has no checkout".into())
}

/// Puts the checkout on a branch off `main` with an edited source and a new file.
fn branch_with_changes(root: &Path) -> Result<()> {
    if !root.join(".git").exists() {
        scene_git(root, &["init", "-q"])?;
    }
    scene_git(root, &["add", "-A"])?;
    scene_git(root, &["commit", "-q", "--allow-empty", "-m", "Scene"])?;
    scene_git(root, &["checkout", "-q", "-B", "scene-diff-stats"])?;
    scene_git(root, &["branch", "-f", "main"])?;
    scene_git(root, &["config", "init.defaultBranch", "main"])?;
    let source = std::fs::read_to_string(root.join("src/main.rs"))?;
    let edited = source.replacen("fn main", "/// Serves the routes.\nfn main", 1);
    std::fs::write(root.join("src/main.rs"), edited)?;
    std::fs::write(
        root.join("src/health.rs"),
        "pub fn health() {}\n".repeat(1200),
    )?;
    Ok(())
}

/// Lets the sidebar's clock run until the thread's stats are as wanted, and draws them.
fn settle(
    cx: &mut VisualTestAppContext,
    window: WindowHandle<TramaWindow>,
    thread: ThreadId,
    wanted: impl Fn(&BranchStats) -> bool,
) -> Result<()> {
    let started = Instant::now();
    loop {
        cx.advance_clock(DIFF_REFRESH_INTERVAL);
        cx.run_until_parked();
        let done = window.read_with(cx, |window, cx| {
            window
                .sidebar()
                .read(cx)
                .branch_stats(thread)
                .is_some_and(&wanted)
        })?;
        if done {
            break;
        }
        if started.elapsed() > PATIENCE {
            return Err("the branch stats did not arrive in time".into());
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    window.update(cx, |_, window, _| window.refresh())?;
    cx.run_until_parked();
    Ok(())
}

fn scroll_to_top(cx: &mut VisualTestAppContext, window: WindowHandle<TramaWindow>) {
    cx.simulate_event(
        window.into(),
        ScrollEvent {
            position: point(px(130.), px(400.)),
            delta: ScrollDelta::Pixels(point(px(0.), px(100_000.))),
            modifiers: Modifiers::none(),
            touch_phase: TouchPhase::Moved,
            source: ScrollSource::Pointer,
        },
    );
}
