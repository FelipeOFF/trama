//! The global queue of the native subagents and their recovery after a process went down (#189,
//! L113): the app and each `trama run` admit from one queue in the database, the slots rotate
//! between the parents of every process, a child queued by a process that went down is admitted
//! by another, a report that process left pending is delivered once when the instance comes back,
//! a child that cannot start tells its parent why, and every turn of a child, the one a turn left
//! by a process that went down (H10) and the one a message opens, waits for a slot.
//!
//! Recovery covers both a dropped runtime and a subprocess killed after committing its queue
//! entry. The clock advances beyond the reservation before another runtime takes over.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::sync::Arc;
use std::time::Duration;

use serde_json::json;
use tokio::sync::Notify;
use trama_core::{
    ContentBlock, FixedClock, LeaseOwnerId, Role, StopReason, ThreadId, Timestamp, TurnState,
};
use trama_db::{Db, SubagentLimits};
use trama_runtime::{ISOLATION_INTERRUPTED, Progress, Prompt, Runtime};

use crate::common::server::Piece;
use crate::common::{PATIENCE, START, finish, wait_until};
use crate::isolation::{Scene, done, tool_call};
use crate::native_subagent_limits::{
    gated, open_gate, parent, reports, side, spawned, start_order, started, waiting,
};
use crate::native_subagents::{CHILD_ANSWER, answer, rows};

/// Past the reservation of a turn and the claim on a queued child (30 s).
const LAPSED: i64 = 31_000;
const CRASH_FIXTURE: &str = "TRAMA_SUBAGENT_CRASH_FIXTURE";

const LIMITS: SubagentLimits = SubagentLimits {
    per_thread: 4,
    total: 8,
};

/// Another runtime of the instance that watches its subagents, as the app or a `trama run`
/// opened after a process went down.
async fn recovering(scene: &Scene) -> Runtime {
    scene
        .env
        .other_runtime(&scene.server, |options| {
            options.with_subagent_recovery(true)
        })
        .await
}

/// Another runtime of the instance, as a `trama run` that may go down.
async fn other(scene: &Scene) -> Runtime {
    scene
        .env
        .other_runtime(&scene.server, |options| options)
        .await
}

/// Puts the child requests behind a new gate, for the children that start from now on.
pub fn new_gate(scene: &Scene) -> Arc<Notify> {
    let gate = Arc::new(Notify::new());
    let mut blocked = answer(CHILD_ANSWER);
    blocked.body.insert(0, Piece::Wait(Arc::clone(&gate)));
    scene.server.side(side, blocked);
    gate
}

/// Waits until every turn of the thread ended.
async fn settled(runtime: &Runtime, thread: ThreadId) {
    wait_until("the thread's turns ending", async || {
        let transcript = runtime.transcript(thread).await.ok()?;
        transcript
            .turns
            .iter()
            .all(|record| record.turn.state.is_final())
            .then_some(())
    })
    .await;
}

