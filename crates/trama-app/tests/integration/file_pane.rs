//! The file pane (#200), in the GPUI test context: a file opened from the tree, the palette or a
//! link of the transcript opens in a tab, and an open file activates its tab; the tabs
//! close as the reference's menu and ⌘W; a file that is binary or gone shows the reference's
//! message; the tools of the bar (outline, search, Markdown preview, display options)
//! and the image viewer work.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use gpui::{
    Entity, Focusable as _, Modifiers, MouseButton, TestAppContext, VisualTestContext, point, px,
};
use trama_app::file_pane::{FilePane, tab_context_menu};
use trama_app::file_tab::{
    FILE_IS_BINARY, FILE_TOO_LARGE, FILE_UNAVAILABLE, FileTab, IMAGE_UNDECODABLE,
    NO_ATTACHED_WORKTREE, display_options_menu,
};
use trama_app::{
    CloseAllTabs, CloseTabsToTheLeft, CloseTabsToTheRight, ThreadView, ToggleProjectPanel,
    TramaWindow,
};
use trama_runtime::Prompt;
use ui::ContextMenu;

use crate::common::{Env, answer, bounds, character, document, open_thread, shows, until};

pub fn modifier(key: &str) -> String {
    if cfg!(target_os = "macos") {
        format!("cmd-{key}")
    } else {
        format!("ctrl-{key}")
    }
}

pub fn click(cx: &mut VisualTestContext, selector: &str) {
    let at = bounds(cx, selector.to_owned()).center();
    cx.simulate_click(at, Modifiers::none());
}

pub fn write(root: &Path, path: &str, text: &str) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

pub fn pane(window: &Entity<TramaWindow>, cx: &VisualTestContext) -> Option<Entity<FilePane>> {
    window.read_with(cx, |window, _| window.file_pane().cloned())
}

/// The paths of the tabs, in order.
pub fn tabs(window: &Entity<TramaWindow>, cx: &VisualTestContext) -> Vec<PathBuf> {
    pane(window, cx).map_or_else(Vec::new, |pane| {
        pane.read_with(cx, |pane, cx| {
            pane.files(cx).into_iter().map(|file| file.path).collect()
        })
    })
}

pub fn active(window: &Entity<TramaWindow>, cx: &VisualTestContext) -> Option<Entity<FileTab>> {
    pane(window, cx).and_then(|pane| pane.read_with(cx, |pane, _| pane.active_tab().cloned()))
}

pub fn active_path(window: &Entity<TramaWindow>, cx: &VisualTestContext) -> Option<PathBuf> {
    active(window, cx).map(|tab| tab.read_with(cx, |tab, _| tab.file().path.clone()))
}

fn tab_text(window: &Entity<TramaWindow>, cx: &VisualTestContext) -> Option<String> {
    active(window, cx).and_then(|tab| tab.read_with(cx, FileTab::text))
}

pub fn tab_message(window: &Entity<TramaWindow>, cx: &VisualTestContext) -> Option<String> {
    active(window, cx)
        .and_then(|tab| tab.read_with(cx, |tab, cx| tab.message(cx).map(str::to_owned)))
}

fn caret_row(window: &Entity<TramaWindow>, cx: &VisualTestContext) -> Option<u32> {
    active(window, cx).and_then(|tab| tab.read_with(cx, FileTab::caret_row))
}

fn tree_selection(window: &Entity<TramaWindow>, cx: &VisualTestContext) -> Option<PathBuf> {
    window.read_with(cx, |window, cx| {
        window
            .project_panel()
            .read(cx)
            .selected()
            .map(Path::to_path_buf)
    })
}

/// Opens the thread and its Project panel, with the tree read.
pub fn open_tree<'a>(
    env: &Env,
    cx: &'a mut TestAppContext,
) -> (Entity<TramaWindow>, &'a mut VisualTestContext) {
    env.server.reply(answer("Done."));
    let thread = env.answered("Look at the files");
    let (window, cx) = env.open(cx);
    open_thread(&window, thread, cx);
    cx.dispatch_action(ToggleProjectPanel);
    until(cx, |cx| {
        window.read_with(cx, |window, cx| {
            window.project_panel().read(cx).rows().len() > 1
        })
    });
    (window, cx)
}

/// Clicks the file in the tree and waits for its tab to be read.
pub fn open_in_tree(window: &Entity<TramaWindow>, cx: &mut VisualTestContext, path: &str) {
    click(cx, &format!("project-entry-{path}"));
    until(cx, |cx| {
        active_path(window, cx).as_deref() == Some(Path::new(path))
            && tab_message(window, cx).as_deref() != Some(trama_app::file_tab::OPENING_FILE)
    });
}

