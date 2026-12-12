//! The subthread in a tab of the file pane (#210, L150): the card of a subagent opens its thread
//! in a tab beside the parent, ⌥⇧↩ too, and the modifier or ⌥↩ open it as the primary thread. The
//! tab shows the child's transcript and composer, live, and "Open as Primary" takes it to the
//! main thread.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use gpui::{Entity, Focusable as _, TestAppContext, VisualTestContext};
use trama_app::{ThreadView, TramaWindow};
use trama_core::{StopReason, ThreadId, TurnState};

use crate::common::{Env, document, open_thread, shows, until};
use crate::native_subagents::{TITLE, calling, click, spawned, until_child};
use crate::subagents::{click_as_primary, family};

const fn completed() -> TurnState {
    TurnState::Completed {
        stop: StopReason::EndTurn,
    }
}

/// The thread the main column shows.
fn primary(window: &Entity<TramaWindow>, cx: &VisualTestContext) -> Option<ThreadId> {
    window.read_with(cx, |window, cx| {
        window
            .thread_view()
            .map(|view| view.read(cx).store().read(cx).thread())
    })
}

/// The thread the active tab of the file pane shows, when it shows one.
fn tab_thread(window: &Entity<TramaWindow>, cx: &VisualTestContext) -> Option<ThreadId> {
    window.read_with(cx, |window, cx| {
        let pane = window.file_pane()?.read(cx);
        let tab = pane.active_item()?.subthread()?;
        Some(tab.read(cx).thread())
    })
}

/// The view of the thread in the active tab of the file pane.
fn tab_view(window: &Entity<TramaWindow>, cx: &VisualTestContext) -> Entity<ThreadView> {
    window.read_with(cx, |window, cx| {
        let pane = window.file_pane().unwrap().read(cx);
        let tab = pane.active_item().unwrap().subthread().unwrap();
        tab.read(cx).view().clone()
    })
}

/// Puts the parent's caret on the line of the subagent's card.
fn caret_on_card(view: &Entity<ThreadView>, cx: &mut VisualTestContext) {
    let card = view.read_with(cx, |view, _| {
        view.document().text.find(TITLE).expect("the card's line")
    });
    view.update_in(cx, |view, window, cx| view.move_caret_to(card, window, cx));
}

#[gpui::test]
fn alt_shift_enter_opens_the_subagent_in_a_tab_and_open_as_primary_takes_it_to_the_main_thread(
    cx: &mut TestAppContext,
) {
    let env = Env::new();
    let (parent, child) = spawned(&env, completed());
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, parent, cx);
    until(cx, |cx| shows(cx, format!("subagent-activity-{child}")));

    caret_on_card(&view, cx);
    cx.simulate_keystrokes("alt-shift-enter");

    until(cx, |cx| tab_thread(&window, cx) == Some(child));
    assert_eq!(
        primary(&window, cx),
        Some(parent),
        "the parent stays the main thread"
    );
    until(cx, |cx| shows(cx, format!("file-tab-subthread-{child}")));
    let tab = tab_view(&window, cx);
    until(cx, |cx| {
        tab.read_with(cx, |view, cx| view.store().read(cx).loaded())
    });
    assert!(
        !shows(cx, "subagent-read-only".to_owned()),
        "the tab's composer takes the person's prompts to the native subagent"
    );

    click(cx, "open-as-primary".to_owned());

    until(cx, |cx| primary(&window, cx) == Some(child));
    assert_eq!(tab_thread(&window, cx), None, "the tab leaves the pane");
    drop((view, tab));
}

/// How many tabs of the file pane show a subthread.
fn subthread_tab_count(window: &Entity<TramaWindow>, cx: &VisualTestContext) -> usize {
    window.read_with(cx, |window, cx| {
        window
            .file_pane()
            .map_or(0, |pane| pane.read(cx).subthread_tabs().count())
    })
}

#[gpui::test]
fn a_click_on_the_card_opens_the_subagent_in_a_tab_and_a_secondary_click_as_the_primary_thread(
    cx: &mut TestAppContext,
) {
    let env = Env::new();
    let (parent, child) = spawned(&env, completed());
    let (window, cx) = env.open(cx);
    open_thread(&window, parent, cx);
    until(cx, |cx| shows(cx, format!("subagent-activity-{child}")));

    click(cx, format!("subagent-activity-{child}"));

    until(cx, |cx| tab_thread(&window, cx) == Some(child));
    assert_eq!(primary(&window, cx), Some(parent));
    until(cx, |cx| shows(cx, "subthread-tab-header".to_owned()));

    // Again, the tab that has it comes back, without another.
    click(cx, format!("subagent-activity-{child}"));
    assert_eq!(subthread_tab_count(&window, cx), 1);
    assert_eq!(tab_thread(&window, cx), Some(child));

    click_as_primary(cx, format!("subagent-activity-{child}"));

    until(cx, |cx| primary(&window, cx) == Some(child));
}

