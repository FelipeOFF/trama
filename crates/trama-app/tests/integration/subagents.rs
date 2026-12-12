//! The subagents in the interface (#169), as the reference's `render_attached_subagent_item`,
//! `parent-thread-navigation`, `subagent-activity` and `bottom-bar-subagents-list`: the row of
//! each subagent below its parent, its thread opened read-only with the way back, the card of
//! each subagent in the parent's transcript and the list of them in the bottom bar.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;

use gpui::{Entity, Modifiers, MouseButton, TestAppContext, VisualTestContext};
use serde_json::json;
use tokio::sync::Notify;
use trama_app::thread_store::{
    SUBAGENT_CANT_CONTINUE, SUBAGENT_CANT_FORK, SUBAGENT_CANT_REVERT, SUBAGENT_NOT_RUNNING,
};
use trama_app::transcript::{SubagentKey, SubagentState, card_state};
use trama_app::{ThreadView, TramaWindow};
use trama_core::external::{
    ExternalBlock, ExternalContent, ExternalMessage, MessageKind, SessionId, SessionMessage,
    SessionState, Subagent,
};
use trama_core::{ContentBlock, ModelRef, Role, StopReason, ThreadId, TurnState};
use trama_db::Db;
use trama_runtime::ModelSpec;

use crate::common::agent::{FakeAgent, turn_steps};
use crate::common::{Env, Piece, answer, anthropic, bounds, document, open_thread, shows, until};

/// What the parent asked the subagent that finished.
const DELEGATED: &str = "Read both ranker reports and build one consolidated plan.";

/// What the parent sent the queued subagent, which its own transcript does not show.
const SENT_TO_RANKER: &str = "Rank the tests of PR 160 as ranker A.";

/// A parent with three subagents: one queued, one stopped and one done, and the cards of them in
/// the parent's last turn.
pub struct Family {
    pub parent: ThreadId,
    queued: ThreadId,
    stopped: ThreadId,
    pub done: ThreadId,
    failed: ThreadId,
}

fn text(text: &str) -> ExternalContent {
    ExternalContent::Text {
        text: text.to_owned(),
    }
}

fn subagent(session: &str, title: &str, state: Option<SessionState>) -> ContentBlock {
    ContentBlock::External(ExternalBlock::Subagent(Subagent {
        title: Some(title.to_owned()),
        state,
        ..Subagent::new(session)
    }))
}

/// A turn of the subagent's thread with the content, ended as `end`.
fn child_turn(db: &mut Db, thread: ThreadId, content: Vec<ContentBlock>, end: TurnState) {
    let model = ModelRef::new("claude-agent", "default");
    let version = db.thread(thread).unwrap().mutation_version;
    let turn = db.start_child_turn(thread, &model, version).unwrap();
    if !content.is_empty() {
        let version = db.thread(thread).unwrap().mutation_version;
        db.append_message(turn.id, Role::Assistant, content, version)
            .unwrap();
    }
    let version = db.thread(thread).unwrap().mutation_version;
    db.close_turn(turn.id, None, end, None, version).unwrap();
}

/// The parent's last turn, which started the subagents: their cards, and what it sent one.
fn parent_turn(db: &mut Db, parent: ThreadId) {
    let model = ModelRef::new("claude-agent", "default");
    let version = db.thread(parent).unwrap().mutation_version;
    let (turn, _) = db
        .submit_prompt(
            parent,
            vec![ContentBlock::Text {
                text: "Now in parallel".to_owned(),
            }],
            model,
            version,
        )
        .unwrap()
        .turn()
        .unwrap();
    let version = db.thread(parent).unwrap().mutation_version;
    db.advance_turn(turn.id, TurnState::Streaming, None, version)
        .unwrap();
    let version = db.thread(parent).unwrap().mutation_version;
    db.append_message(
        turn.id,
        Role::Assistant,
        vec![
            // What the parent sent its subagent shows only in the subagent's thread.
            ContentBlock::External(ExternalBlock::SessionMessage(SessionMessage {
                sender_session_id: Some(SessionId::new("sess-1")),
                recipient_session_id: Some(SessionId::new("queued-1")),
                content: vec![text(SENT_TO_RANKER)],
                ..SessionMessage::new("sent-1")
            })),
            subagent("queued-1", "Rank tests ranker A", None),
            subagent(
                "stopped-1",
                "Rank tests ranker B",
                Some(SessionState::Running),
            ),
            subagent("done-1", "Consolidate test ranks", Some(SessionState::Idle)),
        ],
        version,
    )
    .unwrap();
    let version = db.thread(parent).unwrap().mutation_version;
    db.close_turn(
        turn.id,
        None,
        TurnState::Completed {
            stop: StopReason::EndTurn,
        },
        None,
        version,
    )
    .unwrap();
}