#[gpui::test]
fn a_file_clicked_in_the_tree_opens_in_a_tab(cx: &mut TestAppContext) {
    let env = Env::new();
    write(&env.project(), "notes.txt", "first\nsecond\n");
    let (window, cx) = open_tree(&env, cx);
    assert!(!shows(cx, "file-pane".to_owned()), "no pane without a file");

    open_in_tree(&window, cx, "notes.txt");

    assert!(cx.opened_url().is_none(), "not in the system's app");
    assert!(shows(cx, "file-pane".to_owned()));
    assert!(shows(cx, "file-tab-notes.txt-active".to_owned()));
    assert_eq!(tab_text(&window, cx).as_deref(), Some("first\nsecond\n"));
    assert_eq!(
        tree_selection(&window, cx),
        Some(PathBuf::from("notes.txt"))
    );
    let editor = active(&window, cx)
        .unwrap()
        .read_with(cx, |tab, _| tab.editor().cloned())
        .unwrap();
    // The editor of #202 edits the file.
    assert!(!editor.read_with(cx, editor::Editor::read_only));
    // The tab sits between the thread and the drawer.
    let thread = bounds(cx, "thread-column".to_owned());
    let file = bounds(cx, "file-pane".to_owned());
    let drawer = bounds(cx, "right-drawer".to_owned());
    assert!(thread.right() <= file.left() && file.right() <= drawer.left());
}

#[gpui::test]
fn opening_an_open_file_activates_its_tab(cx: &mut TestAppContext) {
    let env = Env::new();
    write(&env.project(), "a.txt", "a\n");
    write(&env.project(), "b.txt", "b\n");
    let (window, cx) = open_tree(&env, cx);
    open_in_tree(&window, cx, "a.txt");
    open_in_tree(&window, cx, "b.txt");
    assert_eq!(tabs(&window, cx), [PathBuf::from("a.txt"), "b.txt".into()]);

    open_in_tree(&window, cx, "a.txt");

    assert_eq!(tabs(&window, cx), [PathBuf::from("a.txt"), "b.txt".into()]);
    assert!(shows(cx, "file-tab-a.txt-active".to_owned()));
}

#[gpui::test]
fn switching_tabs_keeps_the_tree_selection(cx: &mut TestAppContext) {
    let env = Env::new();
    write(&env.project(), "a.txt", "a\n");
    write(&env.project(), "b.txt", "b\n");
    let (window, cx) = open_tree(&env, cx);
    open_in_tree(&window, cx, "a.txt");
    open_in_tree(&window, cx, "b.txt");
    assert_eq!(tree_selection(&window, cx), Some(PathBuf::from("b.txt")));

    click(cx, "file-tab-a.txt");
    until(cx, |cx| {
        active_path(&window, cx) == Some(PathBuf::from("a.txt"))
    });

    assert_eq!(
        tree_selection(&window, cx),
        Some(PathBuf::from("b.txt")),
        "only opening a file moves the selection (L153)"
    );
}

#[gpui::test]
fn the_tabs_close_as_the_reference_menu(cx: &mut TestAppContext) {
    let env = Env::new();
    for name in ["a.txt", "b.txt", "c.txt", "d.txt", "e.txt"] {
        write(&env.project(), name, "text\n");
    }
    let (window, cx) = open_tree(&env, cx);
    for name in ["a.txt", "b.txt", "c.txt", "d.txt", "e.txt"] {
        open_in_tree(&window, cx, name);
    }
    let names = |cx: &VisualTestContext| {
        tabs(&window, cx)
            .iter()
            .map(|path| path.display().to_string())
            .collect::<Vec<_>>()
    };

    click(cx, "file-tab-d.txt");
    cx.dispatch_action(CloseTabsToTheRight);
    until(cx, |cx| names(cx) == ["a.txt", "b.txt", "c.txt", "d.txt"]);
    click(cx, "file-tab-b.txt");
    cx.dispatch_action(CloseTabsToTheLeft);
    until(cx, |cx| names(cx) == ["b.txt", "c.txt", "d.txt"]);
    assert_eq!(active_path(&window, cx), Some(PathBuf::from("b.txt")));

    // ⌘W closes the active tab; the one to its right takes its place.
    cx.simulate_keystrokes(&modifier("w"));
    until(cx, |cx| names(cx) == ["c.txt", "d.txt"]);
    assert_eq!(active_path(&window, cx), Some(PathBuf::from("c.txt")));

    // "Close Others" (⌥⌘T).
    cx.simulate_keystrokes(&if cfg!(target_os = "macos") {
        "alt-cmd-t".to_owned()
    } else {
        "alt-ctrl-t".to_owned()
    });
    until(cx, |cx| names(cx) == ["c.txt"]);

    // The × of a tab shows on hover and closes it.
    open_in_tree(&window, cx, "a.txt");
    let tab = bounds(cx, "file-tab-c.txt".to_owned());
    cx.simulate_mouse_move(tab.center(), None, Modifiers::none());
    click(cx, "close-tab-c.txt");
    until(cx, |cx| names(cx) == ["a.txt"]);

    cx.dispatch_action(CloseAllTabs);
    until(cx, |cx| names(cx).is_empty());
    assert!(!shows(cx, "file-pane".to_owned()), "the empty pane hides");
}

