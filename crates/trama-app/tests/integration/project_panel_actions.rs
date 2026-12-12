//! The actions of the Project panel (#203), in the GPUI test context: the context menu of an
//! entry as the reference's installed app, with Rename (L153); creating, renaming and deleting
//! from the tree, with the reference's name errors and the delete confirmation; the open tabs
//! following a rename or a delete; the keys of the tree; and the settings that hide the `.trama`
//! folder from the tree and from git (L154).

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::path::Path;

use gpui::{Entity, Focusable as _, Modifiers, MouseButton, TestAppContext, VisualTestContext};
use trama_app::file_pane_state::{StoredAxis, StoredItem, StoredLayout, StoredNode, StoredState};
use trama_app::file_tab::FileTab;
use trama_app::project_entry::EntryKind;
use trama_app::project_panel::{
    Editing, FileManager, MenuItem, ProjectPanel, REFRESH_INTERVAL, entry_context_menu,
    read_only_reason,
};
use trama_app::right_drawer::RightPanel;
use trama_app::{
    CopyRelativePath, FoldDirectory, NewDirectory, NewFile, OpenWithSystem, TramaWindow,
    UnfoldDirectory,
};

use crate::common::{Env, PATIENCE, answer, bounds, loaded, open_thread, shows, until};
use crate::file_pane::{
    active, active_path, choose, click, open_in_tree, open_tree, pane, tab_message, tabs, write,
};

fn panel(window: &Entity<TramaWindow>, cx: &VisualTestContext) -> Entity<ProjectPanel> {
    window.read_with(cx, |window, _| window.project_panel().clone())
}

/// The labels of the rows below the root.
fn labels(window: &Entity<TramaWindow>, cx: &VisualTestContext) -> Vec<String> {
    panel(window, cx).read_with(cx, |panel, _| {
        panel
            .rows()
            .iter()
            .skip(1)
            .map(|row| row.label.clone())
            .collect()
    })
}

#[gpui::test]
fn the_trama_folder_shows_unless_the_setting_hides_it(cx: &mut TestAppContext) {
    let env = Env::new();
    write(&env.project(), "a.txt", "a\n");
    let (window, cx) = open_tree(&env, cx);
    assert_eq!(labels(&window, cx), [".trama", "a.txt"]);

    fs::write(
        env.settings_file(),
        r#"{"project_panel": {"hide_trama_dir": true}}"#,
    )
    .unwrap();
    until(cx, |cx| {
        cx.executor().advance_clock(REFRESH_INTERVAL);
        labels(&window, cx) == ["a.txt"]
    });
    assert!(Path::new(&env.project()).join(".trama").is_dir());
}

#[gpui::test]
fn opening_a_thread_puts_the_trama_folder_in_the_exclude_file_when_the_setting_asks(
    cx: &mut TestAppContext,
) {
    let env = Env::new();
    let root = env.project();
    write(&root, "a.txt", "a\n");
    let git = std::process::Command::new("git")
        .args(["init", "-q"])
        .current_dir(&root)
        .status()
        .unwrap();
    assert!(git.success());
    fs::write(
        env.settings_file(),
        r#"{"git": {"ignore_trama_dir": true}}"#,
    )
    .unwrap();

    let (_window, cx) = open_tree(&env, cx);

    let exclude = root.join(".git/info/exclude");
    until(cx, |_| {
        fs::read_to_string(&exclude).is_ok_and(|text| text.contains("/.trama/"))
    });
}

/// Selects the entry, opening the folders above it, with the focus in the tree.
#[track_caller]
fn select(window: &Entity<TramaWindow>, cx: &mut VisualTestContext, path: &str) {
    let panel = panel(window, cx);
    cx.update(|window, cx| {
        panel.update(cx, |panel, cx| {
            let root = panel.root().unwrap().to_path_buf();
            panel.reveal(&root, Path::new(path), cx);
        });
        window.focus(&panel.focus_handle(cx), cx);
    });
    cx.run_until_parked();
    until(cx, |cx| {
        cx.executor().advance_clock(REFRESH_INTERVAL);
        panel.read_with(cx, |panel, _| {
            panel.selected() == Some(Path::new(path))
                && panel.rows().iter().any(|row| row.path == Path::new(path))
        })
    });
}

fn press(cx: &mut VisualTestContext, keys: &str) {
    cx.simulate_keystrokes(keys);
    cx.run_until_parked();
}

fn editing(window: &Entity<TramaWindow>, cx: &VisualTestContext) -> Option<Editing> {
    panel(window, cx).read_with(cx, |panel, _| panel.editing().cloned())
}