pub fn family(env: &Env) -> Family {
    env.server.reply(answer("Ranking the tests."));
    let parent = env.answered("Rank the tests of PR 160");
    let mut db = db(env);
    let mut child = |session: &str, title: &str| {
        let version = db.thread(parent).unwrap().mutation_version;
        let child = db
            .child_thread(parent, &SessionId::new(session), version)
            .unwrap()
            .id;
        let version = db.thread(child).unwrap().mutation_version;
        db.rename_thread(child, Some(title), version).unwrap();
        child
    };
    let queued = child("queued-1", "Rank tests ranker A");
    let stopped = child("stopped-1", "Rank tests ranker B");
    let done = child("done-1", "Consolidate test ranks");
    let failed = child("failed-1", "Review code track cortex PR 1");
    child_turn(&mut db, stopped, Vec::new(), TurnState::Cancelled);
    child_turn(
        &mut db,
        failed,
        Vec::new(),
        TurnState::Failed {
            category: trama_core::FailureCategory::ServerError,
            message: "down".to_owned(),
            resume_at: None,
        },
    );
    child_turn(
        &mut db,
        done,
        vec![
            ContentBlock::External(ExternalBlock::SessionMessage(SessionMessage {
                sender_session_id: Some(SessionId::new("sess-1")),
                recipient_session_id: Some(SessionId::new("done-1")),
                content: vec![text(DELEGATED)],
                ..SessionMessage::new("delegated-1")
            })),
            ContentBlock::External(ExternalBlock::SessionMessage(SessionMessage {
                sender_session_id: Some(SessionId::new("done-1")),
                recipient_session_id: Some(SessionId::new("grandchild-1")),
                content: vec![text("Check the second report.")],
                ..SessionMessage::new("outgoing-1")
            })),
            ContentBlock::External(ExternalBlock::Message(ExternalMessage {
                kind: MessageKind::Agent,
                message_id: "agent-1".to_owned(),
                content: vec![text("Both rankers agree.")],
            })),
        ],
        TurnState::Completed {
            stop: StopReason::EndTurn,
        },
    );
    parent_turn(&mut db, parent);
    Family {
        parent,
        queued,
        stopped,
        done,
        failed,
    }
}

fn click(cx: &mut VisualTestContext, selector: String) {
    let at = bounds(cx, selector).center();
    cx.simulate_click(at, Modifiers::none());
    cx.run_until_parked();
}

/// A ⌘-click, which opens a subagent's card as the primary thread (L150).
pub fn click_as_primary(cx: &mut VisualTestContext, selector: String) {
    let at = bounds(cx, selector).center();
    let modifiers = cx.update(|_, cx| Modifiers::secondary_key(cx));
    cx.simulate_click(at, modifiers);
    cx.run_until_parked();
}

fn open_thread_id(window: &Entity<TramaWindow>, cx: &VisualTestContext) -> Option<ThreadId> {
    window.read_with(cx, |window, cx| {
        window
            .thread_view()
            .map(|view| view.read(cx).store().read(cx).thread())
    })
}

/// Opens the subagent's thread from its row, under its parent unfolded.
fn open_child(
    window: &Entity<TramaWindow>,
    family: &Family,
    child: ThreadId,
    cx: &mut VisualTestContext,
) -> Entity<ThreadView> {
    if !shows(cx, format!("thread-{child}")) {
        click(cx, format!("thread-children-{}", family.parent));
    }
    until(cx, |cx| shows(cx, format!("thread-{child}")));
    open_thread(window, child, cx)
}