#[gpui::test]
fn command_w_closes_the_tab_in_the_pane_and_archives_the_thread_outside_it(
    cx: &mut TestAppContext,
) {
    let env = Env::new();
    write(&env.project(), "a.txt", "a\n");
    let (window, cx) = open_tree(&env, cx);
    open_in_tree(&window, cx, "a.txt");

    cx.simulate_keystrokes(&modifier("w"));
    until(cx, |cx| tabs(&window, cx).is_empty());
    assert!(
        window.read_with(cx, |window, _| window.thread_view().is_some()),
        "closing the tab keeps the thread"
    );
    let view = window.read_with(cx, |window, _| window.thread_view().cloned().unwrap());
    assert!(cx.update(|window, cx| { view.read(cx).editor().focus_handle(cx).is_focused(window) }));

    cx.simulate_keystrokes(&modifier("w"));
    until(cx, |cx| {
        window.read_with(cx, |window, _| window.thread_view().is_none())
    });
}

#[gpui::test]
fn an_empty_file_opens_an_empty_editor_and_a_binary_or_removed_one_shows_its_state(
    cx: &mut TestAppContext,
) {
    let env = Env::new();
    write(&env.project(), "empty.txt", "");
    fs::write(env.project().join("blob.bin"), [0_u8, 159, 146, 150]).unwrap();
    write(&env.project(), "gone.txt", "soon gone\n");
    let (window, cx) = open_tree(&env, cx);

    // The reference's "Empty file" names a side of a historical diff: an empty file opens in an
    // empty editor, where the person can write (#202).
    open_in_tree(&window, cx, "empty.txt");
    assert_eq!(tab_message(&window, cx), None);
    assert_eq!(tab_text(&window, cx).as_deref(), Some(""));
    cx.simulate_input("first words");
    until(cx, |_| {
        fs::read_to_string(env.project().join("empty.txt")).unwrap() == "first words"
    });

    open_in_tree(&window, cx, "blob.bin");
    assert_eq!(tab_message(&window, cx).as_deref(), Some(FILE_IS_BINARY));

    // The tree still lists the file when the disk loses it.
    fs::remove_file(env.project().join("gone.txt")).unwrap();
    open_in_tree(&window, cx, "gone.txt");
    assert_eq!(tab_message(&window, cx).as_deref(), Some(FILE_UNAVAILABLE));

    // The pane still works: another file opens next to them.
    write(&env.project(), "fine.txt", "fine\n");
    until(cx, |cx| {
        cx.executor()
            .advance_clock(trama_app::project_panel::REFRESH_INTERVAL);
        shows(cx, "project-entry-fine.txt".to_owned())
    });
    open_in_tree(&window, cx, "fine.txt");
    assert_eq!(tab_text(&window, cx).as_deref(), Some("fine\n"));
    assert_eq!(tabs(&window, cx).len(), 4);
}

#[gpui::test]
fn oversized_text_and_binary_files_leave_the_pane_usable(cx: &mut TestAppContext) {
    let env = Env::new();
    write(&env.project(), "large.txt", &"line\n".repeat(600_000));
    fs::write(env.project().join("large.bin"), [0]).unwrap();
    fs::OpenOptions::new()
        .write(true)
        .open(env.project().join("large.bin"))
        .unwrap()
        .set_len(1024 * 1024 * 1024)
        .unwrap();
    write(&env.project(), "small.txt", "still here\n");
    let (window, cx) = open_tree(&env, cx);

    open_in_tree(&window, cx, "large.bin");
    assert_eq!(tab_message(&window, cx).as_deref(), Some(FILE_IS_BINARY));
    open_in_tree(&window, cx, "large.txt");
    assert_eq!(tab_message(&window, cx).as_deref(), Some(FILE_TOO_LARGE));
    assert!(shows(cx, format!("file-tab-state-{FILE_TOO_LARGE}")));
    open_in_tree(&window, cx, "small.txt");
    assert_eq!(tab_text(&window, cx).as_deref(), Some("still here\n"));
}