fn error(window: &Entity<TramaWindow>, cx: &VisualTestContext) -> Option<String> {
    panel(window, cx).read_with(cx, |panel, _| panel.edit_error().map(str::to_owned))
}

fn selected(window: &Entity<TramaWindow>, cx: &VisualTestContext) -> Option<String> {
    panel(window, cx).read_with(cx, |panel, _| {
        panel.selected().map(|path| path.display().to_string())
    })
}

/// The menu of the entry, as the right click opens it.
fn menu(window: &Entity<TramaWindow>, cx: &VisualTestContext, path: &str) -> Vec<String> {
    let panel = panel(window, cx);
    panel.read_with(cx, |panel, _| {
        let index = panel
            .rows()
            .iter()
            .position(|row| row.path == Path::new(path))
            .unwrap();
        panel
            .menu_items(index)
            .into_iter()
            .map(|item| match item {
                MenuItem::Separator => "-".to_owned(),
                MenuItem::Entry {
                    label,
                    reason: None,
                } => label.to_owned(),
                MenuItem::Entry {
                    label,
                    reason: Some(reason),
                } => format!("{label} ({reason})"),
            })
            .collect()
    })
}

#[gpui::test]
fn the_menu_has_the_entries_of_the_reference_in_order(cx: &mut TestAppContext) {
    let env = Env::new();
    write(&env.project(), "src/main.rs", "fn main() {}\n");
    write(&env.project(), "src/lib.rs", "\n");
    write(&env.project(), "README.md", "# readme\n");
    let (window, cx) = open_tree(&env, cx);

    let reveal = if cfg!(target_os = "macos") {
        "Reveal in Finder"
    } else {
        "Reveal in File Manager"
    };
    let common = [
        "New File",
        "New Folder",
        "-",
        "Open in Default App",
        reveal,
        "-",
        "Copy Path",
        "Copy Relative Path",
        "-",
    ];
    let file = [&common[..], &["Collapse All", "-", "Rename", "Delete"]].concat();
    assert_eq!(menu(&window, cx, "README.md"), file);
    let folder = [
        &common[..],
        &[
            "Unfold Directory",
            "Fold Directory",
            "Collapse All",
            "-",
            "Rename",
            "Delete",
        ],
    ]
    .concat();
    assert_eq!(menu(&window, cx, "src"), folder);
    let root = [&common[..], &["Collapse All"]].concat();
    assert_eq!(menu(&window, cx, ""), root);
}

#[gpui::test]
fn without_write_access_the_changes_are_off_with_the_reason(cx: &mut TestAppContext) {
    use std::os::unix::fs::PermissionsExt as _;
    let env = Env::new();
    write(&env.project(), "locked/a.txt", "a\n");
    let (window, cx) = open_tree(&env, cx);
    let locked = env.project().join("locked");
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o555)).unwrap();
    select(&window, cx, "locked/a.txt");

    let items = menu(&window, cx, "locked/a.txt");
    select(&window, cx, "locked");
    let folder_items = menu(&window, cx, "locked");
    press(cx, "f2");
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(editing(&window, cx), None);
    assert!(folder_items.contains(&format!("Rename ({})", read_only_reason("rename folders"))));
    assert!(items.contains(&format!("New File ({})", read_only_reason("create files"))));
    assert!(items.contains(&format!(
        "New Folder ({})",
        read_only_reason("create folders")
    )));
    assert!(items.contains(&format!("Rename ({})", read_only_reason("rename files"))));
    assert!(items.contains(&format!("Delete ({})", read_only_reason("delete files"))));
    assert_eq!(
        read_only_reason("create files"),
        "This folder is read-only, so you can't create files."
    );
}

#[gpui::test]
fn version_control_metadata_cannot_be_renamed_from_the_tree(cx: &mut TestAppContext) {
    let env = Env::new();
    write(&env.project(), ".jj/repo", "metadata\n");
    let (window, cx) = open_tree(&env, cx);
    select(&window, cx, ".jj");

    assert!(
        menu(&window, cx, ".jj")
            .contains(&format!("Rename ({})", read_only_reason("rename folders")))
    );
    press(cx, "f2");
    assert_eq!(editing(&window, cx), None);
    assert!(env.project().join(".jj/repo").is_file());
}

