//! The Merge button (#153, L06), in the GPUI test context: its menu runs the skill Trama ships and
//! offers "Create Merge Skill" when the thread has no land skill, lists the land skills of the
//! project when it has them, opens the land thread, and the thread it came from shows the
//! `<land-result>` the land thread sent back, in its transcript and in its sidebar row.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext};
use trama_app::thread_store::MergeSkills;
use trama_app::{ThreadView, TramaWindow};
use trama_core::ThreadId;

use crate::common::{Env, answer, bounds, shows, until};

fn click(cx: &mut VisualTestContext, selector: &str) {
    until(cx, |cx| shows(cx, selector.to_owned()));
    let at = bounds(cx, selector.to_owned()).center();
    cx.simulate_click(at, Modifiers::none());
}

fn open_thread(
    window: &Entity<TramaWindow>,
    thread: ThreadId,
    cx: &mut VisualTestContext,
) -> Entity<ThreadView> {
    click(cx, &format!("thread-{thread}"));
    until(cx, |cx| {
        window.read_with(cx, |window, cx| {
            window.thread_view().is_some_and(|view| {
                let store = view.read(cx).store().read(cx);
                store.thread() == thread
                    && store.loaded()
                    && matches!(store.merge_skills(), MergeSkills::Found(_))
            })
        })
    });
    window.read_with(cx, |window, _| window.thread_view().cloned().unwrap())
}

/// The thread the window opens once it is another than `origin`, after its first turn ended.
fn opened_fork(
    window: &Entity<TramaWindow>,
    origin: ThreadId,
    cx: &mut VisualTestContext,
) -> Entity<ThreadView> {
    until(cx, |cx| {
        window.read_with(cx, |window, cx| {
            window.thread_view().is_some_and(|view| {
                let store = view.read(cx).store().read(cx);
                store.thread() != origin && store.loaded() && !store.is_running()
            })
        })
    });
    window.read_with(cx, |window, _| window.thread_view().cloned().unwrap())
}

fn document(view: &Entity<ThreadView>, cx: &VisualTestContext) -> String {
    view.read_with(cx, |view, _| view.document().text.clone())
}

#[gpui::test]
fn without_a_land_skill_merge_runs_the_built_in_one_and_the_parent_shows_the_result(
    cx: &mut TestAppContext,
) {
    let env = Env::new();
    let personal = env.project().join("personal-skills");
    let ship = personal.join("ship");
    std::fs::create_dir_all(&ship).unwrap();
    std::fs::write(
        ship.join("SKILL.md"),
        "---\nname: ship\nmetadata:\n  trama-action: land\n---\nPersonal workflow.\n",
    )
    .unwrap();
    std::fs::write(
        env.settings_file(),
        serde_json::json!({ "skills": { "directories": [personal] } }).to_string(),
    )
    .unwrap();
    env.server.reply(answer("Changed."));
    let origin = env.answered("Change the file");
    env.server.reply(answer(
        "Landed.\n<land-result outcome=\"landed\" target=\"main\" commit=\"abc1234\" \
         ci-status=\"passed\" />",
    ));
    let (window, cx) = env.open(cx);
    open_thread(&window, origin, cx);

    click(cx, "open-land-menu");
    until(cx, |cx| {
        shows(cx, "land-menu-create-merge-skill".to_owned())
    });
    assert!(shows(cx, "land-menu-skill-ship".to_owned()));
    click(cx, "land-menu-skill-trama-land");

    let fork = opened_fork(&window, origin, cx);
    until(cx, |cx| document(&fork, cx).contains("Landed."));
    assert!(document(&fork, cx).contains("trama-land"));
    let forked = fork.read_with(cx, |view, cx| view.store().read(cx).thread());
    // A merge thread has no Merge of its own (#160), as no Start Review.
    until(cx, |cx| {
        window.read_with(cx, |window, cx| {
            window
                .sidebar()
                .read(cx)
                .listed_thread(forked)
                .is_some_and(|row| row.kind.is_some())
        })
    });
    until(cx, |cx| !shows(cx, "open-land-menu".to_owned()));
    assert_eq!(env.summary(forked).parent, Some(origin));

    until(cx, |cx| {
        shows(cx, format!("thread-land-result-{origin}-merged"))
    });
    let view = open_thread(&window, origin, cx);
    until(cx, |cx| shows(cx, "land-result-merged".to_owned()));
    assert!(
        document(&view, cx).ends_with("Merged changes into main · abc1234 · CI passed"),
        "{}",
        document(&view, cx)
    );
}

