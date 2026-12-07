//! The Vim mode of the file editor (#204, L38), in the GPUI test context: with `vim_mode` on, a
//! file tab opens in normal mode and takes Zed's Vim keys, as the composer does; a change of the
//! setting reaches the open tabs at once; `/` and `?` search through the file's search bar, `n`
//! and `N` repeat the search, and `:q` closes the tab. The reference has no Vim mode.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::path::Path;

use editor::ToOffset as _;
use gpui::{Entity, TestAppContext, VisualTestContext};
use trama_app::TramaWindow;
use trama_app::file_tab::FileTab;

use crate::common::{Env, shows, until};
use crate::file_pane::{active, modifier, open_in_tree, open_tree, tabs, write};

/// An instance whose settings file holds `settings`.
fn env_with(settings: &str) -> Env {
    let env = Env::new();
    fs::create_dir_all(env.runtime().instance().dir()).unwrap();
    fs::write(env.settings_file(), settings).unwrap();
    env
}

fn disk(root: &Path, path: &str) -> String {
    fs::read_to_string(root.join(path)).unwrap_or_default()
}

fn text(window: &Entity<TramaWindow>, cx: &VisualTestContext) -> Option<String> {
    active(window, cx).and_then(|tab| tab.read_with(cx, FileTab::text))
}

/// The Vim mode of the active tab's editor, as Zed's Vim names it, or `None` without Vim.
fn mode(window: &Entity<TramaWindow>, cx: &mut VisualTestContext) -> Option<String> {
    let editor = active(window, cx)?.read_with(cx, |tab, _| tab.editor().cloned())?;
    cx.update(|window, cx| {
        editor
            .update(cx, |editor, cx| editor.key_context(window, cx))
            .get("vim_mode")
            .map(ToString::to_string)
    })
}

/// The offset of the caret in the active tab's text.
fn caret(window: &Entity<TramaWindow>, cx: &mut VisualTestContext) -> usize {
    let editor = active(window, cx)
        .unwrap()
        .read_with(cx, |tab, _| tab.editor().cloned())
        .unwrap();
    editor.update(cx, |editor, cx| {
        let snapshot = editor.buffer().read(cx).snapshot(cx);
        editor
            .selections
            .newest_anchor()
            .head()
            .to_offset(&snapshot)
            .0
    })
}

