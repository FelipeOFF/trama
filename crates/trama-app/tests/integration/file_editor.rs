//! The file editor (#202), in the GPUI test context: each edit goes to the disk without an
//! action of the person and the tab has no modified marker (L139); a change on the disk reloads
//! the editor, keeping the caret and the scroll, and joins the person's unsaved edit line by line,
//! with "Restore my edit" where both changed the same lines (L148); a file that is gone or cannot
//! be written shows the reference's state.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use gpui::{Entity, TestAppContext, VisualTestContext};
use trama_app::TramaWindow;
use trama_app::file_tab::{FILE_READ_FAILED, FileTab};

use crate::common::{Env, answer, shows, until};
use crate::file_pane::{active, open_in_tree, open_tree, tab_message, write};

fn disk(root: &Path, path: &str) -> String {
    fs::read_to_string(root.join(path)).unwrap_or_default()
}

fn text(window: &Entity<TramaWindow>, cx: &VisualTestContext) -> Option<String> {
    active(window, cx).and_then(|tab| tab.read_with(cx, FileTab::text))
}

#[gpui::test]
fn an_edit_reaches_the_disk_without_an_action_and_the_tab_has_no_marker(cx: &mut TestAppContext) {
    let env = Env::new();
    write(&env.project(), "notes.txt", "first\nsecond\n");
    let (window, cx) = open_tree(&env, cx);
    open_in_tree(&window, cx, "notes.txt");

    cx.simulate_input("typed ");

    until(cx, |_| {
        disk(&env.project(), "notes.txt") == "typed first\nsecond\n"
    });
    assert_eq!(text(&window, cx).as_deref(), Some("typed first\nsecond\n"));
    assert!(shows(cx, "file-tab-notes.txt-active".to_owned()));
}

fn caret_row(window: &Entity<TramaWindow>, cx: &VisualTestContext) -> Option<u32> {
    active(window, cx).and_then(|tab| tab.read_with(cx, FileTab::caret_row))
}

fn scroll_top(window: &Entity<TramaWindow>, cx: &mut VisualTestContext) -> f64 {
    let editor = active(window, cx)
        .unwrap()
        .read_with(cx, |tab, _| tab.editor().cloned())
        .unwrap();
    editor.update(cx, |editor, cx| editor.scroll_position(cx).y)
}

#[gpui::test]
fn a_change_on_the_disk_reloads_the_editor_keeping_the_caret_and_the_scroll(
    cx: &mut TestAppContext,
) {
    let env = Env::new();
    let lines = (0..300).fold(String::new(), |mut lines, line| {
        writeln!(lines, "line {line}").unwrap();
        lines
    });
    write(&env.project(), "long.txt", &lines);
    let (window, cx) = open_tree(&env, cx);
    open_in_tree(&window, cx, "long.txt");
    let tab = active(&window, cx).unwrap();
    cx.update(|window, cx| tab.update(cx, |tab, cx| tab.go_to_row(200, window, cx)));
    cx.run_until_parked();
    let (row, top) = (caret_row(&window, cx), scroll_top(&window, cx));
    assert_eq!(row, Some(200));
    assert!(top > 100.0, "the view scrolled to the caret");

    let changed = lines.replace("line 3\n", "line three\n");
    fs::write(env.project().join("long.txt"), &changed).unwrap();

    until(cx, |cx| {
        text(&window, cx).as_deref() == Some(changed.as_str())
    });
    assert_eq!(caret_row(&window, cx), row);
    assert!((scroll_top(&window, cx) - top).abs() < f64::EPSILON);
    assert_eq!(
        disk(&env.project(), "long.txt"),
        changed,
        "nothing written back"
    );
}

/// Opens the file with the caret at the start, changes it on the disk and types before the
/// editor sees the change, so the typed text is an edit not saved yet when the disk changed.
fn edit_while_the_disk_changes(
    env: &Env,
    window: &Entity<TramaWindow>,
    cx: &mut VisualTestContext,
    disk_text: &str,
    typed: &str,
) {
    open_in_tree(window, cx, "notes.txt");
    fs::write(env.project().join("notes.txt"), disk_text).unwrap();
    cx.simulate_input(typed);
}

