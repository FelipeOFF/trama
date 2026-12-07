//! The Project panel of the right-side drawer (L153), in the GPUI test context: the file tree of
//! the thread's checkout in the reference's order, with its folded folders, icons and states, the
//! tree following the disk, a click opening or closing a folder, the keys of the `ProjectPanel`
//! context, and the selection following the file opened.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::path::{Path, PathBuf};

use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext};
use trama_app::project_panel::{NO_FILES, ProjectPanel, REFRESH_INTERVAL, UNLOADED};
use trama_app::project_tree::RowKind;
use trama_app::{ToggleChangesPanel, ToggleProjectPanel, TramaWindow};

use crate::common::{Env, answer, bounds, open_thread, shows, until};

fn click(cx: &mut VisualTestContext, selector: &str) {
    let at = bounds(cx, selector.to_owned()).center();
    cx.simulate_click(at, Modifiers::none());
}

fn write(root: &Path, path: &str) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, "text\n").unwrap();
}

fn panel(window: &Entity<TramaWindow>, cx: &VisualTestContext) -> Entity<ProjectPanel> {
    window.read_with(cx, |window, _| window.project_panel().clone())
}

/// The rows' labels below the root, without the checkout's marker folder.
fn labels(panel: &Entity<ProjectPanel>, cx: &VisualTestContext) -> Vec<String> {
    panel.read_with(cx, |panel, _| {
        panel
            .rows()
            .iter()
            .skip(1)
            .filter(|row| !row.label.starts_with(".trama"))
            .map(|row| row.label.clone())
            .collect()
    })
}

/// The file of the file pane's active tab (#200), where a file of the tree opens.
fn opened(window: &Entity<TramaWindow>, cx: &VisualTestContext) -> Option<PathBuf> {
    window.read_with(cx, |window, cx| {
        let pane = window.file_pane()?.read(cx);
        let tab = pane.active_tab()?.read(cx);
        Some(tab.file().root()?.join(&tab.file().path))
    })
}

fn selected(panel: &Entity<ProjectPanel>, cx: &VisualTestContext) -> Option<PathBuf> {
    panel.read_with(cx, |panel, _| panel.selected().map(Path::to_path_buf))
}

/// Opens the thread and its Project panel, which takes the focus, with its tree read.
fn open_tree<'a>(
    env: &Env,
    cx: &'a mut TestAppContext,
) -> (Entity<TramaWindow>, &'a mut VisualTestContext) {
    env.server.reply(answer("Done."));
    let thread = env.answered("Look at the files");
    let (window, cx) = env.open(cx);
    open_thread(&window, thread, cx);
    cx.dispatch_action(ToggleProjectPanel);
    let panel = panel(&window, cx);
    until(cx, |cx| {
        panel.read_with(cx, |panel, _| panel.rows().len() > 1)
    });
    (window, cx)
}

#[gpui::test]
fn the_tree_lists_folders_first_in_order_with_single_folders_folded(cx: &mut TestAppContext) {
    let env = Env::new();
    let root = env.project();
    for path in [
        ".claude/settings.json",
        ".omc/state/run.json",
        "docs/guide.md",
        "DS/tokens.json",
        ".git/HEAD",
        ".gitignore",
        "README.md",
        "AGENTS.md",
        "overview.png",
        "b.txt",
    ] {
        write(&root, path);
    }
    let (window, cx) = open_tree(&env, cx);
    let panel = panel(&window, cx);

    assert_eq!(
        labels(&panel, cx),
        [
            ".claude",
            ".omc/state",
            "docs",
            "DS",
            ".gitignore",
            "AGENTS.md",
            "b.txt",
            "overview.png",
            "README.md"
        ]
    );
    panel.read_with(cx, |panel, _| {
        let root = &panel.rows()[0];
        assert_eq!(root.label, "project");
        assert_eq!(root.depth, 0);
        assert_eq!(root.kind, RowKind::Root { expanded: true });
        let folded = panel
            .rows()
            .iter()
            .find(|row| row.label == ".omc/state")
            .unwrap();
        assert_eq!(folded.path, Path::new(".omc/state"));
        assert_eq!(folded.depth, 1);
    });
    assert!(shows(cx, "project-entry-.omc/state".to_owned()));
}

