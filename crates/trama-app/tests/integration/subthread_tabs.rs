//! The subthread in a tab of the file pane (#210, L150): the card of a subagent opens its thread
//! in a tab beside the parent, ⌥⇧↩ too, and the modifier or ⌥↩ open it as the primary thread. The
//! tab shows the child's transcript and composer, live, and "Open as Primary" takes it to the
//! main thread.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use gpui::{Entity, Focusable as _, TestAppContext, VisualTestContext};
use std::{cell::Cell, rc::Rc};
use trama_app::thread_store::{OpenSubthread, ThreadStoreEvent};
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

    until(cx, |cx| shows(cx, "open-as-primary".to_owned()));
    tab.update_in(cx, |view, window, cx| {
        view.set_draft("Follow up", window, cx);
    });
    click(cx, "open-as-primary".to_owned());

    until(cx, |cx| primary(&window, cx) == Some(child));
    let main = window.read_with(cx, |window, _| window.thread_view().cloned().unwrap());
    assert_eq!(main.read_with(cx, ThreadView::draft_text), "Follow up");
    open_thread(&window, parent, cx);
    assert_eq!(tab_thread(&window, cx), Some(child));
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
fn archiving_a_subthread_closes_its_tabs_even_when_its_parent_is_not_open(cx: &mut TestAppContext) {
    let env = Env::new();
    let (parent, child) = spawned(&env, completed());
    let other = env.without_project();
    let (window, cx) = env.open(cx);
    open_thread(&window, parent, cx);
    until(cx, |cx| shows(cx, format!("subagent-activity-{child}")));
    click(cx, format!("subagent-activity-{child}"));
    until(cx, |cx| tab_thread(&window, cx) == Some(child));
    let pane = window.read_with(cx, |window, _| window.file_pane().cloned().unwrap());
    pane.update_in(cx, |pane, window, cx| {
        pane.split_tab(
            pane.active_leaf(),
            0,
            trama_app::pane_layout::Direction::Right,
            window,
            cx,
        );
    });
    assert_eq!(subthread_tab_count(&window, cx), 2);

    let view = open_thread(&window, other, cx);
    env.tokio
        .block_on(env.runtime().archive_thread(child))
        .unwrap();
    until(cx, |cx| {
        window.read_with(cx, |window, cx| {
            window
                .sidebar()
                .read(cx)
                .data()
                .archived
                .iter()
                .any(|row| row.id == child)
        })
    });

    assert_eq!(
        pane.read_with(cx, |pane, _| pane.subthread_tabs().count()),
        0
    );
    assert!(cx.update(|window, cx| view.read(cx).editor().focus_handle(cx).is_focused(window)));
    open_thread(&window, parent, cx);
    assert_eq!(subthread_tab_count(&window, cx), 0);
}

#[gpui::test]
fn deleting_a_subthread_closes_its_tab_and_ignores_a_stale_open_request(cx: &mut TestAppContext) {
    let env = Env::new();
    let (parent, child) = spawned(&env, completed());
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, parent, cx);
    let card = format!("subagent-activity-{child}");
    until(cx, |cx| shows(cx, card.clone()));
    click(cx, card.clone());
    until(cx, |cx| tab_thread(&window, cx) == Some(child));

    env.tokio
        .block_on(env.runtime().delete_thread(child))
        .unwrap();
    until(cx, |cx| {
        window.read_with(cx, |window, cx| {
            window.sidebar().read(cx).data().any_thread(child).is_none()
        })
    });
    assert_eq!(subthread_tab_count(&window, cx), 0);

    view.update_in(cx, |view, _, cx| {
        view.open_subagent(trama_app::transcript::SubagentKey::Thread(child), true, cx);
    });
    until(cx, |cx| {
        view.read_with(cx, |view, cx| view.store().read(cx).error().is_some())
    });
    assert_eq!(subthread_tab_count(&window, cx), 0);
}