#[gpui::test]
fn the_size_limits_follow_the_settings_and_a_large_file_opens_in_the_system(
    cx: &mut TestAppContext,
) {
    let env = Env::new();
    write(&env.project(), "notes.txt", "twelve bytes");
    image::RgbImage::new(64, 64)
        .save(env.project().join("pixel.png"))
        .unwrap();
    fs::write(
        env.settings_file(),
        r#"{"file_pane": {"max_text_size": 11, "max_image_size": 16}}"#,
    )
    .unwrap();
    let (window, cx) = open_tree(&env, cx);

    open_in_tree(&window, cx, "notes.txt");
    assert_eq!(tab_message(&window, cx).as_deref(), Some(FILE_TOO_LARGE));
    assert!(cx.opened_url().is_none());
    click(cx, "open-in-default-app");
    until(cx, |cx| cx.opened_url().is_some());
    let opened = url::Url::parse(&cx.opened_url().unwrap()).unwrap();
    assert_eq!(
        opened.to_file_path().unwrap().canonicalize().unwrap(),
        env.project().join("notes.txt").canonicalize().unwrap()
    );
    open_in_tree(&window, cx, "pixel.png");
    assert_eq!(tab_message(&window, cx).as_deref(), Some(FILE_TOO_LARGE));

    // The limits apply to the next file opened.
    fs::write(
        env.settings_file(),
        r#"{"file_pane": {"max_text_size": 12}}"#,
    )
    .unwrap();
    cx.dispatch_action(CloseAllTabs);
    until(cx, |cx| tabs(&window, cx).is_empty());
    open_in_tree(&window, cx, "notes.txt");
    assert_eq!(tab_text(&window, cx).as_deref(), Some("twelve bytes"));
    open_in_tree(&window, cx, "pixel.png");
    assert!(
        active(&window, cx)
            .unwrap()
            .read_with(cx, |tab, _| tab.is_image())
    );
}

/// Opens the thread, whose answer has the links, and waits for its checkout.
fn open_links<'a>(
    env: &Env,
    text: &str,
    cx: &'a mut TestAppContext,
) -> (
    Entity<TramaWindow>,
    Entity<ThreadView>,
    &'a mut VisualTestContext,
) {
    env.server.reply(answer(text));
    let thread = env.answered("Where is it?");
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);
    until(cx, |cx| {
        view.read_with(cx, |view, cx| view.store().read(cx).place().is_some())
    });
    (window, view, cx)
}

/// ⌘-clicks the link whose label starts with the text.
fn command_click(view: &Entity<ThreadView>, label: &str, cx: &mut VisualTestContext) {
    let start = document(view, cx).find(label).unwrap() + 2;
    let at = character(view, start, cx);
    let at = at.origin + point(px(2.), at.size.height / 2.);
    let secondary = cx.update(|_, cx| Modifiers::secondary_key(cx));
    cx.simulate_click(at, secondary);
}

#[gpui::test]
fn a_worktree_link_opens_the_file_at_its_line(cx: &mut TestAppContext) {
    let env = Env::new();
    let text = (1..=80).fold(String::new(), |mut text, line| {
        writeln!(text, "line {line}").unwrap();
        text
    });
    write(&env.project(), "src/long file.txt", &text);
    let checkout = env.workspace_checkout();
    let (window, view, cx) = open_links(
        &env,
        &format!(
            "See [elsewhere](worktree://other-checkout/src/long%20file.txt).\n\n\
             See [the line](worktree://{checkout}/src/long%20file.txt#L42)."
        ),
        cx,
    );

    command_click(&view, "[elsewhere]", cx);
    until(cx, |cx| {
        tab_message(&window, cx).as_deref() == Some(NO_ATTACHED_WORKTREE)
    });
    command_click(&view, "[the line]", cx);
    until(cx, |cx| tab_text(&window, cx).is_some());
    assert!(cx.opened_url().is_none());
    assert_eq!(
        active_path(&window, cx),
        Some(PathBuf::from("src/long file.txt"))
    );
    until(cx, |cx| caret_row(&window, cx) == Some(41));
    // The tab already open goes back to the row.
    let tab = active(&window, cx).unwrap();
    tab.update_in(cx, |tab, window, cx| tab.go_to_row(0, window, cx));
    command_click(&view, "[the line]", cx);
    until(cx, |cx| caret_row(&window, cx) == Some(41));
    assert_eq!(tabs(&window, cx).len(), 2);

    let unavailable =
        |cx: &VisualTestContext| tab_message(&window, cx).as_deref() == Some(NO_ATTACHED_WORKTREE);
    command_click(&view, "[elsewhere]", cx);
    until(cx, |cx| unavailable(cx));
    command_click(&view, "[the line]", cx);
    until(cx, |cx| !unavailable(cx));
    command_click(&view, "[elsewhere]", cx);
    until(cx, |cx| unavailable(cx));
    assert_eq!(tabs(&window, cx).len(), 2);
}