#[gpui::test]
fn edits_on_different_lines_are_joined(cx: &mut TestAppContext) {
    let env = Env::new();
    write(&env.project(), "notes.txt", "one\ntwo\nthree\n");
    let (window, cx) = open_tree(&env, cx);

    edit_while_the_disk_changes(&env, &window, cx, "one\ntwo\nTHREE\n", "my ");

    let joined = "my one\ntwo\nTHREE\n";
    until(cx, |cx| {
        disk(&env.project(), "notes.txt") == joined && text(&window, cx).as_deref() == Some(joined)
    });
    assert!(!shows(cx, "file-overlap-notice".to_owned()));
}

#[gpui::test]
fn where_both_change_the_same_lines_the_disk_stays_and_restore_my_edit_brings_mine_back(
    cx: &mut TestAppContext,
) {
    let env = Env::new();
    write(&env.project(), "notes.txt", "one\ntwo\nthree\n");
    let (window, cx) = open_tree(&env, cx);

    edit_while_the_disk_changes(&env, &window, cx, "ONE\ntwo\nTHREE\n", "my ");

    let disk_version = "ONE\ntwo\nTHREE\n";
    until(cx, |cx| shows(cx, "file-overlap-notice".to_owned()));
    assert_eq!(text(&window, cx).as_deref(), Some(disk_version));
    assert_eq!(disk(&env.project(), "notes.txt"), disk_version);

    crate::file_pane::click(cx, "restore-my-edit");

    let restored = "my one\ntwo\nTHREE\n";
    until(cx, |cx| {
        disk(&env.project(), "notes.txt") == restored
            && text(&window, cx).as_deref() == Some(restored)
    });
    assert!(!shows(cx, "file-overlap-notice".to_owned()));
}

#[gpui::test]
fn a_deleted_file_keeps_its_last_contents_refuses_edits_and_takes_a_new_file_on_its_path(
    cx: &mut TestAppContext,
) {
    let env = Env::new();
    write(&env.project(), "notes.txt", "one\n");
    let (window, cx) = open_tree(&env, cx);
    open_in_tree(&window, cx, "notes.txt");

    fs::remove_file(env.project().join("notes.txt")).unwrap();

    let tab = active(&window, cx).unwrap();
    until(cx, |cx| tab.read_with(cx, FileTab::deleted));
    assert_eq!(
        tab_message(&window, cx),
        None,
        "no state in place of the file"
    );
    assert!(shows(cx, "file-editor".to_owned()));
    assert_eq!(text(&window, cx).as_deref(), Some("one\n"));
    // The tab's tooltip says why, as the reference's.
    let tab_at = crate::common::bounds(cx, "file-tab-notes.txt".to_owned()).center();
    cx.simulate_mouse_move(tab_at, None, gpui::Modifiers::none());
    until(cx, |cx| {
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(500));
        shows(cx, "file-tab-deleted-tooltip".to_owned())
    });

    cx.simulate_input("typed");

    until(cx, |cx| shows(cx, "file-edit-refused".to_owned()));
    assert_eq!(text(&window, cx).as_deref(), Some("one\n"));
    assert!(!env.project().join("notes.txt").exists(), "nothing written");
    crate::file_pane::click(cx, "dismiss-error");
    until(cx, |cx| !shows(cx, "file-edit-refused".to_owned()));
    cx.simulate_input("again");
    until(cx, |cx| shows(cx, "file-edit-refused".to_owned()));

    fs::write(env.project().join("notes.txt"), b"binary\0").unwrap();
    until(cx, |cx| {
        tab_message(&window, cx).as_deref() == Some(trama_app::file_tab::FILE_IS_BINARY)
    });
    assert!(!shows(cx, "file-edit-refused".to_owned()));

    write(&env.project(), "notes.txt", "back\n");

    until(cx, |cx| {
        text(&window, cx).as_deref() == Some("back\n") && !tab.read_with(cx, FileTab::deleted)
    });
    assert!(!shows(cx, "file-edit-refused".to_owned()));
}