#[gpui::test]
fn merge_lists_the_land_skills_of_the_project(cx: &mut TestAppContext) {
    let env = Env::new();
    let skill = env.project().join(".trama/skills/ship");
    std::fs::create_dir_all(&skill).unwrap();
    std::fs::write(
        skill.join("SKILL.md"),
        "---\nname: ship\ndescription: Ships\nmetadata:\n  trama-action: land\n---\nShip it.\n",
    )
    .unwrap();
    env.server.reply(answer("Changed."));
    let origin = env.answered("Change the file");
    env.server.reply(answer(
        "The checks failed.\n<land-result outcome=\"failed\" target=\"main\" ci-status=\"failed\" />",
    ));
    let (window, cx) = env.open(cx);
    open_thread(&window, origin, cx);

    click(cx, "open-land-menu");
    until(cx, |cx| shows(cx, "land-menu-skill-ship".to_owned()));
    assert!(!shows(cx, "land-menu-create-merge-skill".to_owned()));
    assert!(!shows(cx, "land-menu-skill-trama-land".to_owned()));
    click(cx, "land-menu-skill-ship");

    let fork = opened_fork(&window, origin, cx);
    assert!(document(&fork, cx).contains("Ship it."));
    until(cx, |cx| {
        shows(cx, format!("thread-land-result-{origin}-failed"))
    });
    let view = open_thread(&window, origin, cx);
    until(cx, |cx| shows(cx, "land-result-failed".to_owned()));
    let shown = document(&view, cx);
    assert!(
        shown.ends_with("Merge Failed · main · CI failed · The checks failed."),
        "{shown}"
    );
    assert!(
        !shown.contains("Merged changes into"),
        "a land that did not reach main never says it merged (L60)"
    );
}

#[gpui::test]
fn create_merge_skill_opens_a_fork_that_asks_for_the_skill(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("Changed."));
    let origin = env.answered("Change the file");
    env.server.reply(answer("How should the skill work?"));
    let (window, cx) = env.open(cx);
    open_thread(&window, origin, cx);

    click(cx, "open-land-menu");
    click(cx, "land-menu-create-merge-skill");

    let fork = opened_fork(&window, origin, cx);
    until(cx, |cx| {
        document(&fork, cx).contains("How should the skill work?")
    });
    assert!(document(&fork, cx).contains("Help me create a merge skill for this project."));

    // A merge thread offers no Start Review (L48), as it offers no Merge: the reference's
    // `can_start_review_or_land`.
    until(cx, |cx| {
        fork.read_with(cx, |view, cx| view.store().read(cx).place().is_some())
    });
    fork.update_in(cx, |view, _, cx| {
        view.open_thread_menu(0, gpui::point(gpui::px(200.), gpui::px(120.)), cx);
    });
    until(cx, |cx| {
        shows(cx, "thread-menu-create-inline-terminal".to_owned())
    });
    assert!(!shows(cx, "thread-menu-start-review".to_owned()));
}

#[gpui::test]
fn merge_waits_for_the_draft_to_be_sent(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("Changed."));
    let origin = env.answered("Change the file");
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, origin, cx);
    cx.simulate_input("not sent yet");

    click(cx, "open-land-menu");

    until(cx, |cx| shows(cx, "land-menu-blocked".to_owned()));
    assert!(!shows(cx, "land-menu-skill-trama-land".to_owned()));
    view.update(cx, |view, cx| view.run_merge(None, cx));
    let error = view.read_with(cx, |view, cx| {
        view.store().read(cx).error().map(str::to_owned)
    });
    assert_eq!(
        error.as_deref(),
        Some(trama_app::thread_view::SUBMIT_DRAFT_FIRST)
    );
}

#[gpui::test]
fn a_failed_search_offers_retry_finding_merge_skills(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("Changed."));
    let origin = env.answered("Change the file");
    std::fs::write(
        env.settings_file(),
        serde_json::json!({ "skills": { "directories": 5 } }).to_string(),
    )
    .unwrap();
    let (window, cx) = env.open(cx);
    click(cx, &format!("thread-{origin}"));
    until(cx, |cx| {
        window.read_with(cx, |window, cx| {
            window.thread_view().is_some_and(|view| {
                matches!(
                    view.read(cx).store().read(cx).merge_skills(),
                    MergeSkills::Failed(_)
                )
            })
        })
    });

    click(cx, "open-land-menu");
    until(cx, |cx| shows(cx, "land-menu-failed".to_owned()));
    std::fs::write(env.settings_file(), "{}").unwrap();
    click(cx, "land-menu-retry");

    click(cx, "open-land-menu");
    until(cx, |cx| {
        shows(cx, "land-menu-create-merge-skill".to_owned())
    });
}