#[gpui::test]
fn worktree_links_open_the_virtual_workspace_member_at_its_line(cx: &mut TestAppContext) {
    let env = Env::new();
    let member = env.project();
    write(&member, "src/server.txt", "first\nsecond\nthird\n");
    let thread = env.tokio.block_on(async {
        let runtime = env.runtime();
        let workspace = runtime
            .create_virtual_workspace("Services", &[(String::from("api"), member)])
            .await
            .unwrap();
        let checkout = workspace.opened.checkout.id;
        env.server.reply(answer(&format!(
            "[by alias](worktree://{checkout}/api/src/server.txt#L2)"
        )));
        runtime
            .start_thread(checkout, Prompt::text("Where is it?"))
            .await
            .unwrap()
    });
    let thread_id = thread.thread();
    env.finish(thread);
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread_id, cx);
    until(cx, |cx| {
        view.read_with(cx, |view, cx| view.store().read(cx).place().is_some())
    });

    command_click(&view, "[by alias]", cx);
    until(cx, |cx| caret_row(&window, cx) == Some(1));
    assert_eq!(
        tab_text(&window, cx).as_deref(),
        Some("first\nsecond\nthird\n")
    );
}

#[cfg(unix)]
#[gpui::test]
fn a_link_to_a_named_pipe_finishes_without_a_writer(cx: &mut TestAppContext) {
    let env = Env::new();
    assert!(
        std::process::Command::new("mkfifo")
            .arg(env.project().join("pipe"))
            .status()
            .unwrap()
            .success()
    );
    let (window, view, cx) = open_links(&env, "See [the pipe](pipe).", cx);
    command_click(&view, "[the pipe]", cx);
    until(cx, |cx| {
        tab_message(&window, cx).as_deref() == Some(FILE_UNAVAILABLE)
    });
}

#[gpui::test]
fn a_relative_link_to_a_file_that_is_gone_says_so_in_its_tab(cx: &mut TestAppContext) {
    let env = Env::new();
    let (window, view, cx) = open_links(&env, "See [the notes](docs/missing.md).", cx);

    command_click(&view, "[the notes]", cx);

    until(cx, |cx| {
        tab_message(&window, cx).as_deref() == Some(FILE_UNAVAILABLE)
    });
    assert_eq!(
        active_path(&window, cx),
        Some(PathBuf::from("docs/missing.md"))
    );
}

const RUST: &str = "fn alpha() {\n    let a = 1;\n}\n\nfn beta() {\n    let b = 2;\n}\n";