#[gpui::test]
fn a_refused_edit_keeps_undo_and_redo_history(cx: &mut TestAppContext) {
    let env = Env::new();
    let root = env.project();
    let path = root.join("notes.txt");
    write(&root, "notes.txt", "one\n");
    let (window, cx) = open_tree(&env, cx);
    open_in_tree(&window, cx, "notes.txt");
    cx.simulate_input("saved ");
    until(cx, |_| disk(&root, "notes.txt") == "saved one\n");
    cx.simulate_keystrokes(&crate::file_pane::modifier("z"));
    until(cx, |_| disk(&root, "notes.txt") == "one\n");

    fs::remove_file(&path).unwrap();
    let tab = active(&window, cx).unwrap();
    until(cx, |cx| tab.read_with(cx, FileTab::deleted));
    cx.simulate_input("refused ");
    assert!(tab.read_with(cx, FileTab::edit_refused));

    fs::write(&path, "one\n").unwrap();
    until(cx, |cx| !tab.read_with(cx, FileTab::deleted));
    cx.simulate_keystrokes(&crate::file_pane::modifier("shift-z"));
    assert_eq!(text(&window, cx).as_deref(), Some("saved one\n"));
    until(cx, |_| disk(&root, "notes.txt") == "saved one\n");
    cx.simulate_keystrokes(&crate::file_pane::modifier("z"));
    assert_eq!(text(&window, cx).as_deref(), Some("one\n"));
    until(cx, |_| disk(&root, "notes.txt") == "one\n");
}

#[gpui::test]
fn a_file_the_person_cannot_write_opens_read_only(cx: &mut TestAppContext) {
    use std::os::unix::fs::PermissionsExt as _;
    let env = Env::new();
    write(&env.project(), "locked.txt", "fixed\n");
    let path = env.project().join("locked.txt");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o444)).unwrap();
    let (window, cx) = open_tree(&env, cx);
    open_in_tree(&window, cx, "locked.txt");

    assert!(shows(cx, "file-read-only".to_owned()));
    cx.simulate_input("typed");
    cx.run_until_parked();

    assert_eq!(text(&window, cx).as_deref(), Some("fixed\n"));
    assert_eq!(disk(&env.project(), "locked.txt"), "fixed\n");
}

#[gpui::test]
fn losing_read_access_keeps_the_tab_out_of_the_deleted_state(cx: &mut TestAppContext) {
    use std::os::unix::fs::PermissionsExt as _;

    let env = Env::new();
    let root = env.project();
    let path = root.join("notes.txt");
    write(&root, "notes.txt", "one\n");
    let (window, cx) = open_tree(&env, cx);
    open_in_tree(&window, cx, "notes.txt");
    let tab = active(&window, cx).unwrap();
    let permissions = fs::metadata(&path).unwrap().permissions();

    fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).unwrap();
    until(cx, |cx| {
        tab.read_with(cx, FileTab::deleted) || tab_message(&window, cx).is_some()
    });
    assert!(!tab.read_with(cx, FileTab::deleted));
    assert_eq!(tab_message(&window, cx).as_deref(), Some(FILE_READ_FAILED));

    fs::set_permissions(&path, permissions).unwrap();
    until(cx, |cx| tab_message(&window, cx).is_none());
    assert_eq!(text(&window, cx).as_deref(), Some("one\n"));
}

#[gpui::test]
fn the_persons_save_reaches_the_agent_in_the_next_turns_external_edits(cx: &mut TestAppContext) {
    let env = Env::new();
    write(&env.project(), "notes.txt", "first\n");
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
    open_in_tree(&window, cx, "notes.txt");
    cx.simulate_input("edited ");
    until(cx, |_| {
        disk(&env.project(), "notes.txt") == "edited first\n"
    });

    env.server.reply(answer("Seen."));
    env.prompt(thread, "What changed?");

    let told = env.server.requests().iter().any(|request| {
        let body = request.json().to_string();
        request.path.starts_with("/v1/messages")
            && body.contains("<external-edits>")
            && body.contains("notes.txt")
    });
    assert!(told, "the next turn's request has the external edit");
}