#[gpui::test]
fn a_new_file_is_named_in_the_tree_and_opens_in_an_editable_tab(cx: &mut TestAppContext) {
    let env = Env::new();
    write(&env.project(), "src/main.rs", "fn main() {}\n");
    let (window, cx) = open_tree(&env, cx);
    select(&window, cx, "src/main.rs");

    cx.dispatch_action(NewFile);
    cx.run_until_parked();
    assert_eq!(
        editing(&window, cx),
        Some(Editing::New {
            parent: "src".into(),
            kind: EntryKind::File,
        })
    );
    assert!(shows(cx, "project-panel-entry-editor".to_owned()));
    cx.simulate_input("lib.rs");
    press(cx, "enter");

    until(cx, |_| env.project().join("src/lib.rs").is_file());
    until(cx, |cx| {
        active_path(&window, cx).as_deref() == Some(Path::new("src/lib.rs"))
            && tab_message(&window, cx).is_none()
    });
    assert_eq!(editing(&window, cx), None);
    assert_eq!(selected(&window, cx).as_deref(), Some("src/lib.rs"));
    let tab = active(&window, cx).unwrap();
    assert!(!tab.read_with(cx, FileTab::read_only));
    cx.simulate_input("pub fn run() {}");
    until(cx, |_| {
        fs::read_to_string(env.project().join("src/lib.rs")).unwrap() == "pub fn run() {}"
    });
}

#[gpui::test]
fn a_new_folder_makes_the_folders_between_and_a_final_slash_makes_a_folder(
    cx: &mut TestAppContext,
) {
    let env = Env::new();
    write(&env.project(), "a.txt", "a\n");
    let (window, cx) = open_tree(&env, cx);
    select(&window, cx, "a.txt");

    cx.dispatch_action(NewDirectory);
    cx.run_until_parked();
    cx.simulate_input("docs/guide");
    press(cx, "enter");
    until(cx, |_| env.project().join("docs/guide").is_dir());
    until(cx, |cx| {
        selected(&window, cx).as_deref() == Some("docs/guide")
    });
    assert!(active(&window, cx).is_none(), "a folder opens nothing");

    select(&window, cx, "a.txt");
    cx.dispatch_action(NewFile);
    cx.run_until_parked();
    cx.simulate_input("notes/");
    press(cx, "enter");
    until(cx, |_| env.project().join("notes").is_dir());
}

#[gpui::test]
fn a_refused_name_shows_the_references_error_and_the_field_stays(cx: &mut TestAppContext) {
    let env = Env::new();
    write(&env.project(), "README.md", "# readme\n");
    let (window, cx) = open_tree(&env, cx);
    select(&window, cx, "README.md");
    cx.dispatch_action(NewFile);
    cx.run_until_parked();

    for (typed, refused) in [
        ("README.md", "“README.md” already exists."),
        (
            "readme.md",
            "“readme.md” differs only in letter case from the existing “README.md”.",
        ),
        ("a\\b", "Names can't contain “\\”."),
        ("/etc", "Names can't start with “/”."),
        ("a//b", "Path segments can't be empty, “.”, or “..”."),
        (
            "README.md/x",
            "“README.md” is a file, so it can't contain other entries.",
        ),
        (".git/x", "“.git/x” is inside version-control metadata."),
    ] {
        cx.simulate_keystrokes("cmd-a backspace");
        cx.simulate_input(typed);
        press(cx, "enter");
        until(cx, |cx| error(&window, cx).as_deref() == Some(refused));
        assert!(shows(cx, "project-panel-entry-error".to_owned()));
        assert!(editing(&window, cx).is_some(), "{typed}");
    }

    cx.simulate_input("x");
    cx.run_until_parked();
    assert_eq!(error(&window, cx), None, "typing hides the error");
    assert!(!env.project().join(".git/xx").exists());
}

#[gpui::test]
fn escape_an_empty_name_or_leaving_the_field_creates_nothing(cx: &mut TestAppContext) {
    let env = Env::new();
    write(&env.project(), "a.txt", "a\n");
    let (window, cx) = open_tree(&env, cx);
    select(&window, cx, "a.txt");
    let before = labels(&window, cx);

    cx.dispatch_action(NewFile);
    cx.run_until_parked();
    cx.simulate_input("b.txt");
    press(cx, "escape");
    assert_eq!(editing(&window, cx), None);

    cx.dispatch_action(NewFile);
    cx.run_until_parked();
    cx.simulate_input("   ");
    press(cx, "enter");
    assert_eq!(editing(&window, cx), None);

    // A window without the focus keeps the field; once the window is active, leaving the field
    // drops it.
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    cx.dispatch_action(NewFile);
    cx.run_until_parked();
    cx.simulate_input("c.txt");
    click(cx, "project-entry-a.txt");
    // The focus listeners run when the window draws.
    until(cx, |cx| {
        shows(cx, "project-panel".to_owned()) && editing(&window, cx).is_none()
    });

    cx.executor().advance_clock(REFRESH_INTERVAL);
    cx.run_until_parked();
    assert_eq!(labels(&window, cx), before);
}