#[gpui::test]
fn closing_the_last_tab_drops_its_view_and_reopening_it_restores_the_draft(
    cx: &mut TestAppContext,
) {
    let env = Env::new();
    let (parent, child) = spawned(&env, completed());
    let (window, cx) = env.open(cx);
    open_thread(&window, parent, cx);
    let card = format!("subagent-activity-{child}");
    until(cx, |cx| shows(cx, card.clone()));
    click(cx, card.clone());
    until(cx, |cx| tab_thread(&window, cx) == Some(child));
    let view = tab_view(&window, cx);
    view.update_in(cx, |view, window, cx| {
        view.set_draft("Continue the audit", window, cx);
    });
    let dropped_view = view.downgrade();
    drop(view);

    cx.simulate_keystrokes("cmd-w");
    until(cx, |cx| subthread_tab_count(&window, cx) == 0);
    assert!(dropped_view.upgrade().is_none());
    until(cx, |cx| shows(cx, card.clone()));
    click(cx, card);
    until(cx, |cx| tab_thread(&window, cx) == Some(child));
    assert_eq!(
        tab_view(&window, cx).read_with(cx, ThreadView::draft_text),
        "Continue the audit"
    );
}

#[gpui::test]
fn a_deferred_tab_opens_in_the_originating_panel_without_stealing_focus(cx: &mut TestAppContext) {
    let env = Env::new();
    let (parent, child) = spawned(&env, completed());
    let other = env.without_project();
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, parent, cx);
    let sidebar = window.read_with(cx, |window, _| window.sidebar().clone());
    cx.update(|_, cx| {
        let store = view.read(cx).store().clone();
        store.update(cx, |_, cx| {
            cx.emit(ThreadStoreEvent::OpenInTab(OpenSubthread {
                thread: child,
                attached_parent: None,
            }));
        });
        sidebar.update(cx, |sidebar, cx| sidebar.select(other, cx));
    });
    until(cx, |cx| primary(&window, cx) == Some(other));
    assert_eq!(subthread_tab_count(&window, cx), 0);
    open_thread(&window, parent, cx);
    until(cx, |cx| tab_thread(&window, cx) == Some(child));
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

    // Reopen the existing tab after another item took its place in the pane.
    let root = env.project();
    std::fs::write(root.join("notes.txt"), "Other tab").unwrap();
    let pane = window.read_with(cx, |window, _| window.file_pane().cloned().unwrap());
    pane.update_in(cx, |pane, window, cx| {
        pane.open(
            trama_app::file_tab::FileRef::local(root, "notes.txt".into()),
            None,
            window,
            cx,
        );
    });
    assert_eq!(tab_thread(&window, cx), None);
    click(cx, format!("subagent-activity-{child}"));
    until(cx, |cx| tab_thread(&window, cx) == Some(child));
    assert_eq!(subthread_tab_count(&window, cx), 1);
    assert_eq!(tab_thread(&window, cx), Some(child));

    click_as_primary(cx, format!("subagent-activity-{child}"));

    until(cx, |cx| primary(&window, cx) == Some(child));
}

#[gpui::test]
fn the_native_subthread_tab_can_send_and_promote_with_distinct_keys(cx: &mut TestAppContext) {
    let env = Env::new();
    let (parent, child) = spawned(&env, completed());
    env.server.reply(crate::common::answer("I received it."));
    env.server.side(
        crate::common::server::is_title_request,
        crate::common::answer("Audit retries"),
    );
    let (window, cx) = env.open(cx);
    open_thread(&window, parent, cx);
    until(cx, |cx| shows(cx, format!("subagent-activity-{child}")));
    click(cx, format!("subagent-activity-{child}"));
    until(cx, |cx| tab_thread(&window, cx) == Some(child));
    let tab = tab_view(&window, cx);
    until(cx, |cx| {
        tab.read_with(cx, |view, cx| view.store().read(cx).loaded())
    });

    tab.update_in(cx, |view, window, cx| {
        view.set_draft("Send this to the child", window, cx);
    });
    assert!(cx.update(|window, cx| tab.read(cx).editor().focus_handle(cx).is_focused(window)));
    assert!(tab.read_with(cx, |view, _| view.sends_with_modifier()));
    cx.simulate_keystrokes("cmd-enter");
    until(cx, |cx| document(&tab, cx).contains("I received it."));
    assert!(tab.read_with(cx, ThreadView::draft_text).is_empty());
    assert_eq!(primary(&window, cx), Some(parent));

    cx.simulate_keystrokes("cmd-alt-enter");
    until(cx, |cx| primary(&window, cx) == Some(child));
}