#[gpui::test]
fn cmd_enter_in_the_tab_opens_the_subthread_as_the_primary_thread(cx: &mut TestAppContext) {
    let env = Env::new();
    let (parent, child) = spawned(&env, completed());
    let (window, cx) = env.open(cx);
    open_thread(&window, parent, cx);
    until(cx, |cx| shows(cx, format!("subagent-activity-{child}")));
    click(cx, format!("subagent-activity-{child}"));
    until(cx, |cx| tab_thread(&window, cx) == Some(child));
    let tab = tab_view(&window, cx);
    until(cx, |cx| {
        tab.read_with(cx, |view, cx| view.store().read(cx).loaded())
    });

    // Outside the thread's editor, whose ⌘↩ sends, ⌘↩ is the tab's.
    let focus = window.read_with(cx, |window, cx| {
        let pane = window.file_pane().unwrap().read(cx);
        let tab = pane.active_item().unwrap().subthread().unwrap();
        tab.read(cx).header_focus_handle().clone()
    });
    cx.update(|window, cx| window.focus(&focus, cx));
    cx.simulate_keystrokes("cmd-enter");

    until(cx, |cx| primary(&window, cx) == Some(child));
    assert_eq!(
        subthread_tab_count(&window, cx),
        0,
        "the tab leaves the pane"
    );
    drop(tab);
}

#[gpui::test]
fn the_tab_follows_the_subthread_while_it_runs(cx: &mut TestAppContext) {
    let env = Env::new();
    // The child's turn streams and hangs until it is stopped; the titles wait aside.
    env.server.side(
        |request| {
            crate::common::server::is_title_request(request)
                || String::from_utf8_lossy(&request.body).contains("## Subthread")
        },
        crate::common::hanging("Looking at the retries"),
    );
    env.server.reply(calling(
        "spawn_subthread",
        &serde_json::json!({ "prompt": "Audit the retry handling.", "title": TITLE }),
    ));
    env.server.reply(crate::common::answer("Delegated."));
    env.server.reply(crate::common::answer("Noted."));
    let parent = env.answered("Audit the retries");
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, parent, cx);
    let child = until_child(&view, cx);

    click(cx, format!("subagent-activity-{child}"));
    until(cx, |cx| tab_thread(&window, cx) == Some(child));
    let tab = tab_view(&window, cx);

    until(cx, |cx| {
        document(&tab, cx).contains("Looking at the retries")
    });
    assert_eq!(primary(&window, cx), Some(parent));
    until(cx, |cx| {
        cx.executor()
            .advance_clock(trama_app::sidebar::REREAD_INTERVAL);
        shows(cx, format!("stop-subagent-tab-{child}"))
    });

    click(cx, format!("stop-subagent-tab-{child}"));

    until(cx, |cx| {
        shows(cx, format!("subagent-state-{child}-stopped"))
    });
    until(cx, |cx| {
        cx.executor()
            .advance_clock(trama_app::sidebar::REREAD_INTERVAL);
        !shows(cx, format!("stop-subagent-tab-{child}"))
    });
    drop((view, tab));
}

#[gpui::test]
fn the_card_of_an_external_agent_s_subagent_opens_its_thread_in_a_tab_with_the_way_back(
    cx: &mut TestAppContext,
) {
    let env = Env::new();
    let family = family(&env);
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, family.parent, cx);
    until(cx, |cx| shows(cx, "subagent-activity-done-1".to_owned()));

    click(cx, "subagent-activity-done-1".to_owned());

    until(cx, |cx| tab_thread(&window, cx) == Some(family.done));
    assert_eq!(primary(&window, cx), Some(family.parent));
    until(cx, |cx| shows(cx, "open-parent-thread".to_owned()));
    assert!(
        shows(cx, "subagent-read-only".to_owned()),
        "the external agent runs its subagent, also in a tab"
    );

    click(cx, "open-parent-thread".to_owned());

    assert_eq!(primary(&window, cx), Some(family.parent));
    let focused =
        cx.update(|window, cx| view.read(cx).editor().focus_handle(cx).is_focused(window));
    assert!(focused, "the way back goes to the parent beside the tab");
}