#[gpui::test]
fn code_is_colored_and_its_outline_goes_to_a_symbol(cx: &mut TestAppContext) {
    let env = Env::new();
    write(&env.project(), "main.rs", RUST);
    let (window, cx) = open_tree(&env, cx);
    open_in_tree(&window, cx, "main.rs");
    let tab = active(&window, cx).unwrap();
    assert_eq!(
        tab.read_with(cx, FileTab::language_name).as_deref(),
        Some("Rust")
    );
    until(cx, |cx| {
        tab.read_with(cx, |tab, cx| tab.outline_items(cx).len() == 2)
    });

    // ⌘⇧O again closes the picker.
    cx.simulate_keystrokes(&modifier("shift-o"));
    until(cx, |cx| shows(cx, "file-outline-picker".to_owned()));
    cx.simulate_keystrokes(&modifier("shift-o"));
    until(cx, |cx| !shows(cx, "file-outline-picker".to_owned()));
    cx.simulate_keystrokes(&modifier("shift-o"));
    until(cx, |cx| shows(cx, "file-outline-picker".to_owned()));
    let labels = tab.read_with(cx, |tab, cx| {
        tab.outline_picker().unwrap().read(cx).delegate().labels()
    });
    assert_eq!(labels, ["fn alpha", "fn beta"]);
    cx.simulate_input("beta");
    cx.simulate_keystrokes("enter");

    until(cx, |cx| caret_row(&window, cx) == Some(4));
    assert!(!shows(cx, "file-outline-picker".to_owned()));
    // The breadcrumb names the symbol at the caret.
    let breadcrumb = tab.read_with(cx, |tab, cx| tab.breadcrumb(cx).map(|item| item.text));
    assert_eq!(breadcrumb.as_deref(), Some("fn beta"));
    assert!(shows(cx, "toggle-file-outline".to_owned()));
    assert!(
        tab.read_with(cx, |tab, _| format!("{tab:?}"))
            .contains("main.rs")
    );
    let pane = pane(&window, cx).unwrap();
    assert!(
        pane.read_with(cx, |pane, _| format!("{pane:?}"))
            .contains("layout: Leaf(")
    );

    // The revision selector has only "Latest" until #205.
    click(cx, "file-revision-selector-trigger");
    cx.run_until_parked();
    assert_eq!(tabs(&window, cx).len(), 1);
}

#[gpui::test]
fn the_search_finds_and_moves_between_matches(cx: &mut TestAppContext) {
    let env = Env::new();
    write(&env.project(), "main.rs", RUST);
    let (window, cx) = open_tree(&env, cx);
    open_in_tree(&window, cx, "main.rs");
    let tab = active(&window, cx).unwrap();
    let matches = |cx: &VisualTestContext| {
        tab.read_with(cx, |tab, _| {
            tab.search_matches()
                .map(|(found, active)| (found.len(), active))
        })
    };

    // ⌘G does nothing before a search.
    cx.simulate_keystrokes(&modifier("g"));
    assert_eq!(matches(cx), None);
    cx.simulate_keystrokes(&modifier("f"));
    until(cx, |cx| shows(cx, "file-search-bar".to_owned()));
    cx.simulate_input("nothing here");
    until(cx, |cx| matches(cx) == Some((0, None)));
    cx.simulate_keystrokes(&modifier("g"));
    assert_eq!(matches(cx), Some((0, None)));
    cx.simulate_keystrokes(&modifier("a"));
    cx.simulate_input("LET");
    until(cx, |cx| matches(cx) == Some((2, Some(0))));
    assert_eq!(caret_row(&window, cx), Some(1));

    cx.simulate_keystrokes(&modifier("g"));
    until(cx, |cx| matches(cx) == Some((2, Some(1))));
    assert_eq!(caret_row(&window, cx), Some(5));
    cx.simulate_keystrokes(&modifier("shift-g"));
    until(cx, |cx| matches(cx) == Some((2, Some(0))));
    cx.simulate_keystrokes("enter");
    until(cx, |cx| matches(cx) == Some((2, Some(1))));

    cx.simulate_keystrokes("escape");
    until(cx, |cx| !shows(cx, "file-search-bar".to_owned()));

    // ⌘E searches for the selected text.
    cx.simulate_keystrokes(&modifier("f"));
    cx.simulate_input("fn beta");
    until(cx, |cx| matches(cx) == Some((1, Some(0))));
    cx.simulate_keystrokes("escape");
    cx.simulate_keystrokes(&modifier("e"));
    until(cx, |cx| {
        tab.read_with(cx, FileTab::query) == Some("fn beta".to_owned())
    });
}

