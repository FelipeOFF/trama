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
use crate::file_pane::{active, open_in_tree, open_tree, tabs, write};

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