#[gpui::test]
fn the_copies_of_a_file_in_two_splits_share_its_text(cx: &mut TestAppContext) {
    let env = Env::new();
    write(&env.project(), "notes.txt", "shared\n");
    let (window, cx) = open_tree(&env, cx);
    open_in_tree(&window, cx, "notes.txt");
    cx.dispatch_action(trama_app::SplitPaneRight);
    let pane = crate::file_pane::pane(&window, cx).unwrap();
    let leaves = pane.read_with(cx, |pane, _| pane.leaves());
    assert_eq!(leaves.len(), 2);
    until(cx, |cx| {
        pane.read_with(cx, |pane, cx| {
            pane.leaf_active_tab(leaves[1])
                .is_some_and(|tab| tab.read(cx).text(cx).is_some())
        })
    });

    cx.simulate_input("one text, ");

    let texts = |cx: &VisualTestContext| {
        pane.read_with(cx, |pane, cx| {
            leaves
                .iter()
                .map(|leaf| pane.leaf_active_tab(*leaf).unwrap().read(cx).text(cx))
                .collect::<Vec<_>>()
        })
    };
    until(cx, |_| {
        disk(&env.project(), "notes.txt") == "one text, shared\n"
    });
    assert_eq!(
        texts(cx),
        [
            Some("one text, shared\n".to_owned()),
            Some("one text, shared\n".to_owned())
        ]
    );
}

#[gpui::test]
fn markdown_stays_rendered_while_editing_and_tab_indents_a_list_item(cx: &mut TestAppContext) {
    let env = Env::new();
    write(&env.project(), "PLAN.md", "# Plan\n\n- one\n- two\n");
    let (window, cx) = open_tree(&env, cx);
    open_in_tree(&window, cx, "PLAN.md");
    assert!(shows(cx, "markdown-preview".to_owned()));
    // The line under the caret shows its markers, as in the composer.
    assert!(!shows(cx, "heading".to_owned()));

    // The caret goes to "- two" and the item moves in and back out.
    cx.simulate_keystrokes("down down down");
    assert!(shows(cx, "heading".to_owned()), "the title renders");
    cx.simulate_keystrokes("tab");
    until(cx, |_| {
        disk(&env.project(), "PLAN.md") == "# Plan\n\n- one\n  - two\n"
    });
    assert!(shows(cx, "markdown-preview".to_owned()), "still rendered");
    cx.simulate_keystrokes("shift-tab");
    until(cx, |_| {
        disk(&env.project(), "PLAN.md") == "# Plan\n\n- one\n- two\n"
    });

    // Typing on a line keeps the others rendered.
    cx.simulate_input("x");
    until(cx, |_| {
        disk(&env.project(), "PLAN.md") == "# Plan\n\n- one\nx- two\n"
    });
    assert!(shows(cx, "heading".to_owned()));
}

#[gpui::test]
fn dismissing_the_overlap_notice_keeps_the_disks_lines(cx: &mut TestAppContext) {
    let env = Env::new();
    write(&env.project(), "notes.txt", "one\ntwo\n");
    let (window, cx) = open_tree(&env, cx);

    edit_while_the_disk_changes(&env, &window, cx, "ONE\ntwo\n", "my ");
    until(cx, |cx| shows(cx, "file-overlap-notice".to_owned()));

    crate::file_pane::click(cx, "dismiss-overlap");

    until(cx, |cx| !shows(cx, "file-overlap-notice".to_owned()));
    assert_eq!(text(&window, cx).as_deref(), Some("ONE\ntwo\n"));
    assert_eq!(disk(&env.project(), "notes.txt"), "ONE\ntwo\n");
}