#[gpui::test]
fn the_row_of_a_subagent_has_the_robot_the_guide_and_its_status_below_its_parent(
    cx: &mut TestAppContext,
) {
    let env = Env::new();
    let family = family(&env);
    let (window, cx) = env.open(cx);

    let chevron = format!("thread-children-{}", family.parent);
    assert!(!shows(cx, format!("attached-subagent-{}", family.done)));
    click(cx, chevron.clone());
    until(cx, |cx| {
        shows(cx, format!("attached-subagent-{}", family.done))
    });
    for child in [family.queued, family.stopped, family.done] {
        assert!(shows(cx, format!("subagent-guide-{child}")));
        let row = bounds(cx, format!("thread-{child}"));
        let icon = bounds(cx, format!("attached-subagent-{child}"));
        assert!(row.contains(&icon.center()), "the robot sits in the row");
    }
    assert!(shows(cx, format!("subagent-icon-queued-{}", family.queued)));
    assert!(shows(
        cx,
        format!("subagent-status-queued-{}", family.queued)
    ));
    assert!(shows(
        cx,
        format!("subagent-status-stopped-{}", family.stopped)
    ));
    assert!(shows(
        cx,
        format!("subagent-status-failed-{}", family.failed)
    ));
    assert!(!shows(
        cx,
        format!("thread-status-{}-failed", family.failed)
    ));
    assert!(!shows(
        cx,
        format!("subagent-status-failed-{}", family.done)
    ));
    assert!(!shows(
        cx,
        format!("subagent-status-queued-{}", family.done)
    ));
    assert!(!shows(
        cx,
        format!("subagent-status-stopped-{}", family.done)
    ));
    let parent = bounds(cx, format!("thread-{}", family.parent));
    let child = bounds(cx, format!("thread-{}", family.done));
    let guide = bounds(cx, format!("subagent-guide-{}", family.done));
    assert!(guide.origin.x > parent.origin.x && guide.origin.x < child.origin.x + child.size.width);

    let at = bounds(cx, format!("thread-{}", family.done)).center();
    cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
    cx.simulate_mouse_up(at, MouseButton::Right, Modifiers::none());
    until(cx, |cx| {
        shows(cx, "attached-subagent-context-menu".to_owned())
    });
    assert!(!shows(cx, "sidebar-fork-thread".to_owned()));
    assert!(!shows(cx, "sidebar-start-review".to_owned()));
    assert!(shows(cx, "thread-menu-archive".to_owned()));
    let labels: Vec<&str> = window.read_with(cx, |window, cx| {
        window
            .sidebar()
            .read(cx)
            .thread_menu_items()
            .into_iter()
            .map(|(_, label)| label)
            .collect()
    });
    assert!(!labels.contains(&"Fork Thread"), "{labels:?}");

    click(cx, chevron);
    until(cx, |cx| {
        !shows(cx, format!("attached-subagent-{}", family.done))
    });
}

#[gpui::test]
fn a_subagent_thread_starts_with_the_parent_prompt_and_goes_back_to_the_parent(
    cx: &mut TestAppContext,
) {
    let env = Env::new();
    let family = family(&env);
    let (window, cx) = env.open(cx);

    let view = open_child(&window, &family, family.done, cx);
    until(cx, |cx| shows(cx, "parent-thread-navigation".to_owned()));
    until(cx, |cx| document(&view, cx).contains(DELEGATED));
    let text = document(&view, cx);
    assert!(text.starts_with(DELEGATED), "{text:?}");
    assert!(text.contains("Both rankers agree."));
    assert!(!text.contains("Check the second report."));
    assert!(shows(cx, "agent-avatar".to_owned()));
    assert!(!shows(cx, "user-avatar".to_owned()));

    click(cx, "parent-thread-navigation".to_owned());
    until(cx, |cx| open_thread_id(&window, cx) == Some(family.parent));
    assert!(!shows(cx, "parent-thread-navigation".to_owned()));
}