/// The reports the parent's transcript holds, word for word.
async fn report_texts(runtime: &Runtime, parent: ThreadId) -> Vec<String> {
    let transcript = runtime.transcript(parent).await.unwrap();
    transcript
        .turns
        .iter()
        .flat_map(|record| &record.messages)
        .filter(|message| message.role == Role::User)
        .flat_map(|message| &message.content)
        .filter_map(|block| match block {
            ContentBlock::Text { text } if text.starts_with("<subagent-completion") => {
                Some(text.clone())
            }
            _ => None,
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_slots_rotate_between_the_parents_of_two_runtimes() {
    let (scene, gate) = gated(json!({ "subagents": { "max_total": 1 } })).await;
    let first = parent(&scene).await;
    let second = parent(&scene).await;
    let app = &scene.env.runtime;
    let run = other(&scene).await;

    let a1 = spawned(app, first, "a1").await;
    started(app, a1.thread).await;
    let a2 = spawned(app, first, "a2").await;
    let a3 = spawned(app, first, "a3").await;
    let b1 = spawned(&run, second, "b1").await;
    assert!(a2.queued() && a3.queued() && b1.queued());

    open_gate(
        &scene,
        &gate,
        app,
        &[a1.thread, a2.thread, a3.thread, b1.thread],
    )
    .await;

    assert_eq!(
        start_order(&scene, &["a1", "a2", "a3", "b1"]),
        ["a1", "a2", "b1", "a3"],
        "after a child of the first parent, the other runtime's parent takes its turn"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_queued_child_of_a_runtime_that_went_down_is_admitted_by_another() {
    let (scene, gate) = gated(json!({ "subagents": { "max_total": 1 } })).await;
    let first = parent(&scene).await;
    let second = parent(&scene).await;
    let app = &scene.env.runtime;
    let holder = spawned(app, first, "holder").await;
    started(app, holder.thread).await;
    let run = other(&scene).await;
    let orphan = spawned(&run, second, "orphan").await;
    assert!(orphan.queued());

    drop(run);
    open_gate(&scene, &gate, app, &[holder.thread]).await;
    wait_until("the holder's report reaching its parent", async || {
        (reports(app, first).await == 1).then_some(())
    })
    .await;
    settled(app, first).await;
    assert!(
        waiting(app, orphan.thread).await,
        "the claim of the process that queued it has not lapsed yet"
    );
    let row = rows(&scene).await;
    let row = row
        .iter()
        .find(|row| row.thread.id == orphan.thread)
        .unwrap();
    assert_eq!(row.progress, Progress::Queued);

    scene.env.clock.advance(LAPSED);
    let revived = recovering(&scene).await;

    started(&revived, orphan.thread).await;
    wait_until("the orphan's report reaching its parent", async || {
        (reports(app, second).await == 1).then_some(())
    })
    .await;
    settled(app, second).await;
    assert_eq!(start_order(&scene, &["orphan"]), ["orphan"]);
    tokio::time::timeout(PATIENCE, revived.wait_subagents())
        .await
        .expect("the runtime that took the child over finished waiting");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_run_takes_over_only_the_orphans_that_descend_from_its_thread() {
    let (scene, gate) = gated(json!({ "subagents": { "max_total": 1 } })).await;
    let mine = parent(&scene).await;
    let theirs = parent(&scene).await;
    let app = &scene.env.runtime;
    let holder = spawned(app, theirs, "holder").await;
    started(app, holder.thread).await;
    let gone = other(&scene).await;
    let own_orphan = spawned(&gone, mine, "own").await;
    let other_orphan = spawned(&gone, theirs, "other").await;
    assert!(own_orphan.queued() && other_orphan.queued());
    drop(gone);
    scene.env.clock.advance(LAPSED);
    let mut db = Db::open(&app.instance().database(), Arc::clone(&scene.env.clock)).unwrap();
    let held_turn = db.open_turn(holder.thread).unwrap().unwrap();
    db.renew_turn_lease(held_turn.id, app.lease_owner(), Duration::from_secs(30))
        .unwrap();
    let run = scene
        .env
        .other_runtime(&scene.server, |options| {
            options.with_descendant_subagent_recovery()
        })
        .await;
    run.recover_subagents_of(mine);
    wait_until(
        "the run claiming its orphan with the only slot occupied",
        async || {
            db.subagent_queue()
                .unwrap()
                .iter()
                .any(|queued| {
                    queued.child == own_orphan.thread && queued.owner == Some(run.lease_owner())
                })
                .then_some(())
        },
    )
    .await;
    assert!(waiting(app, own_orphan.thread).await);
    assert!(waiting(app, other_orphan.thread).await);
    open_gate(&scene, &gate, app, &[holder.thread]).await;
    tokio::time::timeout(PATIENCE, run.wait_subagents())
        .await
        .expect("the run does not wait for another thread's work (L121)");

    let ran = app.transcript(own_orphan.thread).await.unwrap();
    assert_eq!(
        ran.turns.len(),
        1,
        "the run takes over its own thread's orphan"
    );
    assert!(ran.turns[0].turn.state.is_final());
    assert!(
        waiting(app, other_orphan.thread).await,
        "the orphan of another thread stays for the app"
    );

    let revived = recovering(&scene).await;
    started(&revived, other_orphan.thread).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_send_now_waits_ahead_of_other_subagents_when_the_old_reservation_expires() {
    let (scene, gate) = gated(json!({ "subagents": { "max_total": 1 } })).await;
    let app = &scene.env.runtime;
    let mother = parent(&scene).await;
    let other_mother = parent(&scene).await;
    let holder = spawned(app, other_mother, "holder").await.thread;
    started(app, holder).await;
    let waiting_child = spawned(app, other_mother, "waiting").await;
    assert!(waiting_child.queued());

    let model = app.transcript(mother).await.unwrap().turns[0]
        .turn
        .model
        .clone();
    let mut db = Db::open(&app.instance().database(), Arc::clone(&scene.env.clock)).unwrap();
    let version = db.thread(mother).unwrap().mutation_version;
    let child = db
        .create_native_child(
            mother,
            "scout",
            true,
            Some("Pending send now"),
            version,
            None,
        )
        .unwrap()
        .id;
    let version = db.thread(child).unwrap().mutation_version;
    let lost_owner = LeaseOwnerId::new();
    let task = vec![ContentBlock::Text {
        text: "The old process was doing this.".to_owned(),
    }];
    let old = db
        .submit_native_task(child, task, &model, (version, lost_owner), LIMITS)
        .unwrap()
        .submitted()
        .unwrap()
        .turn()
        .unwrap()
        .0;
    db.renew_turn_lease(old.id, lost_owner, Duration::from_secs(1))
        .unwrap();

    let sender = other(&scene).await;
    let message = "Run the replacement first.";
    let (sent, ()) = tokio::time::timeout(PATIENCE, async {
        tokio::join!(sender.send_now(child, Prompt::text(message)), async {
            wait_until(
                "Send now being persisted before the old lease expires",
                async || db.turn_cancel_requested(old.id).unwrap().then_some(()),
            )
            .await;
            scene.env.clock.advance(1_001);
        })
    })
    .await
    .expect("Send now returns when the lease expires");
    assert!(matches!(sent.unwrap(), trama_runtime::Sent::Queued(_)));
    assert_eq!(db.turn(old.id).unwrap().state, TurnState::Cancelled);
    assert!(db.open_turn(child).unwrap().is_none());
    let order: Vec<_> = db
        .subagent_queue()
        .unwrap()
        .into_iter()
        .map(|queued| queued.child)
        .collect();
    assert_eq!(order, [child, waiting_child.thread]);
    let report = report_texts(app, mother).await;
    assert_eq!(report.len(), 1);
    assert!(report[0].contains(&format!("from=\"{child}\" status=\"cancelled\"")));

    open_gate(&scene, &gate, app, &[holder, waiting_child.thread]).await;
    let requests: Vec<_> = scene
        .server
        .side_requests()
        .into_iter()
        .filter(crate::native_subagents::is_child)
        .map(|request| String::from_utf8_lossy(&request.body).into_owned())
        .collect();
    let replacement = requests.iter().position(|body| body.contains(message));
    let waiting = requests
        .iter()
        .position(|body| body.contains("Task waiting."));
    assert!(
        matches!((replacement, waiting), (Some(replacement), Some(waiting)) if replacement < waiting)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_child_whose_copy_was_being_made_when_its_process_went_down_ends_failed() {
    let (scene, _gate) = gated(json!({})).await;
    let mother = parent(&scene).await;
    let app = &scene.env.runtime;
    let model = app.transcript(mother).await.unwrap().turns[0]
        .turn
        .model
        .clone();
    let mut db = Db::open(&app.instance().database(), Arc::clone(&scene.env.clock)).unwrap();
    let version = db.thread(mother).unwrap().mutation_version;
    // The process made the child and queued its task, and went down while it copied the checkout.
    let child = db
        .create_isolating_native_child(
            (mother, "worker", Some("Half made")),
            ("Task of a copy never finished.", &model),
            (LeaseOwnerId::new(), std::time::Duration::from_secs(30)),
            version,
            None,
        )
        .unwrap()
        .id;
    let row = rows(&scene).await;
    let row = row.iter().find(|row| row.thread.id == child).unwrap();
    assert_eq!(row.progress, Progress::Queued);

    scene.server.side(side, answer(CHILD_ANSWER));
    scene.env.clock.advance(LAPSED);
    let revived = recovering(&scene).await;
    tokio::time::timeout(PATIENCE, revived.wait_subagents())
        .await
        .expect("the recovery ends the child and wakes its parent");

    let transcript = app.transcript(child).await.unwrap();
    assert_eq!(transcript.turns.len(), 1, "the child does not run its task");
    assert!(
        matches!(&transcript.turns[0].turn.state, TurnState::Failed { message, .. }
            if message == ISOLATION_INTERRUPTED),
        "{:?}",
        transcript.turns[0].turn.state
    );
    assert_eq!(
        report_texts(app, mother).await,
        [format!(
            "<subagent-completion from=\"{child}\" status=\"failed\">\n{ISOLATION_INTERRUPTED}\n</subagent-completion>"
        )],
        "the parent hears why (L120)"
    );
    assert!(db.subagent_queue().unwrap().is_empty());
}

#[test]
fn queue_in_the_process_the_test_will_kill() {
    let Some(fixture) = std::env::var_os(CRASH_FIXTURE) else {
        return;
    };
    let fixture = std::path::PathBuf::from(fixture);
    let (database, child, model): (std::path::PathBuf, ThreadId, trama_core::ModelRef) =
        serde_json::from_slice(&fs::read(fixture.join("task")).unwrap()).unwrap();
    let mut db = Db::open(&database, FixedClock::at(START)).unwrap();
    db.queue_native_task(
        child,
        "Task from subprocess",
        &model,
        (LeaseOwnerId::new(), std::time::Duration::from_secs(30)),
    )
    .unwrap();
    fs::write(fixture.join("queued"), "").unwrap();
    loop {
        std::thread::park();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_queue_survives_a_process_killed_after_committing_its_task() {
    let (scene, _gate) = gated(json!({})).await;
    let mother = parent(&scene).await;
    let app = &scene.env.runtime;
    let database = app.instance().database();
    let model = app.transcript(mother).await.unwrap().turns[0]
        .turn
        .model
        .clone();
    let mut db = Db::open(&database, Arc::clone(&scene.env.clock)).unwrap();
    let version = db.thread(mother).unwrap().mutation_version;
    let child = db
        .create_native_child(mother, "scout", true, None, version, None)
        .unwrap()
        .id;
    let fixture = tempfile::tempdir().unwrap();
    fs::write(
        fixture.path().join("task"),
        serde_json::to_vec(&(database, child, model)).unwrap(),
    )
    .unwrap();
    let mut requester = tokio::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "native_subagent_recovery::queue_in_the_process_the_test_will_kill",
        ])
        .env(CRASH_FIXTURE, fixture.path())
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    wait_until("the subprocess committing its queue entry", async || {
        fixture.path().join("queued").is_file().then_some(())
    })
    .await;
    requester.kill().await.unwrap();
    let status = requester.wait().await.unwrap();
    assert!(!status.success());
    assert!(waiting(app, child).await);

    scene.server.side(side, answer(CHILD_ANSWER));
    scene.env.clock.advance(LAPSED);
    let revived = recovering(&scene).await;
    tokio::time::timeout(PATIENCE, revived.wait_subagents())
        .await
        .unwrap();
    let transcript = app.transcript(child).await.unwrap();
    assert_eq!(transcript.turns.len(), 1);
    assert!(transcript.turns[0].turn.state.is_final());
    assert_eq!(reports(app, mother).await, 1);
}

/// A parent whose child finished its task in a process that went down before it delivered the
/// report: the child's turn ended with its answer, and the report waits in the database.
async fn report_left_pending(scene: &Scene, mother: ThreadId, failure: Option<&str>) -> ThreadId {
    let runtime = &scene.env.runtime;
    let model = runtime.transcript(mother).await.unwrap().turns[0]
        .turn
        .model
        .clone();
    let mut db = Db::open(&runtime.instance().database(), Arc::clone(&scene.env.clock)).unwrap();
    let version = db.thread(mother).unwrap().mutation_version;
    let child = db
        .create_native_child(mother, "scout", true, Some("Left behind"), version, None)
        .unwrap()
        .id;
    let version = db.thread(child).unwrap().mutation_version;
    let task = vec![ContentBlock::Text {
        text: "Task left.".to_owned(),
    }];
    let turn = db
        .submit_native_task(child, task, &model, (version, LeaseOwnerId::new()), LIMITS)
        .unwrap()
        .submitted()
        .unwrap()
        .turn()
        .unwrap()
        .0;
    if let Some(reason) = failure {
        db.fail_opened_native_turn(turn.id, reason, true).unwrap();
        return child;
    }
    let version = db.thread(child).unwrap().mutation_version;
    db.advance_turn(turn.id, TurnState::Streaming, None, version)
        .unwrap();
    let version = db.thread(child).unwrap().mutation_version;
    db.append_message(
        turn.id,
        Role::Assistant,
        vec![ContentBlock::Text {
            text: "Found it before going down.".to_owned(),
        }],
        version,
    )
    .unwrap();
    let version = db.thread(child).unwrap().mutation_version;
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
    child
}

#[tokio::test(flavor = "multi_thread")]
async fn a_report_left_pending_is_delivered_once_when_the_instance_comes_back() {
    let (scene, _gate) = gated(json!({})).await;
    let mother = parent(&scene).await;
    let child = report_left_pending(&scene, mother, None).await;
    scene.server.side(side, answer(CHILD_ANSWER));

    scene.env.clock.advance(LAPSED);
    let (one, another) = tokio::join!(recovering(&scene), recovering(&scene));

    let app = &scene.env.runtime;
    wait_until("the report reaching the parent", async || {
        (reports(app, mother).await >= 1).then_some(())
    })
    .await;
    settled(app, mother).await;
    tokio::time::timeout(PATIENCE, async {
        tokio::join!(one.wait_subagents(), another.wait_subagents())
    })
    .await
    .expect("both runtimes finished waiting");
    assert_eq!(
        report_texts(app, mother).await,
        [format!(
            "<subagent-completion from=\"{child}\" status=\"completed\">\nFound it before going \
             down.\n</subagent-completion>"
        )],
        "the report reaches the parent once"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn recovery_delivers_a_failed_start_with_its_saved_error_before_the_runtime_exits() {
    let (scene, _gate) = gated(json!({})).await;
    let mother = parent(&scene).await;
    let reason = "The checkout was unavailable when the child started.";
    let child = report_left_pending(&scene, mother, Some(reason)).await;
    scene.server.side(side, answer(CHILD_ANSWER));
    scene.env.clock.advance(LAPSED);
    let revived = recovering(&scene).await;

    tokio::time::timeout(PATIENCE, revived.wait_subagents())
        .await
        .expect("the recovered report finished waking the mother");
    assert_eq!(
        report_texts(&revived, mother).await,
        [format!(
            "<subagent-completion from=\"{child}\" status=\"failed\">\n{reason}\n</subagent-completion>"
        )]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_recovered_report_to_a_native_child_waits_for_the_slot_another_runtime_holds() {
    let (scene, gate) = gated(json!({ "subagents": { "max_total": 1 } })).await;
    let root = parent(&scene).await;
    let other_parent = parent(&scene).await;
    let app = &scene.env.runtime;
    let child = spawned(app, root, "child").await;
    open_gate(&scene, &gate, app, &[child.thread]).await;
    wait_until("the child's report reaching its parent", async || {
        (reports(app, root).await == 1).then_some(())
    })
    .await;
    settled(app, root).await;
    let grandchild = report_left_pending(&scene, child.thread, None).await;
    scene.env.clock.advance(LAPSED);

    let gate = new_gate(&scene);
    let holder_runtime = other(&scene).await;
    let holder = spawned(&holder_runtime, other_parent, "holder").await;
    started(&holder_runtime, holder.thread).await;
    let revived = recovering(&scene).await;
    wait_until(
        "the recovered report waiting in the child's queue",
        async || (!app.queue(child.thread).await.ok()?.is_empty()).then_some(()),
    )
    .await;
    assert_eq!(app.transcript(child.thread).await.unwrap().turns.len(), 1);

    open_gate(&scene, &gate, &holder_runtime, &[holder.thread]).await;
    wait_until(
        "the child receiving the report in the freed slot",
        async || (reports(app, child.thread).await == 1).then_some(()),
    )
    .await;
    let report = report_texts(app, child.thread).await;
    assert_eq!(report.len(), 1);
    assert!(report[0].contains(&format!("from=\"{grandchild}\"")));
    drop(revived);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_orphan_that_cannot_start_tells_its_parent_why() {
    let (scene, gate) = gated(json!({ "subagents": { "max_total": 1 } })).await;
    let first = parent(&scene).await;
    let second = parent(&scene).await;
    let app = &scene.env.runtime;
    let holder = spawned(app, first, "holder").await;
    started(app, holder.thread).await;
    let run = other(&scene).await;
    let broken = spawned(&run, second, "broken").await;
    assert!(broken.queued());
    fs::remove_dir_all(scene.copy(broken.thread).await).unwrap();
    drop(run);
    open_gate(&scene, &gate, app, &[holder.thread]).await;
    settled(app, first).await;

    scene.env.clock.advance(LAPSED);
    let revived = recovering(&scene).await;

    let failed = format!(
        "<subagent-completion from=\"{}\" status=\"failed\">",
        broken.thread
    );
    let report = wait_until("the failure reaching the parent", async || {
        report_texts(app, second)
            .await
            .into_iter()
            .find(|text| text.starts_with(&failed))
    })
    .await;
    let transcript = app.transcript(broken.thread).await.unwrap();
    let TurnState::Failed { message, .. } = &transcript.turns[0].turn.state else {
        panic!("{:?}", transcript.turns[0].turn.state);
    };
    assert!(report.contains(message.as_str()), "{report}");
    tokio::time::timeout(PATIENCE, revived.wait_subagents())
        .await
        .expect("the runtime that took the child over finished waiting");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_turn_left_by_a_process_that_went_down_resumes_only_in_a_free_slot() {
    let (scene, gate) = gated(json!({ "subagents": { "max_total": 1 } })).await;
    let first = parent(&scene).await;
    let second = parent(&scene).await;
    let app = &scene.env.runtime;
    let holder = spawned(app, first, "holder").await;
    started(app, holder.thread).await;
    // A process that went down two minutes ago left a turn of a child open, with a follow-up
    // from its parent waiting for it.
    let model = app.transcript(second).await.unwrap().turns[0]
        .turn
        .model
        .clone();
    let before = FixedClock::at(Timestamp::from_millis(START.as_millis() - 120_000));
    let mut db = Db::open(&app.instance().database(), before).unwrap();
    let version = db.thread(second).unwrap().mutation_version;
    let left = db
        .create_native_child(second, "scout", true, Some("Left open"), version, None)
        .unwrap()
        .id;
    let version = db.thread(left).unwrap().mutation_version;
    let task = vec![ContentBlock::Text {
        text: "Task left.".to_owned(),
    }];
    db.submit_native_task(left, task, &model, (version, LeaseOwnerId::new()), LIMITS)
        .unwrap();
    let version = db.thread(left).unwrap().mutation_version;
    let follow_up = vec![ContentBlock::Text {
        text: "Task follow-up.".to_owned(),
    }];
    db.submit_subagent_prompt(
        (left, second),
        follow_up,
        &model,
        (version, LeaseOwnerId::new()),
        (LIMITS, Some(second)),
    )
    .unwrap();
    drop(db);

    let revived = recovering(&scene).await;

    wait_until("the turn left open ending", async || {
        let transcript = app.transcript(left).await.ok()?;
        transcript.turns[0].turn.state.is_final().then_some(())
    })
    .await;
    wait_until(
        "the interrupted turn's report reaching the parent",
        async || (reports(app, second).await == 1).then_some(()),
    )
    .await;
    assert_eq!(
        app.transcript(left).await.unwrap().turns.len(),
        1,
        "the follow-up waits while the holder takes the only slot"
    );
    assert_eq!(app.queue(left).await.unwrap().len(), 1);
    assert!(
        !app.transcript(holder.thread).await.unwrap().turns[0]
            .turn
            .state
            .is_final()
    );

    open_gate(&scene, &gate, app, &[holder.thread]).await;
    wait_until("the follow-up running in the freed slot", async || {
        let transcript = app.transcript(left).await.ok()?;
        transcript.turns.get(1)?.turn.state.is_final().then_some(())
    })
    .await;
    drop(revived);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_to_a_child_waits_for_the_slot_another_runtime_holds() {
    let (scene, gate) = gated(json!({ "subagents": { "max_total": 1 } })).await;
    let first = parent(&scene).await;
    let second = parent(&scene).await;
    let app = &scene.env.runtime;
    let child = spawned(app, first, "c").await;
    open_gate(&scene, &gate, app, &[child.thread]).await;
    wait_until("the child's report reaching its parent", async || {
        (reports(app, first).await == 1).then_some(())
    })
    .await;
    settled(app, first).await;
    let gate = new_gate(&scene);
    let run = other(&scene).await;
    let holder = spawned(&run, second, "holder").await;
    started(&run, holder.thread).await;

    scene.server.reply(tool_call(
        "send_agent_message",
        &json!({ "recipient": child.thread.to_string(), "message": "Task follow-up." }),
    ));
    scene.server.reply(done());
    // The holder's parent sends it: the requests of the child's parent carry its report, which
    // the side queue answers behind the gate.
    let sending = app
        .prompt_thread(second, Prompt::text("send it"))
        .await
        .unwrap()
        .started()
        .unwrap();
    finish(sending).await;

    assert_eq!(
        app.transcript(child.thread).await.unwrap().turns.len(),
        1,
        "the message does not open a turn over the limit"
    );
    assert_eq!(app.queue(child.thread).await.unwrap().len(), 1);
    open_gate(&scene, &gate, &run, &[holder.thread]).await;
    wait_until("the child's next turn in the freed slot", async || {
        let transcript = app.transcript(child.thread).await.ok()?;
        transcript.turns.get(1)?.turn.state.is_final().then_some(())
    })
    .await;
}