#[gpui::test]
fn tab_indents_a_line_of_code_as_any_editor(cx: &mut TestAppContext) {
    let env = Env::new();
    write(&env.project(), "main.rs", "fn main() {}\n");
    let (window, cx) = open_tree(&env, cx);
    open_in_tree(&window, cx, "main.rs");

    cx.simulate_keystrokes("tab");

    until(cx, |_| {
        let text = disk(&env.project(), "main.rs");
        text.ends_with("fn main() {}\n") && text.starts_with(' ')
    });
    cx.simulate_keystrokes("shift-tab");
    until(cx, |_| disk(&env.project(), "main.rs") == "fn main() {}\n");
}

#[gpui::test]
fn saving_preserves_a_utf8_bom_mixed_line_endings_and_no_final_newline(cx: &mut TestAppContext) {
    let env = Env::new();
    let project = env.project();
    let path = project.join("mixed.txt");
    fs::write(&path, "\u{feff}café\r\none\ntwo\rlast").unwrap();
    let (window, cx) = open_tree(&env, cx);
    open_in_tree(&window, cx, "mixed.txt");
    assert_eq!(text(&window, cx).as_deref(), Some("café\none\ntwo\nlast"));

    cx.simulate_input("my ");

    let saved = "\u{feff}my café\r\none\ntwo\rlast";
    until(cx, |_| {
        fs::read(&path).unwrap_or_default() == saved.as_bytes()
    });
    let from_disk = "\u{feff}my café\r\nONE\ntwo\rlast";
    fs::write(&path, from_disk).unwrap();
    until(cx, |cx| {
        text(&window, cx).as_deref() == Some("my café\nONE\ntwo\nlast")
    });
    assert_eq!(fs::read(&path).unwrap(), from_disk.as_bytes());
    assert!(!shows(cx, "file-overlap-notice".to_owned()));
}

#[gpui::test]
fn closing_the_last_tab_saves_the_edits_already_queued(cx: &mut TestAppContext) {
    let env = Env::new();
    write(&env.project(), "notes.txt", "one");
    let (window, cx) = open_tree(&env, cx);
    open_in_tree(&window, cx, "notes.txt");
    let pane = crate::file_pane::pane(&window, cx).unwrap();

    for key in ["x", "y"] {
        cx.update(|window, cx| window.dispatch_keystroke(gpui::Keystroke::parse(key).unwrap(), cx));
    }
    cx.update(|window, cx| pane.update(cx, |pane, cx| pane.close_all(window, cx)));

    assert!(crate::file_pane::tabs(&window, cx).is_empty());
    until(cx, |_| disk(&env.project(), "notes.txt") == "xyone");
}

#[gpui::test]
fn a_later_external_reload_keeps_the_edits_offered_for_restore(cx: &mut TestAppContext) {
    let env = Env::new();
    write(&env.project(), "notes.txt", "one\ntwo\nthree\n");
    let (window, cx) = open_tree(&env, cx);

    edit_while_the_disk_changes(&env, &window, cx, "ONE\ntwo\nthree\n", "my ");
    until(cx, |cx| shows(cx, "file-overlap-notice".to_owned()));
    fs::write(env.project().join("notes.txt"), "ONE\ntwo\nTHREE\n").unwrap();
    until(cx, |cx| {
        text(&window, cx).as_deref() == Some("ONE\ntwo\nTHREE\n")
    });

    assert!(shows(cx, "file-overlap-notice".to_owned()));
    crate::file_pane::click(cx, "restore-my-edit");
    until(cx, |_| {
        disk(&env.project(), "notes.txt") == "my one\ntwo\nTHREE\n"
    });
}