#[gpui::test]
fn the_root_uses_the_checkout_name_even_when_the_project_has_a_different_name(
    cx: &mut TestAppContext,
) {
    let env = Env::new();
    write(&env.project(), "file.txt");
    env.server.reply(answer("Done."));
    let thread = env.answered("Look at the files");
    let runtime = env.runtime().clone();
    let project = env
        .tokio
        .block_on(runtime.thread_project(thread))
        .unwrap()
        .unwrap();
    trama_db::Db::open(&runtime.instance().database(), trama_core::SystemClock)
        .unwrap()
        .rename_workspace(project.id, "Renamed Project")
        .unwrap();

    let (window, cx) = env.open(cx);
    open_thread(&window, thread, cx);
    cx.dispatch_action(ToggleProjectPanel);
    let panel = panel(&window, cx);
    until(cx, |cx| shows(cx, "project-entry-file.txt".to_owned()));
    assert_eq!(
        panel.read_with(cx, |panel, _| panel.rows()[0].label.clone()),
        "project"
    );
}

#[gpui::test]
fn each_row_has_the_icon_of_its_type(cx: &mut TestAppContext) {
    let env = Env::new();
    let root = env.project();
    for path in [
        "docs/guide.md",
        ".gitignore",
        "README.md",
        "overview.png",
        "report.json",
        "notes",
    ] {
        write(&root, path);
    }
    let (window, cx) = open_tree(&env, cx);
    let panel = panel(&window, cx);

    let icon = |label: &str, cx: &VisualTestContext| {
        panel.read_with(cx, |panel, cx| {
            let index = panel
                .rows()
                .iter()
                .position(|row| row.label == label)
                .unwrap();
            panel.icon(index, cx).unwrap().to_string()
        })
    };
    assert_eq!(icon("project", cx), "icons/file_icons/folder_open.svg");
    assert_eq!(icon("docs", cx), "icons/file_icons/folder.svg");
    assert_eq!(icon(".gitignore", cx), "icons/file_icons/git.svg");
    assert_eq!(icon("README.md", cx), "icons/file_icons/book.svg");
    assert_eq!(icon("overview.png", cx), "icons/file_icons/image.svg");
    assert_eq!(icon("report.json", cx), "icons/file_icons/code.svg");
    assert_eq!(icon("notes", cx), "icons/file_icons/file.svg");
}

#[gpui::test]
fn the_children_are_indented_beside_a_vertical_guide(cx: &mut TestAppContext) {
    let env = Env::new();
    write(&env.project(), "a.txt");
    let (_window, cx) = open_tree(&env, cx);

    let root = bounds(cx, "project-entry-".to_owned());
    let child = bounds(cx, "project-entry-a.txt".to_owned());
    let guide = bounds(cx, "project-entry-a.txt-guide-1".to_owned());
    assert!(guide.size.width <= gpui::px(1.));
    assert!(guide.left() > root.left());
    assert!(guide.top() <= child.top() && guide.bottom() >= child.bottom());
    assert!(
        !shows(cx, "project-entry--guide-1".to_owned()),
        "the root has no guide"
    );
}

#[gpui::test]
fn a_click_on_a_folder_opens_and_closes_it(cx: &mut TestAppContext) {
    let env = Env::new();
    write(&env.project(), "src/main.rs");
    write(&env.project(), "src/lib.rs");
    let (window, cx) = open_tree(&env, cx);
    let panel = panel(&window, cx);
    assert_eq!(labels(&panel, cx), ["src"]);

    click(cx, "project-entry-src");
    until(cx, |cx| labels(&panel, cx) == ["src", "lib.rs", "main.rs"]);
    assert!(
        cx.opened_url().is_none(),
        "a folder does not open in the system"
    );

    click(cx, "project-entry-src");
    until(cx, |cx| labels(&panel, cx) == ["src"]);
}

#[gpui::test]
fn a_click_on_a_file_opens_it_and_selects_it(cx: &mut TestAppContext) {
    let env = Env::new();
    write(&env.project(), "notes.md");
    let (window, cx) = open_tree(&env, cx);
    let panel = panel(&window, cx);

    click(cx, "project-entry-notes.md");
    until(cx, |cx| opened(&window, cx).is_some());
    assert!(cx.opened_url().is_none(), "the file opens in a tab (#200)");
    assert_eq!(
        opened(&window, cx).unwrap().canonicalize().unwrap(),
        env.project().join("notes.md").canonicalize().unwrap()
    );
    assert_eq!(selected(&panel, cx), Some(PathBuf::from("notes.md")));
    assert!(shows(cx, "project-entry-notes.md-selected".to_owned()));
}

#[gpui::test]
fn the_tree_follows_the_checkout_on_the_disk(cx: &mut TestAppContext) {
    let env = Env::new();
    write(&env.project(), "a.txt");
    let (window, cx) = open_tree(&env, cx);
    let panel = panel(&window, cx);
    assert_eq!(labels(&panel, cx), ["a.txt"]);

    write(&env.project(), "b.txt");
    fs::remove_file(env.project().join("a.txt")).unwrap();
    until(cx, |cx| {
        cx.executor().advance_clock(REFRESH_INTERVAL);
        labels(&panel, cx) == ["b.txt"]
    });
}