#[gpui::test]
fn rename_with_f2_moves_the_file_and_its_open_tab(cx: &mut TestAppContext) {
    let env = Env::new();
    write(&env.project(), "notes.txt", "kept\n");
    write(&env.project(), "other.txt", "other\n");
    let (window, cx) = open_tree(&env, cx);
    open_in_tree(&window, cx, "notes.txt");
    select(&window, cx, "notes.txt");

    press(cx, "f2");
    assert_eq!(
        editing(&window, cx),
        Some(Editing::Rename {
            path: "notes.txt".into()
        })
    );
    cx.simulate_input("other.txt");
    press(cx, "enter");
    assert_eq!(
        error(&window, cx).as_deref(),
        Some("“other.txt” already exists.")
    );
    cx.simulate_keystrokes("cmd-a backspace");
    cx.simulate_input("sub/x.txt");
    press(cx, "enter");
    until(cx, |cx| {
        error(&window, cx).as_deref() == Some("Enter a filename, not a path.")
    });

    press(cx, "escape");
    press(cx, "f2");
    cx.simulate_input("journal.md");
    press(cx, "enter");

    until(cx, |_| env.project().join("journal.md").is_file());
    assert!(!env.project().join("notes.txt").exists());
    until(cx, |cx| tabs(&window, cx) == [Path::new("journal.md")]);
    let tab = active(&window, cx).unwrap();
    assert_eq!(tab.read_with(cx, |tab, _| tab.title()), "journal.md");
    assert!(!tab.read_with(cx, FileTab::deleted));
    assert_eq!(selected(&window, cx).as_deref(), Some("journal.md"));
    until(cx, |cx| {
        tab.read_with(cx, FileTab::language_name).as_deref() == Some("Markdown")
    });

    let focus = tab.read_with(cx, gpui::Focusable::focus_handle);
    cx.update(|window, cx| window.focus(&focus, cx));
    cx.simulate_input("still ");
    until(cx, |_| {
        fs::read_to_string(env.project().join("journal.md")).unwrap() == "still kept\n"
    });
    assert!(!env.project().join("notes.txt").exists());
}

#[gpui::test]
fn an_edit_during_rename_is_saved_at_the_new_path(cx: &mut TestAppContext) {
    let env = Env::new();
    let root = env.project();
    write(&root, "before.txt", "text\n");
    let (window, cx) = open_tree(&env, cx);
    open_in_tree(&window, cx, "before.txt");
    let tab = active(&window, cx).unwrap();
    let editor = tab.read_with(cx, |tab, _| tab.editor().unwrap().clone());
    select(&window, cx, "before.txt");
    press(cx, "f2");
    cx.simulate_keystrokes("cmd-a backspace");
    cx.simulate_input("after.txt");

    let held = trama_tools::reserve(&root, &root, &trama_tools::CancellationToken::new()).unwrap();
    press(cx, "enter");
    assert!(root.join("before.txt").exists());
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| editor.handle_input("pending ", window, cx));
    });
    drop(held);

    until(cx, |_| {
        fs::read_to_string(root.join("after.txt")).is_ok_and(|text| text == "pending text\n")
    });
    assert!(!root.join("before.txt").exists());
    assert_eq!(
        tab.read_with(cx, FileTab::text).as_deref(),
        Some("pending text\n")
    );
}

#[gpui::test]
fn delete_confirmation_stays_with_the_checkout_it_named(cx: &mut TestAppContext) {
    let env = Env::new();
    let first = env.project();
    let second = first.with_file_name("other-project");
    write(&first, "same.txt", "first\n");
    write(&second, "same.txt", "second\n");
    env.server.reply(answer("First."));
    let first_thread = env.answered("Open the first project");
    env.server.reply(answer("Second."));
    let handle = env.start_in(second.clone(), "Open the other project");
    let second_thread = handle.thread();
    env.finish(handle);
    let (window, cx) = env.open(cx);
    until(cx, |cx| loaded(&window, cx));
    open_thread(&window, first_thread, cx);
    cx.dispatch_action(trama_app::ToggleProjectPanel);
    until(cx, |cx| {
        labels(&window, cx).contains(&"same.txt".to_owned())
    });

    select(&window, cx, "same.txt");
    press(cx, "delete");
    assert!(cx.pending_prompt().is_some());
    open_thread(&window, second_thread, cx);
    until(cx, |cx| {
        panel(&window, cx).read_with(cx, |panel, _| {
            panel.root().is_some_and(|root| {
                fs::read_to_string(root.join("same.txt")).is_ok_and(|text| text == "second\n")
            })
        })
    });
    cx.simulate_prompt_answer("Delete");
    until(cx, |_| {
        !first.join("same.txt").exists() || !second.join("same.txt").exists()
    });

    assert!(!first.join("same.txt").exists());
    assert_eq!(
        fs::read_to_string(second.join("same.txt")).unwrap(),
        "second\n"
    );
}