#[gpui::test]
fn a_replacement_is_rechecked_for_read_only_and_binary_state(cx: &mut TestAppContext) {
    use std::os::unix::fs::PermissionsExt as _;
    let env = Env::new();
    let project = env.project();
    write(&project, "notes.txt", "before\n");
    let (window, cx) = open_tree(&env, cx);
    open_in_tree(&window, cx, "notes.txt");
    let path = project.join("notes.txt");
    let temporary = project.join("replacement");

    fs::write(&temporary, "locked\n").unwrap();
    fs::set_permissions(&temporary, fs::Permissions::from_mode(0o444)).unwrap();
    fs::rename(&temporary, &path).unwrap();
    until(cx, |cx| {
        text(&window, cx).as_deref() == Some("locked\n") && shows(cx, "file-read-only".to_owned())
    });
    cx.simulate_input("lost ");
    assert_eq!(text(&window, cx).as_deref(), Some("locked\n"));

    fs::write(&temporary, b"binary\0").unwrap();
    fs::rename(&temporary, &path).unwrap();
    until(cx, |cx| {
        tab_message(&window, cx).as_deref() == Some(trama_app::file_tab::FILE_IS_BINARY)
    });

    fs::write(&temporary, "back").unwrap();
    fs::rename(&temporary, &path).unwrap();
    until(cx, |cx| {
        text(&window, cx).as_deref() == Some("back") && !shows(cx, "file-read-only".to_owned())
    });
    open_in_tree(&window, cx, "notes.txt");
    let tab = active(&window, cx).unwrap();
    cx.update(|window, cx| tab.update(cx, |tab, cx| tab.go_to_row(0, window, cx)));
    cx.simulate_input("my ");
    until(cx, |_| disk(&project, "notes.txt") == "my back");
}

#[gpui::test]
fn a_failed_save_is_visible_and_the_buffer_can_be_saved_after_repair(cx: &mut TestAppContext) {
    use std::os::unix::fs::PermissionsExt as _;
    let env = Env::new();
    let project = env.project();
    write(&project, "notes.txt", "one");
    let (window, cx) = open_tree(&env, cx);
    open_in_tree(&window, cx, "notes.txt");
    let permissions = fs::metadata(&project).unwrap().permissions();

    fs::set_permissions(&project, fs::Permissions::from_mode(0o555)).unwrap();
    cx.simulate_input("x");
    until(cx, |cx| shows(cx, "file-save-failed".to_owned()));
    fs::set_permissions(&project, permissions).unwrap();

    assert_eq!(disk(&project, "notes.txt"), "one");
    assert_eq!(text(&window, cx).as_deref(), Some("xone"));
    cx.simulate_input("y");
    until(cx, |cx| {
        disk(&project, "notes.txt") == "xyone" && !shows(cx, "file-save-failed".to_owned())
    });
}

#[gpui::test]
fn reloading_the_caret_line_keeps_the_caret_in_unchanged_text(cx: &mut TestAppContext) {
    let env = Env::new();
    let project = env.project();
    write(&project, "notes.txt", "start end\n");
    let (window, cx) = open_tree(&env, cx);
    open_in_tree(&window, cx, "notes.txt");
    cx.simulate_keystrokes("right right right");

    fs::write(project.join("notes.txt"), "start tail\n").unwrap();
    until(cx, |cx| {
        text(&window, cx).as_deref() == Some("start tail\n")
    });

    cx.simulate_input("X");
    until(cx, |_| disk(&project, "notes.txt") == "staXrt tail\n");
}

#[gpui::test]
fn reload_enforces_the_text_size_limit_already_used_by_the_tab(cx: &mut TestAppContext) {
    let env = Env::new();
    let project = env.project();
    write(&project, "notes.txt", "short");
    fs::write(
        env.settings_file(),
        r#"{"file_pane": {"max_text_size": 5}}"#,
    )
    .unwrap();
    let (window, cx) = open_tree(&env, cx);
    open_in_tree(&window, cx, "notes.txt");

    fs::write(project.join("notes.txt"), "longer").unwrap();

    until(cx, |cx| {
        tab_message(&window, cx).as_deref() == Some(trama_app::file_tab::FILE_TOO_LARGE)
    });
    assert!(shows(cx, "open-in-default-app".to_owned()));
}