#[gpui::test]
fn the_tree_catches_up_when_the_project_panel_is_shown_again(cx: &mut TestAppContext) {
    let env = Env::new();
    write(&env.project(), "before.txt");
    let (window, cx) = open_tree(&env, cx);
    let panel = panel(&window, cx);

    cx.dispatch_action(ToggleChangesPanel);
    until(cx, |cx| shows(cx, "changes-panel".to_owned()));
    fs::rename(
        env.project().join("before.txt"),
        env.project().join("after.txt"),
    )
    .unwrap();
    cx.executor().advance_clock(REFRESH_INTERVAL * 2);
    cx.run_until_parked();
    assert_eq!(labels(&panel, cx), ["before.txt"]);

    cx.dispatch_action(ToggleProjectPanel);
    until(cx, |cx| shows(cx, "project-entry-after.txt".to_owned()));
    assert!(!shows(cx, "project-entry-before.txt".to_owned()));
}

#[gpui::test]
fn an_open_folded_folder_stays_open_when_the_chain_splits(cx: &mut TestAppContext) {
    let env = Env::new();
    write(&env.project(), "a/b/notes.md");
    let (window, cx) = open_tree(&env, cx);
    let panel = panel(&window, cx);
    click(cx, "project-entry-a/b");
    until(cx, |cx| shows(cx, "project-entry-a/b/notes.md".to_owned()));
    click(cx, "project-entry-a/b/notes.md");

    write(&env.project(), "a/sibling.txt");
    until(cx, |cx| {
        cx.executor().advance_clock(REFRESH_INTERVAL);
        labels(&panel, cx) == ["a", "b", "notes.md", "sibling.txt"]
    });
    assert!(shows(cx, "project-entry-a/b/notes.md-selected".to_owned()));
}

#[gpui::test]
fn a_folded_folder_at_the_length_limit_can_be_opened(cx: &mut TestAppContext) {
    let env = Env::new();
    let path = format!("{}last", "d/".repeat(64));
    write(&env.project(), &format!("{path}/file.txt"));
    let (_window, cx) = open_tree(&env, cx);

    click(cx, &format!("project-entry-{path}"));
    until(cx, |cx| shows(cx, format!("project-entry-{path}/file.txt")));
}

#[gpui::test]
#[cfg(unix)]
fn a_directory_link_does_not_add_files_from_outside_the_checkout(cx: &mut TestAppContext) {
    let env = Env::new();
    let outside = tempfile::tempdir().unwrap();
    write(outside.path(), "external/subfolder/file.txt");
    std::os::unix::fs::symlink(outside.path().join("external"), env.project().join("link"))
        .unwrap();
    let (window, cx) = open_tree(&env, cx);
    let panel = panel(&window, cx);

    assert_eq!(labels(&panel, cx), ["link"]);
    click(cx, "project-entry-link");
    cx.run_until_parked();
    assert!(!shows(cx, "project-entry-link/subfolder".to_owned()));
}

#[gpui::test]
fn the_panel_shows_its_states(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("Done."));
    let thread = env.answered("Look at the files");
    let (window, cx) = env.open(cx);
    open_thread(&window, thread, cx);
    let panel = panel(&window, cx);
    // The checkout holds only the marker folder the Trama made.
    for entry in fs::read_dir(env.project()).unwrap().flatten() {
        if entry.file_name() != ".trama" {
            fs::remove_dir_all(entry.path())
                .or_else(|_| fs::remove_file(entry.path()))
                .unwrap();
        }
    }
    let marker = env.project().join(".trama");
    if marker.exists() {
        fs::remove_dir_all(&marker).unwrap();
    }

    cx.dispatch_action(ToggleProjectPanel);
    until(cx, |cx| {
        shows(cx, format!("project-panel-state-{NO_FILES}"))
    });

    fs::remove_dir_all(env.project()).unwrap();
    until(cx, |cx| {
        cx.executor().advance_clock(REFRESH_INTERVAL);
        shows(cx, format!("project-panel-state-{UNLOADED}"))
    });
    assert!(panel.read_with(cx, |panel, _| panel.rows().is_empty()));
}

