//! A "seen" mark holds for the base it was made in (#207, L200): switching the base shows the
//! marks of that base, with its progress and the "…" entry, and every base comes back with its
//! marks after a restart.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::PathBuf;

use gpui::TestAppContext;
use trama_app::diff_tab::base_menu;
use trama_runtime::DiffBase;

use crate::changes_support::{
    base_of, changes, click, diff, files, folded_of, git, kept_base, kept_marks, modifier,
    pick_branch, press, repository, restart, review, seen_of,
};
use crate::common::{Env, answer, until};
use crate::file_pane::{choose, write};

#[gpui::test]
fn each_base_shows_its_own_seen_marks_after_a_switch_and_a_restart(cx: &mut TestAppContext) {
    let env = Env::new();
    let project = env.project();
    repository(&project, &[("a.txt", "a\n"), ("b.txt", "b\n")]);
    git(&project, &["branch", "develop"]);
    write(&project, "a.txt", "aa\n");
    write(&project, "b.txt", "bb\n");
    env.server.reply(answer("Done."));
    let thread = env.answered("Change both");
    let (window, cx) = env.open(cx);
    review(&window, thread, cx);
    until(cx, |cx| files(&window, cx).len() == 2);
    let progress = |cx: &gpui::VisualTestContext| {
        changes(&window, cx)
            .unwrap()
            .read_with(cx, |changes, _| changes.seen_progress())
    };

    // Seen in Branch, against the default branch.
    click(cx, "diff-file-a.txt-seen");
    until(cx, |cx| seen_of(&window, cx) == [true, false]);
    assert_eq!(progress(cx), (1, 2));
    assert_eq!(folded_of(&window, cx), [true, false]);

    // Last Commit has the same files and none of Branch's marks; ⌘⇧Y marks them all there.
    let tab = diff(&window, cx);
    let menu = cx.update(|w, cx| base_menu(tab.downgrade(), w, cx));
    choose(&menu, 1, cx);
    until(cx, |cx| {
        base_of(&window, cx) == DiffBase::LastCommit && files(&window, cx).len() == 2
    });
    assert_eq!(seen_of(&window, cx), [false, false]);
    assert_eq!(folded_of(&window, cx), [false, false]);
    assert_eq!(progress(cx), (0, 2));
    let focus = tab.read_with(cx, gpui::Focusable::focus_handle);
    cx.update(|window, cx| window.focus(&focus, cx));
    press(cx, &modifier("cmd-shift-y"));
    until(cx, |cx| seen_of(&window, cx) == [true, true]);

    // Back in Branch, only its own mark: "…" offers "Mark All as Seen".
    let menu = cx.update(|w, cx| base_menu(tab.downgrade(), w, cx));
    choose(&menu, 0, cx);
    until(cx, |cx| {
        base_of(&window, cx) == DiffBase::default_branch() && seen_of(&window, cx) == [true, false]
    });
    assert_eq!(progress(cx), (1, 2));
    assert_eq!(folded_of(&window, cx), [true, false]);
    assert!(!tab.read_with(cx, trama_app::diff_tab::DiffTab::all_seen));

    // A picked branch is another base, even the default one picked by its name.
    pick_branch(&window, "develop", cx);
    until(cx, |cx| {
        base_of(&window, cx) != DiffBase::default_branch() && seen_of(&window, cx) == [false, false]
    });
    pick_branch(&window, "main", cx);
    until(cx, |cx| {
        shows_branch(&window, cx, "main") && seen_of(&window, cx) == [false, false]
    });

    // Each base comes back with its marks.
    let selected = base_of(&window, cx);
    until(cx, |_| {
        kept_marks(&env, thread) == 3 && kept_base(&env, thread).as_ref() == Some(&selected)
    });
    let (window, cx) = restart(&env, cx);
    review(&window, thread, cx);
    until(cx, |cx| {
        shows_branch(&window, cx, "main") && seen_of(&window, cx) == [false, false]
    });
    let tab = diff(&window, cx);
    let menu = cx.update(|w, cx| base_menu(tab.downgrade(), w, cx));
    choose(&menu, 1, cx);
    until(cx, |cx| {
        base_of(&window, cx) == DiffBase::LastCommit && seen_of(&window, cx) == [true, true]
    });
    assert_eq!(folded_of(&window, cx), [true, true]);
    let menu = cx.update(|w, cx| base_menu(tab.downgrade(), w, cx));
    choose(&menu, 0, cx);
    until(cx, |cx| {
        base_of(&window, cx) == DiffBase::default_branch() && seen_of(&window, cx) == [true, false]
    });

    // A file that changes drops its mark in the base in use; the other base keeps its own.
    write(&project, "a.txt", "aaa\n");
    changes(&window, cx)
        .unwrap()
        .update(cx, trama_app::thread_changes::ThreadChanges::reload);
    until(cx, |cx| seen_of(&window, cx) == [false, false]);
    assert_eq!(
        files(&window, cx),
        [PathBuf::from("a.txt"), PathBuf::from("b.txt")]
    );
    let menu = cx.update(|w, cx| base_menu(tab.downgrade(), w, cx));
    choose(&menu, 1, cx);
    until(cx, |cx| {
        base_of(&window, cx) == DiffBase::LastCommit && seen_of(&window, cx) == [false, true]
    });
}

fn shows_branch(
    window: &gpui::Entity<trama_app::TramaWindow>,
    cx: &gpui::VisualTestContext,
    branch: &str,
) -> bool {
    let base = base_of(window, cx);
    diff(window, cx)
        .read_with(cx, |tab, _| {
            tab.files().first().map(|(checkout, _)| *checkout)
        })
        .is_some_and(|checkout| base.branch_for(checkout) == Some(branch))
}