#[gpui::test]
fn a_tab_opened_through_an_internal_symlink_reloads_its_target(cx: &mut TestAppContext) {
    let env = Env::new();
    let project = env.project();
    write(&project, "sub/notes.txt", "original");
    write(&project, "other.txt", "other");
    std::os::unix::fs::symlink("sub/notes.txt", project.join("linked.txt")).unwrap();
    let (window, cx) = open_tree(&env, cx);
    open_in_tree(&window, cx, "other.txt");
    let pane = crate::file_pane::pane(&window, cx).unwrap();
    let file = trama_app::file_tab::FileRef::local(project.clone(), "linked.txt".into());
    cx.update(|window, cx| pane.update(cx, |pane, cx| pane.open(file, None, window, cx)));
    until(cx, |cx| text(&window, cx).as_deref() == Some("original"));

    fs::write(project.join("sub/notes.txt"), "changed").unwrap();

    until(cx, |cx| text(&window, cx).as_deref() == Some("changed"));
}

#[gpui::test]
fn a_pending_edit_waits_for_a_replacement_without_recreating_a_deleted_file(
    cx: &mut TestAppContext,
) {
    let env = Env::new();
    let root = env.project();
    let path = root.join("notes.txt");
    write(&root, "notes.txt", "one\ntwo");
    let (window, cx) = open_tree(&env, cx);
    open_in_tree(&window, cx, "notes.txt");

    cx.update(|window, cx| {
        window.dispatch_keystroke(gpui::Keystroke::parse("x").unwrap(), cx);
        fs::remove_file(&path).unwrap();
    });
    let tab = active(&window, cx).unwrap();
    until(cx, |cx| tab.read_with(cx, FileTab::deleted));
    assert!(!path.exists());

    cx.simulate_keystrokes("backspace");
    assert!(tab.read_with(cx, FileTab::edit_refused));
    assert_eq!(text(&window, cx).as_deref(), Some("xone\ntwo"));

    fs::write(&path, "one\nTWO").unwrap();
    until(cx, |_| disk(&root, "notes.txt") == "xone\nTWO");
}

#[gpui::test]
fn return_continues_a_markdown_list_and_an_empty_item_ends_it(cx: &mut TestAppContext) {
    let env = Env::new();
    write(&env.project(), "TODO.md", "1. one\n");
    let (window, cx) = open_tree(&env, cx);
    open_in_tree(&window, cx, "TODO.md");

    cx.simulate_keystrokes("right right right right right right enter");
    cx.simulate_input("two");
    until(cx, |_| {
        disk(&env.project(), "TODO.md") == "1. one\n2. two\n"
    });
    cx.simulate_keystrokes("enter");
    until(cx, |_| {
        disk(&env.project(), "TODO.md") == "1. one\n2. two\n3. \n"
    });
    cx.simulate_keystrokes("enter");
    until(cx, |_| {
        disk(&env.project(), "TODO.md") == "1. one\n2. two\n\n"
    });
    cx.simulate_input("after");
    until(cx, |_| {
        disk(&env.project(), "TODO.md") == "1. one\n2. two\nafter\n"
    });
}

#[gpui::test]
fn return_before_a_list_marker_and_inside_a_code_fence_inserts_a_plain_break(
    cx: &mut TestAppContext,
) {
    let env = Env::new();
    write(
        &env.project(),
        "guide.md",
        "- item\n\n```diff\n- code\n```\n",
    );
    let (window, cx) = open_tree(&env, cx);
    open_in_tree(&window, cx, "guide.md");

    cx.simulate_keystrokes("enter");
    assert_eq!(
        text(&window, cx).as_deref(),
        Some("\n- item\n\n```diff\n- code\n```\n")
    );

    let tab = active(&window, cx).unwrap();
    cx.update(|window, cx| tab.update(cx, |tab, cx| tab.go_to_row(4, window, cx)));
    cx.simulate_keystrokes("right right right right right right enter");
    assert_eq!(
        text(&window, cx).as_deref(),
        Some("\n- item\n\n```diff\n- code\n\n```\n")
    );
}