#[gpui::test]
fn delete_asks_first_and_the_open_tab_keeps_the_last_contents(cx: &mut TestAppContext) {
    let env = Env::new();
    for name in ["a.txt", "b.txt", "c.txt"] {
        write(&env.project(), name, "text\n");
    }
    let (window, cx) = open_tree(&env, cx);
    open_in_tree(&window, cx, "b.txt");
    select(&window, cx, "b.txt");

    press(cx, "delete");
    assert_eq!(
        cx.pending_prompt(),
        Some((
            "Are you sure you want to permanently delete b.txt?".to_owned(),
            "This cannot be undone.".to_owned()
        ))
    );
    cx.simulate_prompt_answer("Cancel");
    cx.run_until_parked();
    assert!(env.project().join("b.txt").exists());

    press(cx, "delete");
    cx.simulate_prompt_answer("Delete");
    until(cx, |_| !env.project().join("b.txt").exists());
    until(cx, |cx| selected(&window, cx).as_deref() == Some("c.txt"));
    let tab = active(&window, cx).unwrap();
    until(cx, |cx| tab.read_with(cx, FileTab::deleted));
    assert_eq!(tabs(&window, cx), [Path::new("b.txt")]);

    select(&window, cx, "c.txt");
    press(cx, "cmd-backspace");
    cx.simulate_prompt_answer("Delete");
    until(cx, |cx| selected(&window, cx).as_deref() == Some("a.txt"));
}

#[gpui::test]
fn a_folder_goes_with_everything_in_it_and_the_root_cannot_go(cx: &mut TestAppContext) {
    let env = Env::new();
    write(&env.project(), "docs/a.md", "a\n");
    write(&env.project(), "docs/b/c.md", "c\n");
    write(&env.project(), "z.txt", "z\n");
    let (window, cx) = open_tree(&env, cx);
    select(&window, cx, "docs/b/c.md");
    open_in_tree(&window, cx, "docs/b/c.md");
    select(&window, cx, "docs");

    press(cx, "delete");
    assert_eq!(
        cx.pending_prompt().map(|(question, _)| question),
        Some("Are you sure you want to permanently delete docs?".to_owned())
    );
    cx.simulate_prompt_answer("Delete");
    until(cx, |_| !env.project().join("docs").exists());
    let tab = active(&window, cx).unwrap();
    until(cx, |cx| tab.read_with(cx, FileTab::deleted));

    select(&window, cx, "");
    press(cx, "delete");
    assert!(!cx.has_pending_prompt());
}

#[gpui::test]
fn the_paths_copy_and_the_entry_opens_in_the_system(cx: &mut TestAppContext) {
    let env = Env::new();
    write(&env.project(), "docs/guide.md", "g\n");
    let (window, cx) = open_tree(&env, cx);
    select(&window, cx, "docs/guide.md");
    let clipboard =
        |cx: &mut VisualTestContext| cx.read_from_clipboard().and_then(|item| item.text());

    press(cx, "cmd-alt-c");
    let root = panel(&window, cx).read_with(cx, |panel, _| panel.root().unwrap().to_path_buf());
    assert_eq!(
        clipboard(cx),
        Some(root.join("docs/guide.md").display().to_string())
    );
    press(cx, "cmd-alt-shift-c");
    assert_eq!(clipboard(cx).as_deref(), Some("docs/guide.md"));
    select(&window, cx, "");
    cx.dispatch_action(CopyRelativePath);
    cx.run_until_parked();
    assert_eq!(clipboard(cx).as_deref(), Some("project"));

    select(&window, cx, "docs/guide.md");
    let revealed = std::rc::Rc::new(std::cell::RefCell::new(None));
    let seen = revealed.clone();
    cx.update(|_, cx| {
        cx.set_global(FileManager(std::rc::Rc::new(move |path: &Path| {
            *seen.borrow_mut() = Some(path.to_path_buf());
        })));
    });
    press(cx, "cmd-alt-r");
    assert_eq!(*revealed.borrow(), Some(root.join("docs/guide.md")));

    cx.dispatch_action(OpenWithSystem);
    cx.run_until_parked();
    let url = url::Url::from_file_path(root.join("docs/guide.md")).unwrap();
    assert_eq!(cx.opened_url(), Some(url.to_string()));
}