#[gpui::test]
fn a_subagent_thread_cannot_be_continued_reverted_or_forked(cx: &mut TestAppContext) {
    let env = Env::new();
    let family = family(&env);
    let (window, cx) = env.open(cx);
    click(cx, format!("thread-children-{}", family.parent));
    until(cx, |cx| shows(cx, format!("thread-{}", family.done)));
    let at = bounds(cx, format!("thread-{}", family.done)).center();
    cx.simulate_click(at, Modifiers::none());
    let view = window.read_with(cx, |window, _| window.thread_view().cloned().unwrap());
    assert_eq!(
        view.read_with(cx, |view, cx| view.store().read(cx).subagent_parent()),
        Some(family.parent)
    );
    assert!(shows(cx, "subagent-read-only".to_owned()));
    let store = view.read_with(cx, |view, _| view.store().clone());
    let read = || db(&env).load_transcript(family.done).unwrap().turns;
    let before = read();

    store.update(cx, |store, cx| store.send("Go on".to_owned(), cx));
    cx.run_until_parked();
    assert_eq!(
        store.read_with(cx, |store, _| store.error().map(str::to_owned)),
        Some(SUBAGENT_CANT_CONTINUE.to_owned())
    );
    let message = before[0].messages[0].id;
    view.update_in(cx, |view, window, cx| view.edit_prompt(message, window, cx));
    assert_eq!(
        store.read_with(cx, |store, _| store.error().map(str::to_owned)),
        Some(SUBAGENT_CANT_REVERT.to_owned())
    );
    store.update(cx, |store, cx| store.edit(message, "Again".to_owned(), cx));
    assert_eq!(
        store.read_with(cx, |store, _| store.error().map(str::to_owned)),
        Some(SUBAGENT_CANT_REVERT.to_owned())
    );
    store.update(cx, |store, cx| store.send_now("Now".to_owned(), cx));
    assert_eq!(
        store.read_with(cx, |store, _| store.error().map(str::to_owned)),
        Some(SUBAGENT_CANT_CONTINUE.to_owned())
    );
    store.update(cx, |store, cx| {
        store.send_to_fork(Some("Fork it".to_owned()), cx);
    });
    assert_eq!(
        store.read_with(cx, |store, _| store.error().map(str::to_owned)),
        Some(SUBAGENT_CANT_FORK.to_owned())
    );
    store.update(cx, |store, cx| store.send("Go on".to_owned(), cx));
    store.update(cx, |store, cx| store.fork(None, cx));
    assert_eq!(
        store.read_with(cx, |store, _| store.error().map(str::to_owned)),
        Some(SUBAGENT_CANT_FORK.to_owned())
    );
    cx.run_until_parked();
    assert_eq!(read().len(), before.len());
    let (_, threads, _) = db(&env).instance_threads_with_archive().unwrap();
    assert_eq!(threads.len(), 5, "no fork was made");
}

fn db(env: &Env) -> Db {
    Db::open(
        &env.runtime().instance().database(),
        trama_core::SystemClock,
    )
    .unwrap()
}

#[gpui::test]
fn the_parent_shows_a_card_per_subagent_that_opens_its_thread(cx: &mut TestAppContext) {
    let env = Env::new();
    let family = family(&env);
    let (window, cx) = env.open(cx);
    open_thread(&window, family.parent, cx);

    until(cx, |cx| shows(cx, "subagent-activity-done-1".to_owned()));
    assert!(shows(cx, "subagent-activity-queued-1".to_owned()));
    assert!(shows(cx, "subagent-state-stopped-1-stopped".to_owned()));
    assert!(shows(cx, "subagent-state-queued-1-stopped".to_owned()));
    assert!(!shows(cx, "stop-subagent-done-1".to_owned()));
    assert!(!shows(cx, "parent-thread-navigation".to_owned()));
    let view = window.read_with(cx, |window, _| window.thread_view().cloned().unwrap());
    assert!(!document(&view, cx).contains(SENT_TO_RANKER));

    click_as_primary(cx, "subagent-activity-done-1".to_owned());
    until(cx, |cx| open_thread_id(&window, cx) == Some(family.done));

    open_thread(&window, family.parent, cx);
    let view = window.read_with(cx, |window, _| window.thread_view().cloned().unwrap());
    let card = view.read_with(cx, |view, _| {
        view.document()
            .text
            .find("Rank tests ranker B")
            .expect("the card's line")
    });
    view.update_in(cx, |view, window, cx| view.move_caret_to(card, window, cx));
    cx.simulate_keystrokes("alt-enter");
    until(cx, |cx| open_thread_id(&window, cx) == Some(family.stopped));
    drop(view);
}

