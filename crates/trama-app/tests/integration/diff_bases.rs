//! The base of the diff stays with the thread (#207, L199): the base the person chose in a thread,
//! with the branch picked, comes back after a restart, the setting `file_pane.default_diff_base`
//! holds only for new threads, and the drawer's choice (L155) compares with the
//! thread's base.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::PathBuf;

use gpui::TestAppContext;
use trama_app::diff_tab::base_menu;
use trama_app::thread_changes::BASE_UNRESOLVED;
use trama_core::ThreadId;
use trama_runtime::DiffBase;

use crate::changes_support::{
    base_of, changes, diff, files, git, kept_base, labels, pick_branch, press, repository, restart,
    review,
};
use crate::common::{Env, answer, open_thread, shows, until};
use crate::file_pane::{choose, write};

/// A repository on `main`, with `develop` one commit behind it and an uncommitted change.
fn branches(env: &Env) {
    let project = env.project();
    repository(&project, &[("a.txt", "a\n"), ("b.txt", "b\n")]);
    git(&project, &["branch", "develop"]);
    write(&project, "c.txt", "c\n");
    git(&project, &["add", "c.txt"]);
    git(&project, &["commit", "-q", "-m", "Second"]);
    write(&project, "a.txt", "aa\n");
}

fn thread(env: &Env, prompt: &str) -> ThreadId {
    env.server.reply(answer("Done."));
    env.answered(prompt)
}

#[gpui::test]
fn choosing_the_initial_base_explicitly_keeps_it(cx: &mut TestAppContext) {
    let env = Env::new();
    branches(&env);
    let thread = {
        let instance = env.runtime().instance();
        let mut db = trama_db::Db::open(&instance.database(), trama_core::SystemClock).unwrap();
        let checkout = db.open_workspace(&env.project()).unwrap().checkout;
        db.create_thread(checkout.id, Some("Legacy review on Branch"))
            .unwrap()
            .id
    };
    assert_eq!(kept_base(&env, thread), None);
    let (window, cx) = env.open(cx);
    review(&window, thread, cx);
    let tab = diff(&window, cx);
    let menu = cx.update(|window, cx| base_menu(tab.downgrade(), window, cx));
    choose(&menu, 0, cx);
    assert_eq!(kept_base(&env, thread), Some(DiffBase::default_branch()));
}

#[gpui::test]
fn each_thread_comes_back_on_the_base_chosen_in_it(cx: &mut TestAppContext) {
    let env = Env::new();
    branches(&env);
    let last_turn = thread(&env, "One");
    let develop = thread(&env, "Two");
    let cycled = thread(&env, "Three");
    let untouched = thread(&env, "Four");
    // After every turn: only this is a Last Turn change.
    write(&env.project(), "b.txt", "bb\n");
    let (window, cx) = env.open(cx);

    // "Branch", "Last Commit", "Last Turn".
    review(&window, last_turn, cx);
    let tab = diff(&window, cx);
    let menu = cx.update(|w, cx| base_menu(tab.downgrade(), w, cx));
    choose(&menu, 2, cx);
    until(cx, |cx| files(&window, cx) == [PathBuf::from("b.txt")]);

    review(&window, develop, cx);
    pick_branch(&window, "develop", cx);
    until(cx, |cx| files(&window, cx).len() == 3);

    // "Cycle Diff Base" (⌥⇥): Branch, Last Turn, then Last Commit.
    review(&window, cycled, cx);
    let focus = diff(&window, cx).read_with(cx, gpui::Focusable::focus_handle);
    cx.update(|window, cx| window.focus(&focus, cx));
    press(cx, "alt-tab");
    until(cx, |cx| base_of(&window, cx) == DiffBase::LastTurn);
    press(cx, "alt-tab");
    until(cx, |cx| {
        shows(cx, "diff-base-label-Since Last Commit".to_owned())
    });

    // The initial base is already part of the thread.
    review(&window, untouched, cx);
    until(cx, |cx| shows(cx, "diff-base-label-Since main".to_owned()));
    until(cx, |_| {
        kept_base(&env, cycled) == Some(DiffBase::LastCommit)
    });
    assert_eq!(kept_base(&env, untouched), Some(DiffBase::default_branch()));
    assert_eq!(kept_base(&env, last_turn), Some(DiffBase::LastTurn));

    // Changing the setting applies to a thread created after the change.
    std::fs::write(
        env.settings_file(),
        r#"{ "file_pane": { "default_diff_base": "last_turn" } }"#,
    )
    .unwrap();
    let new_thread = thread(&env, "Five");
    let (window, cx) = restart(&env, cx);

    review(&window, last_turn, cx);
    until(cx, |cx| {
        shows(cx, "diff-base-label-Since Last Turn".to_owned())
            && files(&window, cx) == [PathBuf::from("b.txt")]
    });
    review(&window, develop, cx);
    until(cx, |cx| {
        shows(cx, "diff-base-label-Since develop".to_owned()) && files(&window, cx).len() == 3
    });
    review(&window, cycled, cx);
    until(cx, |cx| {
        shows(cx, "diff-base-label-Since Last Commit".to_owned())
            && files(&window, cx) == [PathBuf::from("a.txt"), PathBuf::from("b.txt")]
    });
    review(&window, untouched, cx);
    until(cx, |cx| base_of(&window, cx) == DiffBase::default_branch());
    review(&window, new_thread, cx);
    until(cx, |cx| base_of(&window, cx) == DiffBase::LastTurn);
    assert_eq!(kept_base(&env, new_thread), Some(DiffBase::LastTurn));
}