#[gpui::test]
fn collapse_all_closes_every_folder_but_the_root(cx: &mut TestAppContext) {
    let env = Env::new();
    write(&env.project(), "a/one.txt", "1\n");
    write(&env.project(), "b/c/two.txt", "2\n");
    write(&env.project(), "b/three.txt", "3\n");
    let (window, cx) = open_tree(&env, cx);
    select(&window, cx, "b/c/two.txt");
    select(&window, cx, "a/one.txt");
    assert!(labels(&window, cx).contains(&"two.txt".to_owned()));

    press(cx, "cmd-alt-w");
    until(cx, |cx| {
        cx.executor().advance_clock(REFRESH_INTERVAL);
        labels(&window, cx) == [".trama", "a", "b"]
    });
}

#[gpui::test]
fn unfold_shows_each_folder_of_a_folded_row_and_fold_joins_them_again(cx: &mut TestAppContext) {
    let env = Env::new();
    write(&env.project(), ".omc/state/run.json", "{}\n");
    write(&env.project(), "z.txt", "z\n");
    let (window, cx) = open_tree(&env, cx);
    assert!(labels(&window, cx).contains(&".omc/state".to_owned()));
    select(&window, cx, ".omc/state");

    cx.dispatch_action(UnfoldDirectory);
    until(cx, |cx| {
        cx.executor().advance_clock(REFRESH_INTERVAL);
        labels(&window, cx).contains(&".omc".to_owned())
    });
    assert_eq!(
        labels(&window, cx),
        [".omc", "state", "run.json", ".trama", "z.txt"]
    );
    press(cx, "cmd-alt-w");
    assert_eq!(labels(&window, cx), [".omc", ".trama", "z.txt"]);
    select(&window, cx, ".omc");
    cx.dispatch_action(FoldDirectory);
    until(cx, |cx| {
        cx.executor().advance_clock(REFRESH_INTERVAL);
        labels(&window, cx).contains(&".omc/state".to_owned())
    });
}

#[gpui::test]
fn the_menu_entries_act_on_the_entry_clicked(cx: &mut TestAppContext) {
    let env = Env::new();
    write(&env.project(), "a.txt", "a\n");
    write(&env.project(), "b.txt", "b\n");
    let (window, cx) = open_tree(&env, cx);
    select(&window, cx, "a.txt");
    let panel = panel(&window, cx);
    let index = panel.read_with(cx, |panel, _| {
        panel
            .rows()
            .iter()
            .position(|row| row.path == Path::new("b.txt"))
            .unwrap()
    });

    let menu = cx.update(|window, cx| entry_context_menu(&panel, index, window, cx));
    assert_eq!(selected(&window, cx).as_deref(), Some("b.txt"));
    // After New File, New Folder, Open in Default App, Reveal, Copy Path: Copy Relative Path.
    choose(&menu, 5, cx);
    assert_eq!(
        cx.read_from_clipboard()
            .and_then(|item| item.text())
            .as_deref(),
        Some("b.txt")
    );

    let at = bounds(cx, "project-entry-a.txt".to_owned()).center();
    cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
    cx.simulate_mouse_up(at, MouseButton::Right, Modifiers::none());
    cx.run_until_parked();
    assert_eq!(selected(&window, cx).as_deref(), Some("a.txt"));
    let menu = panel
        .read_with(cx, |panel, _| panel.context_menu().cloned())
        .expect("the right click opens the menu");
    choose(&menu, 5, cx);
    assert_eq!(
        cx.read_from_clipboard()
            .and_then(|item| item.text())
            .as_deref(),
        Some("a.txt")
    );
    assert!(panel.read_with(cx, |panel, _| panel.context_menu().is_none()));
}