#[gpui::test]
fn the_tab_splits_into_another_view_of_the_subthread_and_stays_while_another_thread_opens(
    cx: &mut TestAppContext,
) {
    let env = Env::new();
    let (parent, child) = spawned(&env, completed());
    env.server.reply(crate::common::answer("Other."));
    let other = env.answered("Something else");
    let (window, cx) = env.open(cx);
    open_thread(&window, parent, cx);
    until(cx, |cx| shows(cx, format!("subagent-activity-{child}")));
    click(cx, format!("subagent-activity-{child}"));
    until(cx, |cx| tab_thread(&window, cx) == Some(child));
    let first = tab_view(&window, cx);

    let pane = window.read_with(cx, |window, _| window.file_pane().cloned().unwrap());
    pane.update_in(cx, |pane, window, cx| {
        let leaf = pane.active_leaf();
        pane.split_tab(
            leaf,
            0,
            trama_app::pane_layout::Direction::Right,
            window,
            cx,
        );
    });

    assert_eq!(pane.read_with(cx, |pane, _| pane.leaves().len()), 2);
    assert_eq!(subthread_tab_count(&window, cx), 2);
    let second = tab_view(&window, cx);
    assert_ne!(first, second, "the split shows another view");
    let same_store = cx.update(|_, cx| first.read(cx).store() == second.read(cx).store());
    assert!(same_store, "both views follow the one thread");

    open_thread(&window, other, cx);
    let back = open_thread(&window, parent, cx);
    assert_eq!(
        subthread_tab_count(&window, cx),
        2,
        "the parent's tabs stay"
    );
    let kept = cx.update(|_, cx| {
        let window = window.read(cx);
        window.file_pane().is_some_and(|pane| {
            pane.read(cx)
                .subthread_tabs()
                .all(|tab| tab.read(cx).view().read(cx).store() == first.read(cx).store())
        })
    });
    assert!(kept, "the window keeps the subthread's store for its tabs");
    drop((first, second, back));
}

#[gpui::test]
fn the_tab_reads_the_subthread_again_when_another_process_changes_it(cx: &mut TestAppContext) {
    let env = Env::new();
    let (parent, child) = spawned(&env, completed());
    let (window, cx) = env.open(cx);
    open_thread(&window, parent, cx);
    until(cx, |cx| shows(cx, format!("subagent-activity-{child}")));
    click(cx, format!("subagent-activity-{child}"));
    until(cx, |cx| tab_thread(&window, cx) == Some(child));
    let tab = tab_view(&window, cx);
    until(cx, |cx| {
        tab.read_with(cx, |view, cx| view.store().read(cx).loaded())
    });

    // A different database connection writes a turn of the child without an instance event.
    let mut db = crate::native_subagents::db(&env);
    let model = trama_core::ModelRef::new("anthropic", "claude-opus-5-5");
    let version = db.thread(child).unwrap().mutation_version;
    let turn = db.start_child_turn(child, &model, version).unwrap();
    let version = db.thread(child).unwrap().mutation_version;
    db.append_message(
        turn.id,
        trama_core::Role::Assistant,
        vec![trama_core::ContentBlock::Text {
            text: "Every retry backs off now.".to_owned(),
        }],
        version,
    )
    .unwrap();
    let version = db.thread(child).unwrap().mutation_version;
    db.close_turn(turn.id, None, completed(), None, version)
        .unwrap();

    until(cx, |cx| {
        cx.executor()
            .advance_clock(trama_app::sidebar::REREAD_INTERVAL);
        document(&tab, cx).contains("Every retry backs off now.")
    });
    assert_eq!(primary(&window, cx), Some(parent));
}

#[gpui::test]
fn the_subagent_actions_act_on_the_card_at_the_caret_and_leave_other_lines_alone(
    cx: &mut TestAppContext,
) {
    let env = Env::new();
    let (parent, child) = spawned(&env, completed());
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, parent, cx);
    until(cx, |cx| shows(cx, format!("subagent-activity-{child}")));

    // Off the card, the actions do nothing.
    view.update_in(cx, |view, window, cx| view.move_caret_to(0, window, cx));
    cx.dispatch_action(trama_app::OpenSubagentInTab);
    cx.dispatch_action(trama_app::OpenSubagentAsPrimary);
    assert_eq!(subthread_tab_count(&window, cx), 0);
    assert_eq!(primary(&window, cx), Some(parent));

    caret_on_card(&view, cx);
    cx.dispatch_action(trama_app::OpenSubagentInTab);
    until(cx, |cx| tab_thread(&window, cx) == Some(child));
    let described = window.read_with(cx, |window, cx| {
        let pane = window.file_pane().unwrap().read(cx);
        let tab = pane.active_item().unwrap().subthread().unwrap();
        format!("{:?}", tab.read(cx))
    });
    assert!(described.contains("SubthreadTab") && described.contains(TITLE));

    // The tab took the focus; back in the parent, ⌥↩'s action opens the card as primary.
    let focus = cx.update(|_, cx| view.read(cx).editor().focus_handle(cx));
    cx.update(|window, cx| window.focus(&focus, cx));
    caret_on_card(&view, cx);
    cx.dispatch_action(trama_app::OpenSubagentAsPrimary);
    until(cx, |cx| primary(&window, cx) == Some(child));
}