#[gpui::test]
fn a_card_opens_an_archived_subagent(cx: &mut TestAppContext) {
    let env = Env::new();
    let family = family(&env);
    env.tokio
        .block_on(env.runtime().archive_thread(family.done))
        .unwrap();
    let (window, cx) = env.open(cx);
    open_thread(&window, family.parent, cx);
    until(cx, |cx| shows(cx, "subagent-activity-done-1".to_owned()));

    click_as_primary(cx, "subagent-activity-done-1".to_owned());
    until(cx, |cx| open_thread_id(&window, cx) == Some(family.done));
    assert!(shows(cx, "subagent-read-only".to_owned()));
    click(cx, "parent-thread-navigation".to_owned());
    until(cx, |cx| open_thread_id(&window, cx) == Some(family.parent));
}

#[gpui::test]
fn the_bottom_bar_lists_the_subagents_of_the_thread(cx: &mut TestAppContext) {
    let env = Env::new();
    let family = family(&env);
    let other = env.without_project();
    let (window, cx) = env.open(cx);

    open_thread(&window, other, cx);
    assert!(!shows(cx, "bottom-bar-subagents-button".to_owned()));
    until(cx, |cx| {
        shows(cx, "model-selector-claude-opus-5-5".to_owned())
    });
    let catalog = anthropic::listing(vec![anthropic::listed("claude-opus-5-5", 32_000)]);
    let release = Arc::new(Notify::new());
    let mut delayed = catalog.clone();
    delayed.body.insert(0, Piece::Wait(Arc::clone(&release)));
    env.server.always("GET", "/v1/models", delayed);
    let view = open_thread(&window, family.parent, cx);
    let button = "bottom-bar-subagents-button";
    until(cx, |cx| {
        shows(cx, button.to_owned()) && shows(cx, "model-selector-default".to_owned())
    });
    // The default model's chip moves the button when the catalog arrives.
    env.server.always("GET", "/v1/models", catalog);
    release.notify_waiters();
    release.notify_one();
    until(cx, |cx| {
        view.read_with(cx, |view, cx| {
            view.store().read(cx).model_efforts().is_some()
        }) && shows(cx, "model-selector-claude-opus-5-5".to_owned())
    });
    click(cx, button.to_owned());
    until(cx, |cx| shows(cx, "bottom-bar-subagents-list".to_owned()));
    for session in ["queued-1", "stopped-1", "done-1"] {
        assert!(shows(cx, format!("bottom-bar-subagent-{session}")));
    }
    let store = window.read_with(cx, |window, cx| {
        window.thread_view().unwrap().read(cx).store().clone()
    });
    // No turn of the app runs the subagent that finished: "Stop Subagent" says so.
    store.update(cx, |store, cx| {
        store.stop_subagent(SubagentKey::Session(SessionId::new("done-1")), cx);
        store.open_subagent(SubagentKey::Session(SessionId::new("unknown")), false, cx);
    });
    until(cx, |cx| {
        store.read_with(cx, |store, _| store.error() == Some(SUBAGENT_NOT_RUNNING))
    });
    assert_eq!(open_thread_id(&window, cx), Some(family.parent));

    click(cx, "bottom-bar-subagent-done-1".to_owned());
    until(cx, |cx| open_thread_id(&window, cx) == Some(family.done));
}