#[gpui::test]
fn creating_renaming_and_deleting_reach_the_agent_as_external_edits(cx: &mut TestAppContext) {
    let env = Env::new();
    write(&env.project(), "old.txt", "old\n");
    write(&env.project(), "gone.txt", "gone\n");
    let (window, cx) = open_tree(&env, cx);
    let thread = window.read_with(cx, |window, cx| {
        window
            .thread_view()
            .unwrap()
            .read(cx)
            .store()
            .read(cx)
            .thread()
    });

    select(&window, cx, "old.txt");
    press(cx, "f2");
    cx.simulate_keystrokes("cmd-a backspace");
    cx.simulate_input("renamed.txt");
    let root = env.project();
    let held = trama_tools::reserve(&root, &root, &trama_tools::CancellationToken::new()).unwrap();
    press(cx, "enter");
    drop(held);
    // Let the disk change finish while the panel's completion callback is still queued.
    let started = std::time::Instant::now();
    while !root.join("renamed.txt").exists() {
        assert!(
            started.elapsed() < PATIENCE,
            "the rename did not reach the disk"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(editing(&window, cx).is_some());
    let tree = panel(&window, cx);
    until(cx, |cx| {
        cx.executor().advance_clock(REFRESH_INTERVAL);
        tree.read_with(cx, |panel, _| {
            panel.selected() == Some(Path::new("renamed.txt"))
                && panel
                    .rows()
                    .iter()
                    .any(|row| row.path == Path::new("renamed.txt"))
        })
    });
    select(&window, cx, "gone.txt");
    press(cx, "delete");
    cx.simulate_prompt_answer("Delete");
    until(cx, |cx| {
        cx.executor().advance_clock(REFRESH_INTERVAL);
        tree.read_with(cx, |panel, _| {
            panel
                .rows()
                .iter()
                .all(|row| row.path != Path::new("gone.txt"))
        })
    });
    select(&window, cx, "renamed.txt");
    cx.dispatch_action(NewFile);
    cx.run_until_parked();
    cx.simulate_input("made.txt");
    press(cx, "enter");
    until(cx, |_| env.project().join("made.txt").exists());

    env.server.reply(answer("Seen."));
    env.prompt(thread, "What changed?");

    // The last request is the new turn's; the system prompt names the block in every request.
    let body = env
        .server
        .requests()
        .iter()
        .filter(|request| request.path.starts_with("/v1/messages"))
        .map(|request| request.json().to_string())
        .next_back()
        .unwrap();
    for path in ["renamed.txt", "old.txt", "gone.txt", "made.txt"] {
        assert!(body.contains(path), "{path}: {body}");
    }
}

#[gpui::test]
fn new_file_away_from_the_tree_shows_the_project_panel_with_the_field(cx: &mut TestAppContext) {
    let env = Env::new();
    write(&env.project(), "a.txt", "a\n");
    env.server.reply(answer("Done."));
    let thread = env.answered("Look at the files");
    let (window, cx) = env.open(cx);
    open_thread(&window, thread, cx);
    until(cx, |cx| {
        panel(&window, cx).read_with(cx, |panel, _| panel.root().is_some())
    });
    assert_ne!(
        window.read_with(cx, |window, _| window.right_panel()),
        Some(RightPanel::Project)
    );

    cx.dispatch_action(NewDirectory);
    cx.run_until_parked();
    assert_eq!(
        window.read_with(cx, |window, _| window.right_panel()),
        Some(RightPanel::Project)
    );
    assert_eq!(
        editing(&window, cx),
        Some(Editing::New {
            parent: "".into(),
            kind: EntryKind::Folder,
        })
    );
    cx.simulate_input("made");
    press(cx, "enter");
    until(cx, |_| env.project().join("made").is_dir());
}

/// The tab state the thread keeps (#201), as the database holds it.
fn kept_tabs(env: &Env, window: &Entity<TramaWindow>, cx: &VisualTestContext) -> String {
    let thread = window.read_with(cx, |window, cx| {
        window
            .thread_view()
            .unwrap()
            .read(cx)
            .store()
            .read(cx)
            .thread()
    });
    let runtime = env.runtime().clone();
    env.tokio
        .block_on(
            env.host
                .spawn(async move { runtime.file_pane_state(thread).await }),
        )
        .unwrap()
        .unwrap()
        .unwrap_or_default()
}

#[gpui::test]
fn rename_with_f2_moves_a_folder_and_the_tabs_of_its_files(cx: &mut TestAppContext) {
    let env = Env::new();
    write(&env.project(), "src/main.rs", "fn main() {}\n");
    write(&env.project(), "src/lib.rs", "pub fn run() {}\n");
    write(&env.project(), "other/a.txt", "a\n");
    let (window, cx) = open_tree(&env, cx);
    select(&window, cx, "src/lib.rs");
    open_in_tree(&window, cx, "src/lib.rs");
    open_in_tree(&window, cx, "src/main.rs");
    let root = env.project();
    let editor = active(&window, cx)
        .unwrap()
        .read_with(cx, |tab, _| tab.editor().unwrap().clone());
    until(cx, |cx| {
        kept_tabs(&env, &window, cx).contains("src/main.rs")
    });
    select(&window, cx, "src");

    press(cx, "f2");
    assert_eq!(
        editing(&window, cx),
        Some(Editing::Rename { path: "src".into() })
    );
    cx.simulate_input("other");
    press(cx, "enter");
    until(cx, |cx| {
        error(&window, cx).as_deref() == Some("“other” already exists.")
    });
    cx.simulate_keystrokes("cmd-a backspace");
    cx.simulate_input("app");
    let held = trama_tools::reserve(&root, &root, &trama_tools::CancellationToken::new()).unwrap();
    press(cx, "enter");
    assert!(root.join("src/main.rs").is_file());
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.handle_input("// edited\n", window, cx);
        });
    });
    fs::write(root.join("src/lib.rs"), "pub fn edited() {}\n").unwrap();
    drop(held);

    until(cx, |_| env.project().join("app/main.rs").is_file());
    assert!(!env.project().join("src").exists());
    assert_eq!(
        fs::read_to_string(root.join("app/lib.rs")).unwrap(),
        "pub fn edited() {}\n"
    );
    until(cx, |cx| {
        tabs(&window, cx) == [Path::new("app/lib.rs"), Path::new("app/main.rs")]
    });
    let tab = active(&window, cx).unwrap();
    assert_eq!(tab.read_with(cx, |tab, _| tab.title()), "main.rs");
    assert!(!tab.read_with(cx, FileTab::deleted));
    assert_eq!(
        tab.read_with(cx, FileTab::text).as_deref(),
        Some("// edited\nfn main() {}\n")
    );
    until(cx, |_| {
        fs::read_to_string(env.project().join("app/main.rs")).unwrap()
            == "// edited\nfn main() {}\n"
    });
    assert_eq!(selected(&window, cx).as_deref(), Some("app"));
    until(cx, |cx| {
        let kept = kept_tabs(&env, &window, cx);
        kept.contains("app/main.rs") && kept.contains("app/lib.rs") && !kept.contains("src/")
    });

    let focus = tab.read_with(cx, gpui::Focusable::focus_handle);
    cx.update(|window, cx| window.focus(&focus, cx));
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.undo(&editor::actions::Undo, window, cx);
        });
    });
    until(cx, |cx| {
        tab.read_with(cx, FileTab::text).as_deref() == Some("fn main() {}\n")
    });
    until(cx, |_| {
        fs::read_to_string(env.project().join("app/main.rs")).unwrap() == "fn main() {}\n"
    });
}