#[gpui::test]
fn the_keys_move_over_the_tree_as_the_reference(cx: &mut TestAppContext) {
    let env = Env::new();
    let root = env.project();
    for path in ["a/one.txt", "b/two.txt", "c.txt"] {
        write(&root, path);
    }
    let (window, cx) = open_tree(&env, cx);
    let panel = panel(&window, cx);
    let at = |cx: &VisualTestContext| selected(&panel, cx).map(|path| path.display().to_string());
    let press = |cx: &mut VisualTestContext, keys: &str| {
        cx.simulate_keystrokes(keys);
        cx.run_until_parked();
    };
    // The marker folder of the checkout sorts first: start from the folder `a`.
    press(cx, "home");
    assert_eq!(at(cx).as_deref(), Some(""));
    press(cx, "ctrl-up");
    assert_eq!(at(cx).as_deref(), Some("b"));
    press(cx, "ctrl-down");
    assert_eq!(at(cx).as_deref(), Some(""));
    press(cx, "end");
    assert_eq!(at(cx).as_deref(), Some("c.txt"));
    press(cx, "ctrl-up");
    assert_eq!(at(cx).as_deref(), Some("b"));
    press(cx, "ctrl-up");
    assert_eq!(at(cx).as_deref(), Some("a"));

    press(cx, "right");
    until(cx, |cx| labels(&panel, cx).contains(&"one.txt".to_owned()));
    assert_eq!(at(cx).as_deref(), Some("a"));
    press(cx, "right");
    assert_eq!(at(cx).as_deref(), Some("a/one.txt"));
    press(cx, "left");
    assert_eq!(at(cx).as_deref(), Some("a"));
    press(cx, "left");
    until(cx, |cx| !labels(&panel, cx).contains(&"one.txt".to_owned()));

    press(cx, "down");
    assert_eq!(at(cx).as_deref(), Some("b"));
    press(cx, "ctrl-n");
    assert_eq!(at(cx).as_deref(), Some("c.txt"));
    press(cx, "down");
    assert_eq!(
        at(cx).as_deref(),
        Some("c.txt"),
        "the last row stays selected"
    );
    press(cx, "up");
    press(cx, "ctrl-p");
    assert_eq!(at(cx).as_deref(), Some("a"));
    press(cx, "ctrl-down");
    assert_eq!(at(cx).as_deref(), Some("b"));

    press(cx, "enter");
    until(cx, |cx| labels(&panel, cx).contains(&"two.txt".to_owned()));
    press(cx, "down");
    press(cx, "enter");
    until(cx, |cx| opened(&window, cx).is_some());
    assert_eq!(
        opened(&window, cx).unwrap().canonicalize().unwrap(),
        root.join("b/two.txt").canonicalize().unwrap()
    );
}

#[gpui::test]
fn the_selection_follows_the_file_opened_from_the_palette(cx: &mut TestAppContext) {
    let env = Env::new();
    write(&env.project(), "docs/guide/notes.md");
    write(&env.project(), "a.txt");
    let (window, cx) = open_tree(&env, cx);
    let panel = panel(&window, cx);
    click(cx, "project-entry-a.txt");
    until(cx, |cx| opened(&window, cx).is_some());

    open_from_palette(cx, "notes", "docs/guide/notes.md");

    until(cx, |cx| {
        selected(&panel, cx) == Some(PathBuf::from("docs/guide/notes.md"))
            && labels(&panel, cx).contains(&"notes.md".to_owned())
    });
    assert!(labels(&panel, cx).contains(&"docs/guide".to_owned()));
}

#[gpui::test]
fn opening_an_already_listed_file_scrolls_its_selection_into_view(cx: &mut TestAppContext) {
    let env = Env::new();
    for number in 0..80 {
        write(&env.project(), &format!("file-{number:02}.txt"));
    }
    write(&env.project(), "zebra.md");
    let (_window, cx) = open_tree(&env, cx);
    assert!(!shows(cx, "project-entry-zebra.md".to_owned()));

    open_from_palette(cx, "zebra", "zebra.md");

    until(cx, |cx| {
        shows(cx, "project-entry-zebra.md-selected".to_owned())
    });
    let row = bounds(cx, "project-entry-zebra.md".to_owned());
    let viewport = bounds(cx, "project-panel".to_owned());
    assert!(viewport.contains(&row.center()));
}

fn open_from_palette(cx: &mut VisualTestContext, query: &str, path: &str) {
    let modifier = if cfg!(target_os = "macos") {
        "cmd"
    } else {
        "ctrl"
    };
    cx.simulate_keystrokes(&format!("{modifier}-k"));
    until(cx, |cx| shows(cx, "command-palette".to_owned()));
    cx.simulate_keystrokes(&format!("{modifier}-4"));
    cx.simulate_input(query);
    until(cx, |cx| shows(cx, format!("command-palette-file-{path}")));
    cx.simulate_keystrokes("enter");
}