#[test]
fn a_card_says_the_state_of_its_subagent_and_how_the_parent_turn_left_it() {
    let open = TurnState::Streaming;
    let completed = TurnState::Completed {
        stop: StopReason::EndTurn,
    };
    let failed = TurnState::Failed {
        category: trama_core::FailureCategory::ServerError,
        message: "down".to_owned(),
        resume_at: None,
    };
    assert_eq!(card_state(None, &open), SubagentState::Queued);
    assert_eq!(
        card_state(Some(SessionState::Unknown), &open),
        SubagentState::Queued
    );
    assert_eq!(
        card_state(Some(SessionState::Running), &open),
        SubagentState::Running
    );
    assert_eq!(
        card_state(Some(SessionState::RequiresAction), &open),
        SubagentState::Running
    );
    assert_eq!(
        card_state(Some(SessionState::Idle), &open),
        SubagentState::Done
    );
    assert_eq!(
        card_state(Some(SessionState::Stopped), &open),
        SubagentState::Stopped
    );
    assert_eq!(
        card_state(Some(SessionState::Running), &completed),
        SubagentState::Stopped
    );
    assert_eq!(
        card_state(Some(SessionState::Running), &TurnState::Cancelled),
        SubagentState::Stopped
    );
    assert_eq!(
        card_state(Some(SessionState::Running), &failed),
        SubagentState::Failed
    );
    assert_eq!(
        card_state(Some(SessionState::Idle), &failed),
        SubagentState::Done
    );
    assert_eq!(SubagentState::Queued.label(), Some("Queued"));
    assert_eq!(SubagentState::Running.label(), Some("Running"));
    assert_eq!(SubagentState::Failed.label(), Some("Failed"));
    assert_eq!(SubagentState::Stopped.label(), Some("Stopped"));
    assert_eq!(SubagentState::Done.label(), None);
}

#[gpui::test]
fn stop_subagent_on_the_card_stops_the_running_subagent(cx: &mut TestAppContext) {
    let subagent_update = |state: &str| {
        json!({"notify": {"method": "session/update", "params": {"sessionId": "sess-1",
            "update": {"sessionUpdate": "subagent_update", "sessionId": "child-1",
                "title": "Review the diff", "state": {"state": state}}}}})
    };
    let mut steps = turn_steps();
    steps.push(subagent_update("running"));
    steps.push(json!({"expect": "session/cancel"}));
    steps.push(
        json!({"notify": {"method": "session/update", "params": {"sessionId": "sess-1",
        "update": {"sessionUpdate": "subagent_update", "sessionId": "child-1",
            "state": {"state": "idle", "stopReason": "cancelled"}}}}}),
    );
    steps.push(
        json!({"notify": {"method": "session/update", "params": {"sessionId": "sess-1",
        "update": {"sessionUpdate": "state_update", "state": "idle", "stopReason": "end_turn"}}}}),
    );
    let fake = FakeAgent::new(steps);
    let env = Env::with_agent(&fake);
    let parent = env.without_project();
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, parent, cx);
    let store = view.read_with(cx, |view, _| view.store().clone());
    store.update(cx, |store, cx| {
        store.choose_model(ModelSpec::new("claude-agent", "default"), cx);
        store.send("Review it".to_owned(), cx);
    });

    until(cx, |cx| shows(cx, "stop-subagent-child-1".to_owned()));
    assert!(shows(cx, "subagent-state-child-1-running".to_owned()));
    click(cx, "stop-subagent-child-1".to_owned());
    until(cx, |cx| !crate::common::running(&view, cx));
    until(cx, |cx| {
        shows(cx, "subagent-state-child-1-stopped".to_owned())
    });
    assert!(!shows(cx, "stop-subagent-child-1".to_owned()));

    click_as_primary(cx, "subagent-activity-child-1".to_owned());
    until(cx, |cx| shows(cx, "parent-thread-navigation".to_owned()));
    drop(store);
    drop(view);
    click(cx, "parent-thread-navigation".to_owned());
    until(cx, |cx| {
        shows(cx, "subagent-state-child-1-stopped".to_owned())
    });
}