#[gpui::test]
fn markdown_opens_rendered_and_toggles_to_its_source(cx: &mut TestAppContext) {
    let env = Env::new();
    write(
        &env.project(),
        "AGENTS.md",
        "# Agents\n\nSome **rules**.\n\n## Build\n",
    );
    let (window, cx) = open_tree(&env, cx);
    open_in_tree(&window, cx, "AGENTS.md");
    let tab = active(&window, cx).unwrap();

    assert!(shows(cx, "markdown-preview".to_owned()));
    assert!(!shows(cx, "file-editor".to_owned()));
    until(cx, |cx| {
        tab.read_with(cx, |tab, cx| !tab.outline_items(cx).is_empty())
    });

    click(cx, "toggle-markdown-preview");
    until(cx, |cx| shows(cx, "file-editor".to_owned()));
    assert!(!shows(cx, "markdown-preview".to_owned()));
    click(cx, "toggle-markdown-preview");
    until(cx, |cx| shows(cx, "markdown-preview".to_owned()));

    cx.simulate_keystrokes(&modifier("f"));
    cx.simulate_input("build");
    until(cx, |cx| shows(cx, "file-search-bar".to_owned()));
    assert!(shows(cx, "file-editor".to_owned()));
    click(cx, "toggle-markdown-preview");
    until(cx, |cx| shows(cx, "markdown-preview".to_owned()));
    assert!(!shows(cx, "file-search-bar".to_owned()));

    // A code file has no Markdown button.
    write(&env.project(), "main.rs", RUST);
    until(cx, |cx| {
        cx.executor()
            .advance_clock(trama_app::project_panel::REFRESH_INTERVAL);
        shows(cx, "project-entry-main.rs".to_owned())
    });
    open_in_tree(&window, cx, "main.rs");
    assert!(!shows(cx, "toggle-markdown-preview".to_owned()));
    assert!(shows(cx, "toggle-file-search".to_owned()));
}

#[gpui::test]
fn line_numbers_and_soft_wrap_follow_the_settings_and_the_menu(cx: &mut TestAppContext) {
    let env = Env::new();
    write(&env.project(), "a.txt", "a\n");
    write(&env.project(), "b.txt", "b\n");
    let (window, cx) = open_tree(&env, cx);
    let options = |window: &Entity<TramaWindow>, cx: &VisualTestContext| {
        let tab = active(window, cx).unwrap();
        tab.read_with(cx, |tab, _| {
            let options = tab.options();
            (options.line_numbers, options.soft_wrap)
        })
    };
    open_in_tree(&window, cx, "a.txt");
    assert_eq!(options(&window, cx), (true, false), "the defaults");

    cx.simulate_keystrokes(&modifier(";"));
    cx.simulate_keystrokes("alt-z");
    until(cx, |cx| options(&window, cx) == (false, true));

    fs::write(
        env.settings_file(),
        r#"{"file_pane": {"line_numbers": false, "soft_wrap": true}}"#,
    )
    .unwrap();
    open_in_tree(&window, cx, "b.txt");
    assert_eq!(options(&window, cx), (false, true), "the settings");
    // "…": the first entry shows the line numbers, the second turns the soft wrap off.
    click(cx, "file-actions-menu");
    cx.run_until_parked();
    let options_menu = |window: &Entity<TramaWindow>, cx: &mut VisualTestContext| {
        let tab = active(window, cx).unwrap();
        let options = tab.read_with(cx, |tab, _| tab.options());
        let tab = tab.downgrade();
        cx.update(|window, cx| display_options_menu(tab, options, window, cx))
    };
    let menu = options_menu(&window, cx);
    choose(&menu, 0, cx);
    until(cx, |cx| options(&window, cx) == (true, true));
    let menu = options_menu(&window, cx);
    choose(&menu, 1, cx);
    until(cx, |cx| options(&window, cx) == (true, false));
    let menu = options_menu(&window, cx);
    choose(&menu, 1, cx);
    until(cx, |cx| options(&window, cx) == (true, true));
    let menu = options_menu(&window, cx);
    choose(&menu, 0, cx);
    until(cx, |cx| options(&window, cx) == (false, true));
}

/// Chooses the entry of the menu, counted among the enabled ones from the first.
pub fn choose(menu: &Entity<ContextMenu>, entry: usize, cx: &mut VisualTestContext) {
    cx.update(|window, cx| {
        menu.update(cx, |menu, cx| {
            menu.select_first(&menu::SelectFirst, window, cx);
            for _ in 0..entry {
                menu.select_next(&menu::SelectNext, window, cx);
            }
            menu.confirm(&menu::Confirm, window, cx);
        });
    });
    cx.run_until_parked();
}

/// The menu of the tab at the index, as a right click opens it.
fn tab_menu(
    window: &Entity<TramaWindow>,
    index: usize,
    cx: &mut VisualTestContext,
) -> Entity<ContextMenu> {
    let pane = pane(window, cx).unwrap();
    let leaf = pane.read_with(cx, |pane, _| pane.active_leaf());
    let pane = pane.downgrade();
    cx.update(|window, cx| tab_context_menu(pane, leaf, index, window, cx))
}

/// The tab menu's "Close", after the four splits.
const CLOSE_ENTRY: usize = 4;