#[gpui::test]
fn with_vim_mode_on_a_file_opens_in_normal_mode_and_its_edits_reach_the_disk(
    cx: &mut TestAppContext,
) {
    let env = env_with(r#"{ "vim_mode": true }"#);
    write(&env.project(), "notes.txt", "first line\nsecond\n");
    let (window, cx) = open_tree(&env, cx);
    open_in_tree(&window, cx, "notes.txt");

    assert_eq!(mode(&window, cx).as_deref(), Some("normal"));
    cx.simulate_keystrokes("d w");
    until(cx, |_| {
        disk(&env.project(), "notes.txt") == "line\nsecond\n"
    });

    cx.simulate_keystrokes("i");
    assert_eq!(mode(&window, cx).as_deref(), Some("insert"));
    cx.simulate_input("my ");
    cx.simulate_keystrokes("escape");
    assert_eq!(mode(&window, cx).as_deref(), Some("normal"));
    cx.simulate_keystrokes("j d d");
    until(cx, |_| disk(&env.project(), "notes.txt") == "my line\n");
    assert_eq!(text(&window, cx).as_deref(), Some("my line\n"));
}

#[gpui::test]
fn enter_and_tab_move_in_normal_mode_and_keep_the_markdown_lists_in_insert_mode(
    cx: &mut TestAppContext,
) {
    let env = env_with(r#"{ "vim_mode": true }"#);
    write(&env.project(), "list.md", "- one\n- two\n");
    let (window, cx) = open_tree(&env, cx);
    open_in_tree(&window, cx, "list.md");

    // ↩ in normal mode goes to the next line, as in Vim, and ⇥ does not indent the item.
    cx.simulate_keystrokes("enter tab");
    assert_eq!(mode(&window, cx).as_deref(), Some("normal"));
    assert_eq!(text(&window, cx).as_deref(), Some("- one\n- two\n"));
    assert_eq!(caret(&window, cx), "- one\n".len());

    // In insert mode they keep the file editor's lists (#202).
    cx.simulate_keystrokes("A enter");
    cx.simulate_input("three");
    cx.simulate_keystrokes("tab escape");
    until(cx, |_| {
        disk(&env.project(), "list.md") == "- one\n- two\n  - three\n"
    });
}

#[gpui::test]
fn a_change_of_the_setting_reaches_the_open_tabs_at_once(cx: &mut TestAppContext) {
    let env = env_with(r#"{ "vim_mode": false }"#);
    write(&env.project(), "notes.txt", "one\n");
    let (window, cx) = open_tree(&env, cx);
    open_in_tree(&window, cx, "notes.txt");
    assert_eq!(mode(&window, cx), None);

    fs::write(env.settings_file(), r#"{ "vim_mode": true }"#).unwrap();
    until(cx, |cx| mode(&window, cx).as_deref() == Some("normal"));
    cx.simulate_keystrokes("x");
    until(cx, |_| disk(&env.project(), "notes.txt") == "ne\n");

    fs::write(env.settings_file(), r#"{ "vim_mode": false }"#).unwrap();
    until(cx, |cx| mode(&window, cx).is_none());
    cx.simulate_input("x");
    until(cx, |_| disk(&env.project(), "notes.txt") == "xne\n");
}

#[gpui::test]
fn disabling_vim_closes_its_command_line_and_returns_input_to_the_file(cx: &mut TestAppContext) {
    let env = env_with(r#"{ "vim_mode": true }"#);
    write(&env.project(), "notes.txt", "one\n");
    let (window, cx) = open_tree(&env, cx);
    open_in_tree(&window, cx, "notes.txt");

    cx.simulate_keystrokes(":");
    cx.simulate_input("q");
    assert!(shows(cx, "file-vim-command".to_owned()));

    let replacement = env.settings_file().with_extension("tmp");
    fs::write(&replacement, r#"{ "vim_mode": false }"#).unwrap();
    fs::rename(replacement, env.settings_file()).unwrap();
    until(cx, |cx| mode(&window, cx).is_none());

    assert!(!shows(cx, "file-vim-command".to_owned()));
    cx.simulate_input("x");
    until(cx, |_| disk(&env.project(), "notes.txt") == "xone\n");
}

#[cfg(unix)]
#[gpui::test]
fn a_change_to_the_settings_symlink_target_reaches_both_splits(cx: &mut TestAppContext) {
    let env = env_with(r#"{ "vim_mode": false }"#);
    let target = env.project().join("editor-settings.json");
    fs::rename(env.settings_file(), &target).unwrap();
    std::os::unix::fs::symlink(&target, env.settings_file()).unwrap();
    write(&env.project(), "notes.txt", "one\n");
    let (window, cx) = open_tree(&env, cx);
    open_in_tree(&window, cx, "notes.txt");
    cx.dispatch_action(trama_app::SplitPaneRight);
    until(cx, |cx| text(&window, cx).is_some());

    fs::write(target, r#"{ "vim_mode": true }"#).unwrap();
    until(cx, |cx| mode(&window, cx).as_deref() == Some("normal"));
    cx.dispatch_action(trama_app::ActivatePaneLeft);
    assert_eq!(mode(&window, cx).as_deref(), Some("normal"));
    cx.simulate_keystrokes("x");
    until(cx, |_| disk(&env.project(), "notes.txt") == "ne\n");
}

#[gpui::test]
fn a_settings_file_that_does_not_parse_leaves_the_mode_as_it_was(cx: &mut TestAppContext) {
    let env = env_with(r#"{ "vim_mode": true }"#);
    write(&env.project(), "notes.txt", "one\n");
    let (window, cx) = open_tree(&env, cx);
    open_in_tree(&window, cx, "notes.txt");

    // A file half written, then the whole one: Vim stays on until the file says otherwise.
    fs::write(env.settings_file(), r#"{ "vim_mode": "#).unwrap();
    cx.simulate_keystrokes("x");
    until(cx, |_| disk(&env.project(), "notes.txt") == "ne\n");
    assert_eq!(mode(&window, cx).as_deref(), Some("normal"));
    fs::write(env.settings_file(), r#"{ "vim_mode": false }"#).unwrap();
    until(cx, |cx| mode(&window, cx).is_none());
}

#[gpui::test]
fn slash_and_question_mark_search_through_the_file_search_bar_and_n_repeats(
    cx: &mut TestAppContext,
) {
    let env = env_with(r#"{ "vim_mode": true }"#);
    write(&env.project(), "notes.txt", "abc xyz abc\nABC end\n");
    let (window, cx) = open_tree(&env, cx);
    open_in_tree(&window, cx, "notes.txt");

    cx.simulate_keystrokes("/");
    assert!(shows(cx, "file-search-bar".to_owned()));
    cx.simulate_input("xyz");
    cx.simulate_keystrokes("enter");
    assert_eq!(caret(&window, cx), 4);
    assert_eq!(mode(&window, cx).as_deref(), Some("normal"));
    // The bar stays, with the matches, and the keys go back to the file.
    assert!(shows(cx, "file-search-bar".to_owned()));
    cx.simulate_keystrokes("x");
    until(cx, |_| {
        disk(&env.project(), "notes.txt") == "abc yz abc\nABC end\n"
    });

    // Backward, from the caret, to the "abc" before it, whatever the case.
    cx.simulate_keystrokes("?");
    cx.simulate_input("abc");
    cx.simulate_keystrokes("enter");
    assert_eq!(caret(&window, cx), 0);
    // `n` goes on backward, around the start to the last one; `N` the other way.
    cx.simulate_keystrokes("n");
    assert_eq!(caret(&window, cx), "abc yz abc\n".len());
    cx.simulate_keystrokes("n");
    assert_eq!(caret(&window, cx), "abc yz ".len());
    cx.simulate_keystrokes("shift-n");
    assert_eq!(caret(&window, cx), "abc yz abc\n".len());
    assert_eq!(mode(&window, cx).as_deref(), Some("normal"));

    // An empty query searches the last one again, forward with `/`.
    cx.simulate_keystrokes("/ enter");
    assert_eq!(caret(&window, cx), 0);
}

#[gpui::test]
fn escape_in_the_search_leaves_the_caret_where_it_was(cx: &mut TestAppContext) {
    let env = env_with(r#"{ "vim_mode": true }"#);
    write(&env.project(), "notes.txt", "abc xyz\n");
    let (window, cx) = open_tree(&env, cx);
    open_in_tree(&window, cx, "notes.txt");
    cx.simulate_keystrokes("l");

    cx.simulate_keystrokes("/");
    cx.simulate_input("xyz");
    cx.simulate_keystrokes("escape");
    assert!(!shows(cx, "file-search-bar".to_owned()));
    assert_eq!(caret(&window, cx), 1);
    assert_eq!(mode(&window, cx).as_deref(), Some("normal"));
    cx.simulate_keystrokes("x");
    until(cx, |_| disk(&env.project(), "notes.txt") == "ac xyz\n");
}

#[gpui::test]
fn cancelling_vim_search_preserves_the_original_position_after_reload(cx: &mut TestAppContext) {
    let env = env_with(r#"{ "vim_mode": true }"#);
    write(&env.project(), "notes.txt", "first\nneedle\n");
    let (window, cx) = open_tree(&env, cx);
    open_in_tree(&window, cx, "notes.txt");
    cx.simulate_keystrokes("j l /");
    cx.simulate_input("first");
    assert_eq!(caret(&window, cx), 0);

    write(&env.project(), "notes.txt", "new\nfirst\nneedle\n");
    until(cx, |cx| {
        text(&window, cx).as_deref() == Some("new\nfirst\nneedle\n")
    });
    cx.simulate_keystrokes("escape");
    assert_eq!(caret(&window, cx), "new\nfirst\nn".len());
}

#[gpui::test]
fn next_match_in_the_file_bar_uses_the_reloaded_text(cx: &mut TestAppContext) {
    let env = env_with(r#"{ "vim_mode": true }"#);
    write(&env.project(), "notes.txt", "a long line\nmatch match\n");
    let (window, cx) = open_tree(&env, cx);
    open_in_tree(&window, cx, "notes.txt");
    cx.simulate_keystrokes("/");
    cx.simulate_input("match");
    cx.simulate_keystrokes("enter");

    write(&env.project(), "notes.txt", "match\n");
    until(cx, |cx| text(&window, cx).as_deref() == Some("match\n"));
    cx.simulate_input("z");
    assert_eq!(text(&window, cx).as_deref(), Some("match\n"));
    cx.simulate_keystrokes(&format!("n {}", modifier("g")));
    let tab = active(&window, cx).unwrap();
    let matches = tab.read_with(cx, |tab, _| tab.search_matches().unwrap().0.to_vec());
    assert_eq!(matches.len(), 1);
    assert_eq!(matches[0], 0..5);
    assert_eq!(caret(&window, cx), 0);
}

#[gpui::test]
fn command_f_returns_an_active_vim_search_to_the_file_search(cx: &mut TestAppContext) {
    let env = env_with(r#"{ "vim_mode": true }"#);
    write(&env.project(), "notes.txt", "one two one\n");
    let (window, cx) = open_tree(&env, cx);
    open_in_tree(&window, cx, "notes.txt");
    cx.simulate_keystrokes("/");
    cx.simulate_input("one");
    cx.simulate_keystrokes(&format!("{} enter", modifier("f")));
    cx.simulate_input("two");
    let tab = active(&window, cx).unwrap();
    assert_eq!(tab.read_with(cx, FileTab::query).as_deref(), Some("two"));
}

#[gpui::test]
fn insert_in_a_deleted_file_is_refused_and_vim_edits_its_replacement(cx: &mut TestAppContext) {
    let env = env_with(r#"{ "vim_mode": true }"#);
    let path = env.project().join("notes.txt");
    fs::write(&path, "one\n").unwrap();
    let (window, cx) = open_tree(&env, cx);
    open_in_tree(&window, cx, "notes.txt");
    let tab = active(&window, cx).unwrap();
    fs::remove_file(&path).unwrap();
    until(cx, |cx| tab.read_with(cx, FileTab::deleted));

    cx.simulate_keystrokes("i");
    cx.simulate_input("typed");
    assert!(shows(cx, "file-edit-refused".to_owned()));
    assert!(!path.exists());
    assert_eq!(text(&window, cx).as_deref(), Some("one\n"));

    fs::write(&path, "back\n").unwrap();
    until(cx, |cx| text(&window, cx).as_deref() == Some("back\n"));
    cx.simulate_keystrokes("escape 0 x");
    until(cx, |_| disk(&env.project(), "notes.txt") == "ack\n");
}

#[gpui::test]
fn without_vim_mode_the_slash_is_typed(cx: &mut TestAppContext) {
    let env = env_with(r#"{ "vim_mode": false }"#);
    write(&env.project(), "notes.txt", "abc\n");
    let (window, cx) = open_tree(&env, cx);
    open_in_tree(&window, cx, "notes.txt");

    cx.simulate_keystrokes("/ n");
    until(cx, |_| disk(&env.project(), "notes.txt") == "/nabc\n");
    assert!(!shows(cx, "file-search-bar".to_owned()));
    assert_eq!(mode(&window, cx), None);
}

#[gpui::test]
fn colon_w_leaves_the_saving_to_the_editor_and_colon_q_closes_the_tab(cx: &mut TestAppContext) {
    let env = env_with(r#"{ "vim_mode": true }"#);
    write(&env.project(), "a.txt", "one\n");
    write(&env.project(), "b.txt", "two\nlines\nhere\n");
    let (window, cx) = open_tree(&env, cx);
    open_in_tree(&window, cx, "a.txt");
    open_in_tree(&window, cx, "b.txt");

    cx.simulate_keystrokes("x :");
    assert!(shows(cx, "file-vim-command".to_owned()));
    cx.simulate_input("w");
    cx.simulate_keystrokes("enter");
    assert!(!shows(cx, "file-vim-command".to_owned()));
    assert!(!shows(cx, "file-vim-not-a-command".to_owned()));
    until(cx, |_| disk(&env.project(), "b.txt") == "wo\nlines\nhere\n");
    assert_eq!(tabs(&window, cx).len(), 2);

    // A line number goes to the line; ⎋ closes the command line without running it.
    cx.simulate_keystrokes(":");
    cx.simulate_input("3");
    cx.simulate_keystrokes("enter x");
    until(cx, |_| disk(&env.project(), "b.txt") == "wo\nlines\nere\n");
    cx.simulate_keystrokes(":");
    cx.simulate_input("q");
    cx.simulate_keystrokes("escape");
    assert!(!shows(cx, "file-vim-command".to_owned()));
    assert_eq!(tabs(&window, cx).len(), 2);
    assert_eq!(mode(&window, cx).as_deref(), Some("normal"));

    cx.simulate_keystrokes(":");
    cx.simulate_input("q");
    cx.simulate_keystrokes("enter");
    until(cx, |cx| tabs(&window, cx) == [Path::new("a.txt")]);
}

#[gpui::test]
fn colon_wq_and_zz_close_the_tab_and_an_unknown_command_says_so(cx: &mut TestAppContext) {
    let env = env_with(r#"{ "vim_mode": true }"#);
    write(&env.project(), "a.txt", "one\n");
    write(&env.project(), "b.txt", "two\n");
    write(&env.project(), "c.txt", "three\n");
    let (window, cx) = open_tree(&env, cx);
    open_in_tree(&window, cx, "a.txt");
    open_in_tree(&window, cx, "b.txt");
    open_in_tree(&window, cx, "c.txt");

    cx.simulate_keystrokes(":");
    cx.simulate_input("nonsense");
    cx.simulate_keystrokes("enter");
    assert!(shows(cx, "file-vim-not-a-command".to_owned()));
    assert_eq!(tabs(&window, cx).len(), 3);
    // Moving on in the file hides it.
    cx.simulate_keystrokes("l");
    assert!(!shows(cx, "file-vim-not-a-command".to_owned()));

    cx.simulate_keystrokes(":");
    cx.simulate_input("wq");
    cx.simulate_keystrokes("enter");
    until(cx, |cx| tabs(&window, cx).len() == 2);
    assert_eq!(mode(&window, cx).as_deref(), Some("normal"));
    cx.simulate_keystrokes("shift-z shift-z");
    until(cx, |cx| tabs(&window, cx) == [Path::new("a.txt")]);
}

#[gpui::test]
fn vim_close_commands_save_edits_already_queued(cx: &mut TestAppContext) {
    let env = env_with(r#"{ "vim_mode": true }"#);
    let root = env.project();
    write(&root, "q.txt", "score\n");
    write(&root, "zz.txt", "stale\n");
    let (window, cx) = open_tree(&env, cx);

    for (file, keys, expected) in [
        ("q.txt", ["x", ":", "q", "enter"], "core\n"),
        ("zz.txt", ["x", "x", "shift-z", "shift-z"], "ale\n"),
    ] {
        open_in_tree(&window, cx, file);
        for key in keys {
            cx.update(|window, cx| {
                window.dispatch_keystroke(gpui::Keystroke::parse(key).unwrap(), cx);
            });
            cx.run_until_parked();
        }
        until(cx, |cx| tabs(&window, cx).is_empty());
        until(cx, |_| disk(&root, file) == expected);
    }
}

#[gpui::test]
fn zz_keeps_the_tab_open_when_autosave_needs_to_restore_an_edit(cx: &mut TestAppContext) {
    let env = env_with(r#"{ "vim_mode": true }"#);
    let root = env.project();
    write(&root, "notes.txt", "one\n");
    let (window, cx) = open_tree(&env, cx);
    open_in_tree(&window, cx, "notes.txt");

    cx.update(|window, cx| {
        write(&root, "notes.txt", "ONE\n");
        for key in ["x", "shift-z", "shift-z"] {
            window.dispatch_keystroke(gpui::Keystroke::parse(key).unwrap(), cx);
        }
    });
    until(cx, |cx| {
        tabs(&window, cx).is_empty() || shows(cx, "file-overlap-notice".to_owned())
    });
    assert_eq!(tabs(&window, cx), [Path::new("notes.txt")]);
    assert_eq!(disk(&root, "notes.txt"), "ONE\n");
    crate::file_pane::click(cx, "restore-my-edit");
    until(cx, |_| disk(&root, "notes.txt") == "ne\n");
}

#[gpui::test]
fn colon_q_closes_the_split_that_owns_the_command_line(cx: &mut TestAppContext) {
    let env = env_with(r#"{ "vim_mode": true }"#);
    write(&env.project(), "a.txt", "one\n");
    write(&env.project(), "b.txt", "two\n");
    let (window, cx) = open_tree(&env, cx);
    open_in_tree(&window, cx, "a.txt");
    cx.dispatch_action(trama_app::SplitPaneRight);
    open_in_tree(&window, cx, "b.txt");
    cx.simulate_keystrokes(":");
    cx.simulate_input("q");
    let command_field = cx.update(|window, cx| window.focused(cx).unwrap());

    let first = crate::common::bounds(cx, "file-pane-leaf-0".to_owned());
    cx.simulate_click(
        gpui::point(first.right() - gpui::px(50.), first.top() + gpui::px(15.)),
        gpui::Modifiers::none(),
    );
    cx.update(|window, cx| window.focus(&command_field, cx));
    assert_eq!(tabs(&window, cx), [Path::new("a.txt")]);
    cx.simulate_keystrokes("enter");

    until(cx, |cx| !shows(cx, "file-tab-b.txt".to_owned()));
    assert!(shows(cx, "file-tab-a.txt".to_owned()));
}

#[gpui::test]
fn a_search_that_finds_nothing_says_pattern_not_found_as_the_composer(cx: &mut TestAppContext) {
    let env = env_with(r#"{ "vim_mode": true }"#);
    write(&env.project(), "notes.txt", "abc xyz\n");
    let (window, cx) = open_tree(&env, cx);
    open_in_tree(&window, cx, "notes.txt");
    cx.simulate_keystrokes("l");

    cx.simulate_keystrokes("/");
    cx.simulate_input("nothing");
    cx.simulate_keystrokes("enter");
    assert!(shows(cx, "file-vim-search-not-found".to_owned()));
    assert_eq!(caret(&window, cx), 1);
    assert_eq!(mode(&window, cx).as_deref(), Some("normal"));
    // `n` repeats it and says it again; moving on in the file hides it.
    cx.simulate_keystrokes("l");
    assert!(!shows(cx, "file-vim-search-not-found".to_owned()));
    cx.simulate_keystrokes("n");
    assert!(shows(cx, "file-vim-search-not-found".to_owned()));
    cx.simulate_keystrokes("l");
    assert!(!shows(cx, "file-vim-search-not-found".to_owned()));

    // A search that finds something says nothing.
    cx.simulate_keystrokes("/");
    cx.simulate_input("xyz");
    cx.simulate_keystrokes("enter");
    assert!(!shows(cx, "file-vim-search-not-found".to_owned()));
    assert_eq!(caret(&window, cx), 4);
}

#[gpui::test]
fn a_failed_vim_repeat_shows_its_message_with_the_search_bar_closed(cx: &mut TestAppContext) {
    let env = env_with(r#"{ "vim_mode": true }"#);
    write(&env.project(), "notes.txt", "abc xyz\n");
    let (window, cx) = open_tree(&env, cx);
    open_in_tree(&window, cx, "notes.txt");

    cx.simulate_keystrokes("?");
    cx.simulate_input("nothing");
    cx.simulate_keystrokes("enter");
    assert!(shows(cx, "file-vim-search-not-found".to_owned()));
    cx.simulate_keystrokes("z z");
    assert!(!shows(cx, "file-vim-search-not-found".to_owned()));
    cx.simulate_keystrokes(&format!("{} escape l", modifier("f")));
    assert!(!shows(cx, "file-search-bar".to_owned()));
    assert!(!shows(cx, "file-vim-search-not-found".to_owned()));

    cx.simulate_keystrokes("shift-n");
    assert!(shows(cx, "file-vim-search-not-found".to_owned()));
    assert_eq!(caret(&window, cx), 1);

    cx.simulate_keystrokes(":");
    cx.simulate_input("invalid");
    cx.simulate_keystrokes("enter");
    assert!(shows(cx, "file-vim-not-a-command".to_owned()));
    cx.simulate_keystrokes("n");
    assert!(!shows(cx, "file-vim-not-a-command".to_owned()));
    assert!(shows(cx, "file-vim-search-not-found".to_owned()));
}

#[gpui::test]
fn normal_mode_edits_in_a_deleted_file_show_the_refusal(cx: &mut TestAppContext) {
    let env = env_with(r#"{ "vim_mode": true }"#);
    let path = env.project().join("notes.txt");
    fs::write(&path, "one\ntwo\n").unwrap();
    let (window, cx) = open_tree(&env, cx);
    open_in_tree(&window, cx, "notes.txt");
    let tab = active(&window, cx).unwrap();
    // Something to paste.
    cx.simulate_keystrokes("y y");
    fs::remove_file(&path).unwrap();
    until(cx, |cx| tab.read_with(cx, FileTab::deleted));

    // Moving and yanking edit nothing, so they say nothing.
    cx.simulate_keystrokes("j k f e y y d escape");
    assert!(!shows(cx, "file-edit-refused".to_owned()));
    for keys in [
        "x",
        "d d",
        "d i w",
        "d f e",
        "p",
        "r z",
        "> >",
        "u",
        "shift-j",
        "o",
        "g ? w",
        "] e",
        "j i ctrl-y",
    ] {
        tab.update(cx, |tab, cx| tab.dismiss_refusal(cx));
        cx.simulate_keystrokes(&format!("g g 0 {keys}"));
        assert!(shows(cx, "file-edit-refused".to_owned()), "{keys}");
        cx.simulate_keystrokes("escape");
        assert_eq!(text(&window, cx).as_deref(), Some("one\ntwo\n"), "{keys}");
    }
    assert!(!path.exists());
}

#[gpui::test]
fn undo_last_line_does_not_reapply_an_edit_in_a_deleted_file(cx: &mut TestAppContext) {
    let env = env_with(r#"{ "vim_mode": true }"#);
    let path = env.project().join("notes.txt");
    fs::write(&path, "one\n").unwrap();
    let (window, cx) = open_tree(&env, cx);
    open_in_tree(&window, cx, "notes.txt");
    cx.simulate_keystrokes("x");
    until(cx, |_| disk(&env.project(), "notes.txt") == "ne\n");
    cx.simulate_keystrokes("u");
    until(cx, |_| disk(&env.project(), "notes.txt") == "one\n");
    let tab = active(&window, cx).unwrap();
    fs::remove_file(&path).unwrap();
    until(cx, |cx| tab.read_with(cx, FileTab::deleted));

    cx.simulate_keystrokes("shift-u");
    assert!(shows(cx, "file-edit-refused".to_owned()));
    assert_eq!(text(&window, cx).as_deref(), Some("one\n"));
    assert!(!path.exists());
}

#[gpui::test]
fn a_vim_macro_that_edits_is_refused_in_a_deleted_file(cx: &mut TestAppContext) {
    let env = env_with(r#"{ "vim_mode": true }"#);
    let path = env.project().join("notes.txt");
    fs::write(&path, "one two three\n").unwrap();
    let (window, cx) = open_tree(&env, cx);
    open_in_tree(&window, cx, "notes.txt");
    cx.simulate_keystrokes("q a d w q");
    until(cx, |_| disk(&env.project(), "notes.txt") == "two three\n");
    let tab = active(&window, cx).unwrap();
    fs::remove_file(&path).unwrap();
    until(cx, |cx| tab.read_with(cx, FileTab::deleted));

    cx.simulate_keystrokes("shift-q");
    until(cx, |cx| shows(cx, "file-edit-refused".to_owned()));
    assert_eq!(text(&window, cx).as_deref(), Some("two three\n"));
}

#[gpui::test]
fn entering_replace_mode_does_not_attempt_an_edit_in_a_deleted_file(cx: &mut TestAppContext) {
    let env = env_with(r#"{ "vim_mode": true }"#);
    let path = env.project().join("notes.txt");
    fs::write(&path, "one\ntwo\n").unwrap();
    let (window, cx) = open_tree(&env, cx);
    open_in_tree(&window, cx, "notes.txt");
    let tab = active(&window, cx).unwrap();
    fs::remove_file(&path).unwrap();
    until(cx, |cx| tab.read_with(cx, FileTab::deleted));

    cx.simulate_keystrokes("shift-r");
    assert!(!shows(cx, "file-edit-refused".to_owned()));
    cx.simulate_input("x");
    assert!(shows(cx, "file-edit-refused".to_owned()));
    assert_eq!(text(&window, cx).as_deref(), Some("one\ntwo\n"));
}
