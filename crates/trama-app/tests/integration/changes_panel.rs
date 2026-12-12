//! The Changes panel and the diff tab (#206), in the GPUI test context: the panel lists the files
//! the thread changed with their counts and opens the review diff, the diff is unified with a header
//! per file, excerpts that expand and "Open File", the base switches between Branch and Last
//! Commit with the reference's errors, and the keys of the `DiffView` context move over it.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};
use std::process::Command;

use gpui::{Entity, Focusable as _, Modifiers, MouseButton, TestAppContext, VisualTestContext};
use trama_app::TramaWindow;
use trama_app::changes_tree::RowKind;
use trama_app::diff_rows::LineKind;
use trama_app::diff_tab::{DiffRow, DiffTab, base_menu, display_options_menu, project_menu};
use trama_app::thread_changes::{
    COMPARISON_UNAVAILABLE, NO_CHANGES, NO_DEFAULT_BRANCH, ThreadChanges,
};
use trama_runtime::{DiffBase, LineCounts};

use crate::common::{Env, answer, bounds, open_thread, shows, until};
use crate::file_pane::{active_path, choose, write};

fn git(dir: &Path, args: &[&str]) {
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
fn repository(root: &Path, files: &[(&str, &str)]) {
    for (path, text) in files {
        write(root, path, text);
    }
    git(root, &["init", "-q", "-b", "main"]);
    // Without a remote, the default branch is the one `init.defaultBranch` names.
    git(root, &["config", "init.defaultBranch", "main"]);
    git(root, &["add", "."]);
    git(root, &["commit", "-q", "-m", "First"]);
}

fn numbered(count: usize) -> String {
    (1..=count)
        .map(|line| "line ".to_owned() + &line.to_string() + "\n")
        .collect()
}

fn press(cx: &mut VisualTestContext, keys: &str) {
    cx.simulate_keystrokes(keys);
    cx.run_until_parked();
}

fn click(cx: &mut VisualTestContext, selector: &str) {
    until(cx, |cx| shows(cx, selector.to_owned()));
    crate::file_pane::click(cx, selector);
}

fn modifier(key: &str) -> String {
    crate::file_pane::modifier(key)
}

/// Opens the thread, then the Changes panel, and waits for its first read.
fn open_changes<'a>(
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

fn changes(window: &Entity<TramaWindow>, cx: &VisualTestContext) -> Option<Entity<ThreadChanges>> {
    window.read_with(cx, |window, _| window.open_thread_changes().cloned())
}

fn file_menu(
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

fn diff(window: &Entity<TramaWindow>, cx: &VisualTestContext) -> Entity<DiffTab> {
    window.read_with(cx, |window, cx| {
        window
            .file_pane()
            .and_then(|pane| pane.read(cx).diff_tab().cloned())
            .expect("the diff tab is open")
    })
}

fn labels(window: &Entity<TramaWindow>, cx: &VisualTestContext) -> Vec<String> {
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

fn files(window: &Entity<TramaWindow>, cx: &VisualTestContext) -> Vec<PathBuf> {
    diff(window, cx).read_with(cx, |diff, _| {
        diff.files().into_iter().map(|(_, path)| path).collect()
    })
}

fn cursor_row(window: &Entity<TramaWindow>, cx: &VisualTestContext) -> DiffRow {
    diff(window, cx).read_with(cx, |diff, _| diff.rows()[diff.cursor()].clone())
}

#[gpui::test]
fn the_panel_lists_the_changed_files_with_their_counts_and_opens_the_diff(cx: &mut TestAppContext) {
    let env = Env::new();
    let project = env.project();
    repository(
        &project,
        &[("src/parser.rs", "fn parse() {}\n"), ("README.md", "# P\n")],
    );
    write(&project, "src/parser.rs", "fn parse() {\n    todo!()\n}\n");
    write(&project, "src/lexer.rs", "fn lex() {}\n");
    let (window, cx) = open_changes(&env, cx);

    assert_eq!(labels(&window, cx), ["src", "lexer.rs", "parser.rs"]);
    let counts = window.read_with(cx, |window, cx| {
        window
            .changes_panel()
            .read(cx)
            .rows()
            .iter()
            .filter_map(|row| match row.kind {
                RowKind::File { counts, .. } => Some(counts),
                _ => None,
            })
            .collect::<Vec<_>>()
    });
    assert_eq!(
        counts,
        [
            LineCounts {
                added: 1,
                deleted: 0
            },
            LineCounts {
                added: 3,
                deleted: 1
            }
        ]
    );
    assert!(shows(cx, "changes-entry-src/parser.rs-stat".to_owned()));
    // A folder shows the counts of the files under it.
    assert!(shows(cx, "changes-entry-src-stat".to_owned()));

    // Opening the panel opened the review diff too, as the reference's `ToggleChangesPanel`.
    until(cx, |cx| shows(cx, "diff-tab".to_owned()));
    assert!(shows(cx, "file-tab-changes".to_owned()));
    assert_eq!(
        files(&window, cx),
        [
            PathBuf::from("src/lexer.rs"),
            PathBuf::from("src/parser.rs")
        ]
    );
    assert!(shows(cx, "pane-diff-stat".to_owned()));

    // The folder collapses and expands with a click.
    click(cx, "changes-entry-src");
    until(cx, |cx| labels(&window, cx) == ["src"]);
    click(cx, "changes-entry-src");
    until(cx, |cx| labels(&window, cx).len() == 3);

    click(cx, "changes-entry-src/parser.rs");
    until(cx, |cx| {
        matches!(cursor_row(&window, cx), DiffRow::Header(1))
    });

    // ⎋ in the panel gives the focus back to the thread.
    cx.dispatch_action(trama_app::ToggleChangesPanel);
    until(cx, |cx| !shows(cx, "changes-panel".to_owned()));
    cx.dispatch_action(trama_app::ToggleChangesPanel);
    until(cx, |cx| shows(cx, "changes-panel".to_owned()));
    press(cx, "escape");
    let composer = window.read_with(cx, |window, cx| {
        window
            .thread_view()
            .unwrap()
            .read(cx)
            .editor()
            .focus_handle(cx)
    });
    assert!(cx.update(|window, _| composer.is_focused(window)));
}

#[gpui::test]
fn a_thread_without_changes_says_so_and_the_panel_keys_move_over_the_rows(cx: &mut TestAppContext) {
    let env = Env::new();
    let project = env.project();
    repository(&project, &[("a.txt", "a\n")]);
    let (window, cx) = open_changes(&env, cx);
    until(cx, |cx| {
        shows(cx, format!("changes-panel-state-{NO_CHANGES}"))
    });
    until(cx, |cx| shows(cx, format!("diff-state-{NO_CHANGES}")));

    write(&project, "docs/b.md", "b\n");
    write(&project, "a.txt", "aa\n");
    cx.executor()
        .advance_clock(trama_app::thread_changes::REFRESH_INTERVAL);
    until(cx, |cx| labels(&window, cx) == ["docs", "b.md", "a.txt"]);

    click(cx, "changes-entry-docs");
    until(cx, |cx| labels(&window, cx) == ["docs", "a.txt"]);
    press(cx, "right");
    assert_eq!(labels(&window, cx), ["docs", "b.md", "a.txt"]);
    press(cx, "right");
    press(cx, "enter");
    until(cx, |cx| {
        matches!(cursor_row(&window, cx), DiffRow::Header(1))
    });
    let selected = |cx: &VisualTestContext| {
        window.read_with(cx, |window, cx| {
            window
                .changes_panel()
                .read(cx)
                .selected()
                .map(|(_, path)| path.to_path_buf())
        })
    };
    assert_eq!(selected(cx), Some(PathBuf::from("docs/b.md")));
    // The panel's button hides the drawer, and opening the panel again keeps its rows.
    click(cx, "toggle-changes-panel");
    until(cx, |cx| !shows(cx, "changes-panel".to_owned()));
    cx.dispatch_action(trama_app::ToggleChangesPanel);
    until(cx, |cx| shows(cx, "changes-entry-a.txt".to_owned()));
    assert_eq!(selected(cx), Some(PathBuf::from("docs/b.md")));
    press(cx, "down");
    press(cx, "left");
    assert_eq!(
        selected(cx),
        Some(PathBuf::from("a.txt")),
        "a file at the top"
    );
    press(cx, "up");
    press(cx, "left");
    assert_eq!(
        selected(cx),
        Some(PathBuf::from("docs")),
        "a file steps out"
    );
    press(cx, "left");
    assert_eq!(labels(&window, cx), ["docs", "a.txt"]);
    press(cx, "end");
    assert_eq!(selected(cx), Some(PathBuf::from("a.txt")));
    press(cx, "home");
    assert_eq!(selected(cx), Some(PathBuf::from("docs")));

    let open = file_menu(&window, cx, "changes-entry-a.txt");
    choose(&open, 0, cx);
    until(cx, |cx| {
        active_path(&window, cx) == Some(PathBuf::from("a.txt"))
    });
    let copy = file_menu(&window, cx, "changes-entry-a.txt");
    choose(&copy, 3, cx);
    assert_eq!(
        cx.read_from_clipboard()
            .and_then(|item| item.text())
            .as_deref(),
        project.canonicalize().unwrap().join("a.txt").to_str()
    );
    let revealed = std::rc::Rc::new(std::cell::RefCell::new(None));
    cx.update(|_, cx| {
        let revealed = revealed.clone();
        cx.set_global(trama_app::project_panel::FileManager(std::rc::Rc::new(
            move |path| {
                revealed.replace(Some(path.to_path_buf()));
            },
        )));
    });
    let reveal = file_menu(&window, cx, "changes-entry-a.txt");
    choose(&reveal, 2, cx);
    assert_eq!(
        *revealed.borrow(),
        Some(project.canonicalize().unwrap().join("a.txt"))
    );

    let changes = changes(&window, cx).unwrap();
    click(cx, "toggle-changes-panel");
    until(cx, |cx| !shows(cx, "changes-panel".to_owned()));
    assert!(!changes.read_with(cx, |changes, _| changes.is_showing()));
    until(cx, |cx| shows(cx, "file-tab-changes".to_owned()));
    click(cx, "file-tab-changes");
    until(cx, |cx| shows(cx, "diff-tab".to_owned()));
    assert!(changes.read_with(cx, |changes, _| changes.is_showing()));
}

#[gpui::test]
fn changes_refreshes_the_visible_base_after_overlapping_requests(cx: &mut TestAppContext) {
    let env = Env::new();
    let project = env.project();
    repository(&project, &[("a.txt", "base\n")]);
    let benchmark = std::env::var_os("TRAMA_DIFF_BENCHMARK");
    if benchmark.is_some() {
        for folder in 0..100 {
            let dir = project.join(format!("fixture/{folder:03}"));
            std::fs::create_dir_all(&dir).unwrap();
            for index in 0..300 {
                std::fs::write(dir.join(format!("{index:03}.txt")), "fixture\n").unwrap();
            }
        }
    }
    git(&project, &["add", "."]);
    git(
        &project,
        &["commit", "-q", "--allow-empty", "-m", "Fixture"],
    );
    git(&project, &["checkout", "-q", "-b", "topic"]);
    write(&project, "committed.txt", "already committed\n");
    git(&project, &["add", "."]);
    git(&project, &["commit", "-q", "-m", "Topic"]);
    let (window, cx) = open_changes(&env, cx);
    assert!(files(&window, cx).contains(&PathBuf::from("committed.txt")));
    write(&project, "a.txt", "fresh on disk\n");
    let poll = std::time::Instant::now();
    cx.executor()
        .advance_clock(trama_app::thread_changes::REFRESH_INTERVAL);
    until(cx, |cx| {
        files(&window, cx).contains(&PathBuf::from("a.txt"))
    });
    let poll_time = poll.elapsed();

    let model = changes(&window, cx).unwrap();
    let started = std::time::Instant::now();
    model.update(cx, |model, cx| {
        model.reload(cx);
        model.set_base(DiffBase::LastCommit, cx);
        model.set_base(DiffBase::default_branch(), cx);
        model.set_base(DiffBase::LastCommit, cx);
    });
    until(cx, |cx| files(&window, cx) == [PathBuf::from("a.txt")]);
    if let Some(output) = benchmark {
        let switch_time = started.elapsed();
        std::fs::write(
            output,
            format!("poll={poll_time:?}\nbase_switch={switch_time:?}\n"),
        )
        .unwrap();
    }
    assert_eq!(labels(&window, cx), ["a.txt"]);
}

#[gpui::test]
fn the_diff_is_unified_with_excerpts_that_expand_and_open_the_file(cx: &mut TestAppContext) {
    let env = Env::new();
    let project = env.project();
    let old = numbered(60);
    repository(&project, &[("long.txt", &old)]);
    write(
        &project,
        "long.txt",
        &old.replace("line 30\n", "line thirty\n"),
    );
    let (window, cx) = open_changes(&env, cx);
    until(cx, |cx| files(&window, cx).len() == 1);
    let tab = diff(&window, cx);

    let kinds = tab.read_with(cx, |tab, _| {
        tab.rows()
            .iter()
            .map(|row| match row {
                DiffRow::Header(_) => "header",
                DiffRow::Gap { .. } => "gap",
                DiffRow::Line { .. } => "line",
                DiffRow::Binary(_) | DiffRow::ProjectError { .. } => "other",
            })
            .collect::<Vec<_>>()
    });
    assert_eq!(kinds[0], "header");
    assert_eq!(kinds[1], "gap");
    assert_eq!(kinds.iter().filter(|kind| **kind == "line").count(), 8);
    assert_eq!(kinds.last(), Some(&"gap"));
    let deleted = tab.read_with(cx, |tab, _| {
        tab.rows()
            .iter()
            .position(|row| matches!(row, DiffRow::Line { .. }))
            .map(|first| tab.line_text(first + 3))
            .unwrap()
            .map(str::to_owned)
    });
    assert_eq!(deleted.as_deref(), Some("line 30\n"));
    assert!(shows(cx, "diff-line-0-29-deleted".to_owned()));
    assert!(shows(cx, "diff-line-0-30-added".to_owned()));

    // "Expand Excerpt" above the change reveals hidden lines.
    let before = tab.read_with(cx, |tab, _| tab.rows().len());
    click(cx, "expand-up-0-1");
    until(cx, |cx| {
        tab.read_with(cx, |tab, _| tab.rows().len()) == before + 6
    });

    // ⌥↩ on the added line opens the file at it.
    let added = tab.read_with(cx, |tab, _| {
        tab.rows()
            .iter()
            .position(|row| matches!(row, DiffRow::Line { line, .. } if *line == 30))
            .unwrap()
    });
    click(cx, "diff-line-0-30-added");
    assert_eq!(tab.read_with(cx, |tab, _| tab.cursor()), added);
    assert_eq!(
        tab.read_with(cx, |tab, _| tab.cursor_line().map(|(_, line)| line.kind)),
        Some(LineKind::Added)
    );
    // ⇧↩ expands the hidden runs above and below the excerpt of the cursor.
    let before = tab.read_with(cx, |tab, _| tab.rows().len());
    press(cx, "shift-enter");
    assert_eq!(tab.read_with(cx, |tab, _| tab.rows().len()), before + 12);
    assert_eq!(
        tab.read_with(cx, |tab, _| tab.cursor_line().map(|(_, line)| line.new)),
        Some(Some(29)),
        "the cursor stays on its line"
    );
    press(cx, "alt-enter");
    until(cx, |cx| {
        active_path(&window, cx) == Some(PathBuf::from("long.txt"))
    });
    let row = crate::file_pane::active(&window, cx)
        .unwrap()
        .read_with(cx, trama_app::file_tab::FileTab::caret_row);
    assert_eq!(row, Some(29));
}

#[gpui::test]
fn the_diff_view_keys_go_over_the_files_and_fold_them(cx: &mut TestAppContext) {
    let env = Env::new();
    let project = env.project();
    repository(
        &project,
        &[("a.txt", "a\n"), ("b.txt", "b\n"), ("c.txt", "c\n")],
    );
    for name in ["a.txt", "b.txt", "c.txt"] {
        write(&project, name, "changed\n");
    }
    let (window, cx) = open_changes(&env, cx);
    until(cx, |cx| files(&window, cx).len() == 3);
    click(cx, "diff-file-a.txt");
    assert_eq!(cursor_row(&window, cx), DiffRow::Header(0));

    press(cx, &modifier("]"));
    assert_eq!(cursor_row(&window, cx), DiffRow::Header(1));
    press(cx, &modifier("]"));
    assert_eq!(cursor_row(&window, cx), DiffRow::Header(2));
    press(cx, "down");
    assert!(matches!(
        cursor_row(&window, cx),
        DiffRow::Line { file: 2, .. }
    ));
    // To the previous file, as the reference's `MoveToPreviousFile`.
    press(cx, &modifier("["));
    assert_eq!(cursor_row(&window, cx), DiffRow::Header(1));

    let tab = diff(&window, cx);
    let checkout = tab.read_with(cx, |tab, _| tab.files()[1].0);
    press(cx, "tab");
    assert!(tab.read_with(cx, |tab, _| tab.is_folded(checkout, Path::new("b.txt"))));
    assert_eq!(cursor_row(&window, cx), DiffRow::Header(1));
    press(cx, "enter");
    assert!(!tab.read_with(cx, |tab, _| tab.is_folded(checkout, Path::new("b.txt"))));

    press(cx, "shift-tab");
    let all_folded = |cx: &VisualTestContext| {
        tab.read_with(cx, |tab, _| {
            tab.rows()
                .iter()
                .all(|row| matches!(row, DiffRow::Header(_)))
        })
    };
    assert!(all_folded(cx));
    press(cx, "shift-tab");
    assert!(!all_folded(cx));

    // "Collapse File" and "Expand File" in the header.
    click(cx, "diff-file-c.txt-fold");
    let c = tab.read_with(cx, |tab, _| tab.files()[2].0);
    assert!(tab.read_with(cx, |tab, _| tab.is_folded(c, Path::new("c.txt"))));
    click(cx, "diff-file-c.txt-fold");
    assert!(!tab.read_with(cx, |tab, _| tab.is_folded(c, Path::new("c.txt"))));

    // "Open File" in the header opens the file.
    click(cx, "diff-file-a.txt-open");
    until(cx, |cx| {
        active_path(&window, cx) == Some(PathBuf::from("a.txt"))
    });
}

#[gpui::test]
fn the_base_switches_between_branch_and_last_commit_with_the_references_errors(
    cx: &mut TestAppContext,
) {
    let env = Env::new();
    let project = env.project();
    repository(&project, &[("a.txt", "a\n")]);
    git(&project, &["branch", "-M", "trunk"]);
    write(&project, "a.txt", "b\n");
    let (window, cx) = open_changes(&env, cx);
    until(cx, |cx| {
        shows(cx, format!("diff-state-{NO_DEFAULT_BRANCH}"))
    });
    assert!(shows(
        cx,
        format!("changes-panel-state-{NO_DEFAULT_BRANCH}")
    ));
    // "The default comparison branch main is not in this checkout."
    assert!(shows(cx, "diff-state-detail".to_owned()));

    let tab = diff(&window, cx);
    assert!(shows(cx, "diff-base-selector-trigger".to_owned()));
    // "Branch", then "Last Commit".
    let menu = cx.update(|window, cx| base_menu(tab.downgrade(), window, cx));
    choose(&menu, 1, cx);
    until(cx, |cx| files(&window, cx) == [PathBuf::from("a.txt")]);
    assert_eq!(labels(&window, cx), ["a.txt"]);
    assert!(
        !shows(cx, "branch-base-picker".to_owned()),
        "only with Branch"
    );

    // A picked branch replaces the default one: the picker lists the local branches.
    let menu = cx.update(|window, cx| base_menu(tab.downgrade(), window, cx));
    choose(&menu, 0, cx);
    until(cx, |cx| {
        shows(cx, format!("diff-state-{NO_DEFAULT_BRANCH}"))
    });
    click(cx, "branch-base-picker");
    until(cx, |cx| {
        tab.read_with(cx, |tab, _| tab.local_branches().map(<[String]>::to_vec))
            == Some(vec!["trunk".to_owned()])
    });
    // Under "Your Checkout", "trunk".
    let menu = tab.read_with(cx, |tab, _| tab.open_branch_menu()).unwrap();
    choose(&menu, 0, cx);
    until(cx, |cx| files(&window, cx) == [PathBuf::from("a.txt")]);
    let base = changes(&window, cx)
        .unwrap()
        .read_with(cx, |changes, _| changes.base().clone());
    let checkout = tab.read_with(cx, |tab, _| tab.files()[0].0);
    assert_eq!(base.branch_for(checkout), Some("trunk"));
    assert!(shows(cx, "branch-base-picker".to_owned()));
}

#[gpui::test]
fn a_checkout_outside_git_cannot_be_compared(cx: &mut TestAppContext) {
    let env = Env::new();
    write(&env.project(), "notes.md", "n\n");
    let (_, cx) = open_changes(&env, cx);
    until(cx, |cx| {
        shows(cx, format!("diff-state-{COMPARISON_UNAVAILABLE}"))
    });
    assert!(shows(
        cx,
        format!("changes-panel-state-{COMPARISON_UNAVAILABLE}")
    ));
}

#[gpui::test]
fn a_thread_with_an_attached_project_filters_the_diff_by_project(cx: &mut TestAppContext) {
    let env = Env::new();
    let project = env.project();
    repository(&project, &[("a.txt", "a\n")]);
    write(&project, "a.txt", "aa\n");
    let api = std::fs::canonicalize(env.dir.path()).unwrap().join("api");
    repository(&api, &[("b.txt", "b\n")]);
    write(&api, "b.txt", "bb\n");
    env.server.reply(answer("Done."));
    let thread = env.answered("Change both");
    let runtime = env.runtime().clone();
    let dir = api;
    let notes = env.dir.path().join("notes");
    std::fs::create_dir(&notes).unwrap();
    env.tokio
        .block_on(env.host.spawn(async move {
            runtime.attach_project(thread, &dir, None).await?;
            runtime.attach_project(thread, &notes, None).await
        }))
        .unwrap()
        .unwrap();
    let (window, cx) = env.open(cx);
    open_thread(&window, thread, cx);
    cx.dispatch_action(trama_app::ToggleChangesPanel);
    until(cx, |cx| {
        shows(cx, "diff-tab".to_owned()) && files(&window, cx).len() == 2
    });

    // Each project under its name in the panel, and the filter in the diff's bar.
    let project_rows = window.read_with(cx, |window, cx| {
        window
            .changes_panel()
            .read(cx)
            .rows()
            .iter()
            .filter(|row| row.kind == RowKind::Project)
            .count()
    });
    assert_eq!(project_rows, 3);
    assert!(labels(&window, cx).contains(&"b.txt".to_owned()));
    assert!(shows(
        cx,
        format!("changes-panel-state-{COMPARISON_UNAVAILABLE}")
    ));
    assert!(shows(cx, "changes-unavailable-detail".to_owned()));
    assert!(shows(cx, "diff-worktree-selector-trigger".to_owned()));
    let changes = changes(&window, cx).unwrap();
    // "All Projects", the thread's own project, then "api".
    let menu = cx.update(|window, cx| project_menu(&changes, window, cx));
    choose(&menu, 2, cx);
    until(cx, |cx| files(&window, cx) == [PathBuf::from("b.txt")]);
    assert_eq!(labels(&window, cx), ["b.txt"]);

    let menu = cx.update(|window, cx| project_menu(&changes, window, cx));
    choose(&menu, 0, cx);
    until(cx, |cx| files(&window, cx).len() == 2);
}

#[gpui::test]
fn default_diff_base_last_turn_shows_only_what_changed_since_the_last_turn_started(
    cx: &mut TestAppContext,
) {
    let env = Env::new();
    let project = env.project();
    repository(&project, &[("a.txt", "a\n"), ("b.txt", "b\n")]);
    // The person's edit before the turn is not the turn's change.
    write(&project, "a.txt", "the person's\n");
    std::fs::write(
        env.settings_file(),
        r#"{ "file_pane": { "default_diff_base": "last_turn" } }"#,
    )
    .unwrap();
    env.server.reply(answer("Done."));
    let thread = env.answered("Change b");
    write(&project, "b.txt", "after the turn\n");
    let (window, cx) = env.open(cx);
    open_thread(&window, thread, cx);
    cx.dispatch_action(trama_app::ToggleChangesPanel);
    until(cx, |cx| {
        shows(cx, "diff-tab".to_owned()) && files(&window, cx) == [PathBuf::from("b.txt")]
    });
    let base = changes(&window, cx)
        .unwrap()
        .read_with(cx, |changes, _| changes.base().clone());
    assert_eq!(base, DiffBase::LastTurn);
    assert!(shows(cx, "diff-base-label-Since Last Turn".to_owned()));
    assert_eq!(labels(&window, cx), ["b.txt"]);

    // "Cycle Diff Base" (⌥⇥), as the reference's: Last Turn, Last Commit, Branch.
    let tab = diff(&window, cx);
    let focus = tab.read_with(cx, gpui::Focusable::focus_handle);
    cx.update(|window, cx| window.focus(&focus, cx));
    press(cx, "alt-tab");
    until(cx, |cx| {
        files(&window, cx) == [PathBuf::from("a.txt"), PathBuf::from("b.txt")]
    });
    assert!(shows(cx, "diff-base-label-Since Last Commit".to_owned()));
    press(cx, "alt-tab");
    until(cx, |cx| shows(cx, "diff-base-label-Since main".to_owned()));
    // "Branch", "Last Commit", "Last Turn".
    let menu = cx.update(|window, cx| base_menu(tab.downgrade(), window, cx));
    choose(&menu, 2, cx);
    until(cx, |cx| files(&window, cx) == [PathBuf::from("b.txt")]);
}

fn seen_of(window: &Entity<TramaWindow>, cx: &VisualTestContext) -> Vec<bool> {
    let tab = diff(window, cx);
    tab.read_with(cx, |tab, cx| {
        tab.files()
            .iter()
            .map(|(checkout, path)| tab.is_seen(*checkout, path, cx))
            .collect()
    })
}

fn folded_of(window: &Entity<TramaWindow>, cx: &VisualTestContext) -> Vec<bool> {
    let tab = diff(window, cx);
    tab.read_with(cx, |tab, _| {
        tab.files()
            .iter()
            .map(|(checkout, path)| tab.is_folded(*checkout, path))
            .collect()
    })
}

fn kept_marks(env: &Env, thread: trama_core::ThreadId) -> usize {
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

#[gpui::test]
fn files_are_marked_as_seen_with_the_progress_the_menu_and_after_a_restart(
    cx: &mut TestAppContext,
) {
    let env = Env::new();
    let project = env.project();
    repository(&project, &[("a.txt", "a\n"), ("b.txt", "b\n")]);
    write(&project, "a.txt", "aa\n");
    write(&project, "b.txt", "bb\n");
    env.server.reply(answer("Done."));
    let thread = env.answered("Change both");
    let (window, vcx) = env.open(cx);
    open_thread(&window, thread, vcx);
    vcx.dispatch_action(trama_app::ToggleChangesPanel);
    let cx = vcx;
    until(cx, |cx| files(&window, cx).len() == 2);
    let seen_text = |cx: &VisualTestContext| {
        changes(&window, cx)
            .unwrap()
            .read_with(cx, |changes, _| changes.seen_progress())
    };
    assert_eq!(seen_text(cx), (0, 2));
    assert!(shows(cx, "diff-seen-progress".to_owned()));

    // The box in the header marks the file as seen, and the file folds.
    click(cx, "diff-file-a.txt-seen");
    until(cx, |cx| seen_of(&window, cx) == [true, false]);
    assert_eq!(folded_of(&window, cx), [true, false]);
    assert_eq!(seen_text(cx), (1, 2));
    assert!(shows(cx, "diff-file-a.txt-seen-on".to_owned()));

    // ⌘⌥Y marks the file of the cursor.
    let tab = diff(&window, cx);
    let focus = tab.read_with(cx, gpui::Focusable::focus_handle);
    cx.update(|window, cx| window.focus(&focus, cx));
    press(cx, &modifier("cmd-]"));
    press(cx, &modifier("cmd-alt-y"));
    until(cx, |cx| seen_of(&window, cx) == [true, true]);
    assert_eq!(seen_text(cx), (2, 2));

    // "…": "Expand All Files" with every file folded, "Mark All as Unseen" with every one seen,
    // then "Hide Comments".
    let menu = cx.update(|window, cx| display_options_menu(tab.downgrade(), window, cx));
    choose(&menu, 1, cx);
    until(cx, |cx| seen_of(&window, cx) == [false, false]);
    assert_eq!(folded_of(&window, cx), [false, false]);
    let menu = cx.update(|window, cx| display_options_menu(tab.downgrade(), window, cx));
    choose(&menu, 0, cx);
    until(cx, |cx| folded_of(&window, cx) == [true, true]);
    let menu = cx.update(|window, cx| display_options_menu(tab.downgrade(), window, cx));
    choose(&menu, 0, cx);
    until(cx, |cx| folded_of(&window, cx) == [false, false]);
    let menu = cx.update(|window, cx| display_options_menu(tab.downgrade(), window, cx));
    choose(&menu, 2, cx);
    assert!(!tab.read_with(cx, |tab, _| tab.comments_shown()));
    // ⌘⇧Y marks every file.
    press(cx, &modifier("cmd-shift-y"));
    until(cx, |cx| seen_of(&window, cx) == [true, true]);

    // A file that changes again shows as unseen.
    write(&project, "b.txt", "bbb\n");
    changes(&window, cx)
        .unwrap()
        .update(cx, ThreadChanges::reload);
    until(cx, |cx| seen_of(&window, cx) == [true, false]);

    // The marks come back after a restart.
    until(cx, |_| kept_marks(&env, thread) == 2);
    let account = std::sync::Arc::new(trama_app::LocalAccount::named(crate::common::PERSON));
    let (window, cx) = crate::common::open_window(&mut cx.cx, env.restarted_host(), account);
    open_thread(&window, thread, cx);
    // The drawer kept its Changes panel; "Review Changes" opens the diff, which does not come back.
    window.update_in(cx, |window, w, cx| window.review_changes(None, true, w, cx));
    until(cx, |cx| {
        shows(cx, "diff-tab".to_owned()) && seen_of(&window, cx) == [true, false]
    });
}