#[gpui::test]
fn the_tab_menu_acts_on_the_tab_clicked(cx: &mut TestAppContext) {
    let env = Env::new();
    for name in ["a.txt", "b.txt", "c.txt", "d.txt"] {
        write(&env.project(), name, "text\n");
    }
    let (window, cx) = open_tree(&env, cx);
    for name in ["a.txt", "b.txt", "c.txt", "d.txt"] {
        open_in_tree(&window, cx, name);
    }
    let names = |cx: &VisualTestContext| {
        tabs(&window, cx)
            .iter()
            .map(|path| path.display().to_string())
            .collect::<Vec<_>>()
    };
    // After Split Left, Right, Up and Down: Close, Close Others, Close Left, Close Right and Close
    // All. Each acts on the tab of the menu, not on the active one.
    let menu = tab_menu(&window, 1, cx);
    choose(&menu, CLOSE_ENTRY, cx);
    until(cx, |cx| names(cx) == ["a.txt", "c.txt", "d.txt"]);
    assert_eq!(active_path(&window, cx), Some(PathBuf::from("d.txt")));

    let menu = tab_menu(&window, 1, cx);
    choose(&menu, CLOSE_ENTRY + 2, cx);
    until(cx, |cx| names(cx) == ["c.txt", "d.txt"]);
    let menu = tab_menu(&window, 0, cx);
    choose(&menu, CLOSE_ENTRY + 3, cx);
    until(cx, |cx| names(cx) == ["c.txt"]);
    open_in_tree(&window, cx, "a.txt");
    open_in_tree(&window, cx, "b.txt");
    let menu = tab_menu(&window, 1, cx);
    choose(&menu, CLOSE_ENTRY + 1, cx);
    until(cx, |cx| names(cx) == ["a.txt"]);
    let menu = tab_menu(&window, 0, cx);
    choose(&menu, CLOSE_ENTRY + 4, cx);
    until(cx, |cx| names(cx).is_empty());
    // A right click opens the menu on a tab.
    open_in_tree(&window, cx, "a.txt");
    let at = bounds(cx, "file-tab-a.txt".to_owned()).center();
    cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
    cx.simulate_mouse_up(at, MouseButton::Right, Modifiers::none());
    cx.run_until_parked();
    let menu = tab_menu(&window, 0, cx);
    choose(&menu, CLOSE_ENTRY + 4, cx);
    until(cx, |cx| names(cx).is_empty());
    assert!(!shows(cx, "file-pane".to_owned()));
}

#[gpui::test]
fn an_image_opens_in_the_viewer_with_zoom(cx: &mut TestAppContext) {
    let env = Env::new();
    fs::write(env.project().join("pixel.tga"), b"not an image").unwrap();
    let (window, cx) = open_tree(&env, cx);
    open_in_tree(&window, cx, "pixel.tga");
    assert_eq!(tab_message(&window, cx).as_deref(), Some(IMAGE_UNDECODABLE));

    cx.simulate_keystrokes(&modifier("w"));
    until(cx, |cx| tabs(&window, cx).is_empty());
    image::RgbImage::new(4, 4)
        .save(env.project().join("pixel.tga"))
        .unwrap();
    open_in_tree(&window, cx, "pixel.tga");
    let tab = active(&window, cx).unwrap();
    assert!(tab.read_with(cx, |tab, _| tab.is_image()));
    assert!(shows(cx, "image-viewer".to_owned()));
    assert!(!shows(cx, "image-fit".to_owned()));

    click(cx, "image-zoom-in");
    until(cx, |cx| {
        tab.read_with(cx, |tab, _| (tab.zoom() - 1.25).abs() < 0.001)
    });
    click(cx, "image-fit");
    until(cx, |cx| {
        tab.read_with(cx, |tab, _| (tab.zoom() - 1.0).abs() < 0.001)
    });
}

#[gpui::test]
fn go_to_file_opens_the_palette_on_the_files(cx: &mut TestAppContext) {
    let env = Env::new();
    write(&env.project(), "a.txt", "a\n");
    write(&env.project(), "b.txt", "b\n");
    let (window, cx) = open_tree(&env, cx);
    open_in_tree(&window, cx, "a.txt");

    click(cx, "toggle-file-finder");
    until(cx, |cx| shows(cx, "command-palette".to_owned()));
    cx.simulate_input("b.txt");
    until(cx, |cx| shows(cx, "command-palette-file-b.txt".to_owned()));
    cx.simulate_keystrokes("enter");

    until(cx, |cx| {
        active_path(&window, cx) == Some(PathBuf::from("b.txt"))
    });
    assert_eq!(tabs(&window, cx).len(), 2);
}