#[gpui::test]
fn the_tab_follows_the_subthread_while_it_runs(cx: &mut TestAppContext) {
    let env = Env::new();
    let release = std::sync::Arc::new(tokio::sync::Notify::new());
    let mut reply = crate::common::hanging("Looking at the retries");
    reply.body.insert(
        0,
        crate::common::server::Piece::Wait(std::sync::Arc::clone(&release)),
    );
    env.server.side(
        |request| {
            crate::common::server::is_title_request(request)
                || String::from_utf8_lossy(&request.body).contains("## Subthread")
        },
        reply,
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

    until(cx, |cx| shows(cx, format!("subagent-activity-{child}")));
    click(cx, format!("subagent-activity-{child}"));
    until(cx, |cx| tab_thread(&window, cx) == Some(child));
    let tab = tab_view(&window, cx);
    until(cx, |cx| {
        tab.read_with(cx, |view, cx| view.store().read(cx).loaded())
    });
    until(cx, |cx| shows(cx, format!("stop-subagent-tab-{child}")));
    assert!(!document(&tab, cx).contains("Looking at the retries"));

    until(cx, |cx| {
        release.notify_waiters();
        document(&tab, cx).contains("Looking at the retries")
    });
    assert_eq!(primary(&window, cx), Some(parent));

    click(cx, format!("stop-subagent-tab-{child}"));

    until(cx, |cx| {
        shows(cx, format!("subagent-state-{child}-stopped"))
    });
    until(cx, |cx| !shows(cx, format!("stop-subagent-tab-{child}")));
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
fn an_archived_external_subagent_is_read_only_and_cmd_enter_promotes_it(cx: &mut TestAppContext) {
    let env = Env::new();
    let family = family(&env);
    env.tokio
        .block_on(env.runtime().archive_thread(family.done))
        .unwrap();
    let (window, cx) = env.open(cx);
    open_thread(&window, family.parent, cx);
    let card = "subagent-activity-done-1".to_owned();
    until(cx, |cx| shows(cx, card.clone()));
    click(cx, card);
    until(cx, |cx| shows(cx, "subagent-read-only".to_owned()));
    assert_eq!(tab_thread(&window, cx), Some(family.done));
    cx.simulate_keystrokes("cmd-enter");
    until(cx, |cx| primary(&window, cx) == Some(family.done));
}

#[gpui::test]
fn a_tab_requested_before_the_sidebar_lists_an_external_child_is_read_only(
    cx: &mut TestAppContext,
) {
    let env = Env::new();
    let family = family(&env);
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, family.parent, cx);
    let mut db = crate::native_subagents::db(&env);
    let session = trama_core::external::SessionId::new("new-child");
    let version = db.thread(family.parent).unwrap().mutation_version;
    let child = db
        .child_thread(family.parent, &session, version)
        .unwrap()
        .id;

    assert!(window.read_with(cx, |window, cx| {
        window.sidebar().read(cx).data().any_thread(child).is_none()
    }));
    let requested = Rc::new(Cell::new(None));
    let _resolved = cx.update(|_, cx| {
        let requested = Rc::clone(&requested);
        let store = view.read(cx).store().clone();
        cx.subscribe(&store, move |_, event, _| {
            if let ThreadStoreEvent::OpenInTab(subthread) = event {
                requested.set(Some(*subthread));
            }
        })
    });
    view.update_in(cx, |view, _, cx| {
        view.open_subagent(
            trama_app::transcript::SubagentKey::Session(session),
            true,
            cx,
        );
    });

    until(cx, |cx| tab_thread(&window, cx) == Some(child));
    assert_eq!(
        requested.get(),
        Some(OpenSubthread {
            thread: child,
            attached_parent: Some(family.parent)
        })
    );
    until(cx, |cx| shows(cx, "subagent-read-only".to_owned()));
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
    first.update_in(cx, |view, window, cx| {
        view.set_draft("First draft", window, cx);
    });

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
    assert_eq!(second.read_with(cx, ThreadView::draft_text), "First draft");
    second.update_in(cx, |view, window, cx| {
        view.set_draft("Second draft", window, cx);
    });
    assert_eq!(first.read_with(cx, ThreadView::draft_text), "Second draft");
    assert!(
        first
            .read_with(cx, ThreadView::transcript_text)
            .ends_with("Second draft")
    );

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
    cx.simulate_keystrokes("alt-enter");
    until(cx, |cx| primary(&window, cx) == Some(child));
}