#[gpui::test]
fn the_panel_follows_the_tab_and_the_drawer_compares_with_the_kept_base(cx: &mut TestAppContext) {
    let env = Env::new();
    let project = env.project();
    repository(&project, &[("a.txt", "a\n")]);
    // A change against the default branch, made before the turn: not the turn's.
    write(&project, "a.txt", "aa\n");
    let kept = thread(&env, "One");
    let runtime = env.runtime().clone();
    env.tokio
        .block_on(
            env.host
                .spawn(async move { runtime.set_thread_diff_base(kept, DiffBase::LastTurn).await }),
        )
        .unwrap()
        .unwrap();
    let (window, cx) = env.open(cx);
    open_thread(&window, kept, cx);

    // Without changes in the kept base, the drawer opens on the Project panel (L155).
    press(
        cx,
        if cfg!(target_os = "macos") {
            "cmd-r"
        } else {
            "ctrl-r"
        },
    );
    until(cx, |cx| {
        window.read_with(cx, |window, _| window.right_panel())
            == Some(trama_app::right_drawer::RightPanel::Project)
    });

    // The Changes panel and the diff tab show the same base: a choice in the tab moves the panel.
    cx.dispatch_action(trama_app::ToggleChangesPanel);
    until(cx, |cx| {
        shows(cx, "diff-tab".to_owned()) && base_of(&window, cx) == DiffBase::LastTurn
    });
    assert_eq!(labels(&window, cx), Vec::<String>::new());
    let tab = diff(&window, cx);
    let menu = cx.update(|w, cx| base_menu(tab.downgrade(), w, cx));
    choose(&menu, 1, cx);
    until(cx, |cx| labels(&window, cx) == ["a.txt"]);
    until(cx, |_| kept_base(&env, kept) == Some(DiffBase::LastCommit));
}

#[gpui::test]
fn a_kept_branch_that_is_gone_shows_the_references_error_and_stays_kept(cx: &mut TestAppContext) {
    let env = Env::new();
    branches(&env);
    let picked = thread(&env, "One");
    let (window, cx) = env.open(cx);
    review(&window, picked, cx);
    pick_branch(&window, "develop", cx);
    until(cx, |cx| files(&window, cx).len() == 2);
    let base = base_of(&window, cx);
    until(cx, |_| kept_base(&env, picked).as_ref() == Some(&base));

    git(&env.project(), &["branch", "-D", "develop"]);
    let (window, cx) = restart(&env, cx);
    review(&window, picked, cx);

    until(cx, |cx| shows(cx, format!("diff-state-{BASE_UNRESOLVED}")));
    assert!(shows(cx, "diff-base-selector-trigger".to_owned()));
    assert_eq!(base_of(&window, cx), base);
    assert_eq!(kept_base(&env, picked), Some(base));
    assert!(changes(&window, cx).is_some());
}