#[gpui::test]
fn a_folder_rename_keeps_tabs_of_a_thread_that_has_not_opened(cx: &mut TestAppContext) {
    let env = Env::new();
    write(&env.project(), "src/nested/main.txt", "main\n");
    write(&env.project(), "src/nested/other.txt", "other\n");
    write(&env.project(), "extra.txt", "extra\n");
    env.server.reply(answer("Done."));
    let thread = env.answered("Keep file tabs for later");
    let runtime = env.runtime();
    let checkout = env.tokio.block_on(runtime.thread_checkout(thread)).unwrap();
    let saved = |folder: &str| {
        let by_id = |path: String| StoredItem {
            checkout_id: Some(checkout.id),
            root: None,
            link_checkout: None,
            path: path.into(),
        };
        let main = by_id(format!("src/{folder}/main.txt"));
        let left = StoredNode::Leaf {
            items: vec![main.clone(), by_id("extra.txt".to_owned())],
            active: 0,
        };
        let right = StoredNode::Leaf {
            items: vec![
                main,
                StoredItem {
                    checkout_id: None,
                    root: Some(env.project()),
                    link_checkout: None,
                    path: format!("src/{folder}/other.txt").into(),
                },
            ],
            active: 1,
        };
        StoredState {
            layout: Some(StoredLayout {
                root: StoredNode::Split {
                    axis: StoredAxis::Horizontal,
                    children: vec![(left, 0.4).into(), (right, 0.6).into()],
                },
                active: 1,
            }),
            thread_width: Some(420.),
        }
    };
    env.tokio
        .block_on(runtime.set_file_pane_state(thread, Some(saved("nested").encode().unwrap())))
        .unwrap();

    let (window, cx) = open_tree(&env, cx);
    select(&window, cx, "src/nested");
    assert!(labels(&window, cx).contains(&"src/nested".to_owned()));
    press(cx, "f2");
    cx.simulate_input("nested/subfolder");
    press(cx, "enter");
    assert_eq!(
        error(&window, cx).as_deref(),
        Some("Enter a filename, not a path.")
    );
    cx.simulate_keystrokes("cmd-a backspace");
    cx.simulate_input("app");
    press(cx, "enter");
    until(cx, |cx| editing(&window, cx).is_none());
    assert!(env.project().join("src/app/main.txt").is_file());

    let kept = env
        .tokio
        .block_on(runtime.file_pane_state(thread))
        .unwrap()
        .unwrap();
    assert_eq!(StoredState::decode(&kept), Some(saved("app")));

    open_thread(&window, thread, cx);
    until(cx, |cx| {
        active_path(&window, cx).as_deref() == Some(Path::new("src/app/other.txt"))
    });
    assert_eq!(tabs(&window, cx).len(), 2);
    assert_eq!(
        pane(&window, cx)
            .unwrap()
            .read_with(cx, |pane, _| pane.leaves().len()),
        2
    );
}
