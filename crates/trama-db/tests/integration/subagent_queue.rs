//! The global queue of the native subagents (#189, L113): the children waiting for a slot wait in
//! the database, every process admits from it in the rotation between the parents, and a child
//! whose process went down is left to any process.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::time::Duration;

use trama_core::{LeaseOwnerId, StopReason, Thread, ThreadId, TurnState};
use trama_db::{NativePrompt, NativeResume, NativeTask, SubagentLimits, Submitted};

use crate::common::{Env, env, model, text};

const LIMITS: SubagentLimits = SubagentLimits {
    per_thread: 4,
    total: 8,
};

const TTL: Duration = Duration::from_secs(30);

fn child(env: &mut Env, parent: &Thread) -> ThreadId {
    let version = env.version(parent);
    env.db
        .create_native_child(parent.id, "worker", true, None, version, None)
        .unwrap()
        .id
}

fn queue_task(env: &mut Env, child: ThreadId, owner: LeaseOwnerId) {
    env.db
        .queue_native_task(child, &format!("Task {child}"), &model(), (owner, TTL))
        .unwrap();
}

fn order(env: &Env) -> Vec<ThreadId> {
    env.db
        .subagent_queue()
        .unwrap()
        .iter()
        .map(|waiting| waiting.child)
        .collect()
}

/// Opens the child's first task, as the admission does, and says whether it opened.
fn admit(env: &mut Env, child: ThreadId, owner: LeaseOwnerId, limits: SubagentLimits) -> bool {
    let version = env.db.thread(child).unwrap().mutation_version;
    matches!(
        env.db
            .submit_native_task(child, text("Task"), &model(), (version, owner), limits)
            .unwrap(),
        NativeTask::Submitted(_)
    )
}

#[test]
fn the_slots_rotate_between_the_parents_of_every_process() {
    let mut env = env();
    let (first, _) = env.streaming();
    let (second, _) = env.streaming();
    let (app, run) = (LeaseOwnerId::new(), LeaseOwnerId::new());
    let [a1, a2, a3] = [(); 3].map(|()| child(&mut env, &first));
    let b1 = child(&mut env, &second);
    queue_task(&mut env, a1, app);
    queue_task(&mut env, a2, app);
    queue_task(&mut env, b1, run);
    queue_task(&mut env, a3, app);
    assert_eq!(order(&env), [a1, a2, a3, b1]);

    assert!(admit(&mut env, a1, app, LIMITS));

    assert_eq!(
        order(&env),
        [b1, a2, a3],
        "the parent served goes to the back"
    );
    let queued = env.db.subagent_queue().unwrap();
    assert_eq!(queued[0].owner, Some(run));
    assert!(queued[0].admissible_by(run));
    assert!(
        !queued[0].admissible_by(app),
        "the child of a live process is that process's to start"
    );
    assert!(admit(&mut env, b1, run, LIMITS));
    assert_eq!(
        order(&env),
        [a2, a3],
        "an emptied parent leaves the rotation"
    );
}

#[test]
fn the_rotation_stays_ordered_after_many_admissions() {
    let mut env = env();
    let (first, _) = env.streaming();
    let (second, _) = env.streaming();
    let owners = [LeaseOwnerId::new(), LeaseOwnerId::new()];
    let parents = [&first, &second];
    let mut waiting = Vec::new();
    for _ in 0..51 {
        for (parent, owner) in parents.into_iter().zip(owners) {
            let child = child(&mut env, parent);
            queue_task(&mut env, child, owner);
            waiting.push((child, owner));
        }
    }

    for (child, owner) in waiting {
        assert_eq!(order(&env).first(), Some(&child));
        assert!(admit(&mut env, child, owner, LIMITS));
        let turn = env.db.open_turn(child).unwrap().unwrap();
        let version = env.db.thread(child).unwrap().mutation_version;
        env.db
            .close_turn(turn.id, None, TurnState::Cancelled, None, version)
            .unwrap();
    }
    assert!(order(&env).is_empty());
}

#[test]
fn a_full_slot_keeps_the_child_in_its_place() {
    let mut env = env();
    let (parent, _) = env.streaming();
    let owner = LeaseOwnerId::new();
    let running = child(&mut env, &parent);
    let waiting = child(&mut env, &parent);
    queue_task(&mut env, running, owner);
    queue_task(&mut env, waiting, owner);
    let one = SubagentLimits {
        per_thread: 1,
        total: 8,
    };
    assert!(admit(&mut env, running, owner, one));

    assert!(!admit(&mut env, waiting, owner, one));

    assert_eq!(order(&env), [waiting]);
}

#[test]
fn the_claim_of_a_process_that_stopped_renewing_lapses() {
    let mut env = env();
    let (parent, _) = env.streaming();
    let (gone, alive) = (LeaseOwnerId::new(), LeaseOwnerId::new());
    let orphan = child(&mut env, &parent);
    let kept = child(&mut env, &parent);
    queue_task(&mut env, orphan, gone);
    queue_task(&mut env, kept, alive);

    env.clock.advance(20_000);
    assert_eq!(env.db.renew_subagent_claims(alive, TTL).unwrap(), 1);
    env.clock.advance(20_000);

    let queued = env.db.subagent_queue().unwrap();
    assert_eq!(queued[0].owner, None, "nobody renewed the claim");
    assert!(queued[0].admissible_by(alive));
    assert_eq!(queued[1].owner, Some(alive));
    let task = queued[0].task.as_ref().unwrap();
    assert_eq!(task.model, model());
    assert_eq!(task.prompt, format!("Task {orphan}"));
}

#[test]
fn a_prompt_waits_behind_the_children_already_queued() {
    let mut env = env();
    let (first, _) = env.streaming();
    let (second, _) = env.streaming();
    let owner = LeaseOwnerId::new();
    let ran = child(&mut env, &first);
    let version = env.db.thread(ran).unwrap().mutation_version;
    let turn = env.db.start_child_turn(ran, &model(), version).unwrap();
    let version = env.db.thread(ran).unwrap().mutation_version;
    env.db
        .close_turn(
            turn.id,
            None,
            TurnState::Completed {
                stop: StopReason::EndTurn,
            },
            None,
            version,
        )
        .unwrap();
    let waiting = child(&mut env, &second);
    queue_task(&mut env, waiting, owner);

    let version = env.db.thread(ran).unwrap().mutation_version;
    let prompt = env
        .db
        .submit_subagent_prompt(
            (ran, first.id),
            text("Follow-up"),
            &model(),
            (version, owner),
            (LIMITS, Some(first.id)),
        )
        .unwrap();

    assert!(
        matches!(prompt, NativePrompt::Deferred(_)),
        "a free slot goes to the queue's order: {prompt:?}"
    );
    assert_eq!(order(&env), [waiting, ran]);
    assert_eq!(env.db.open_turn(ran).unwrap(), None);
}

#[test]
fn the_prompts_left_by_a_turn_of_a_process_that_went_down_wait_for_anyone() {
    let mut env = env();
    let (parent, _) = env.streaming();
    let child = child(&mut env, &parent);
    let gone = LeaseOwnerId::new();
    let version = env.db.thread(child).unwrap().mutation_version;
    let turn = env
        .db
        .submit_native_task(child, text("Task"), &model(), (version, gone), LIMITS)
        .unwrap()
        .submitted()
        .unwrap()
        .turn()
        .unwrap()
        .0;
    let version = env.db.thread(child).unwrap().mutation_version;
    let queued = env
        .db
        .submit_subagent_prompt(
            (child, parent.id),
            text("Follow-up"),
            &model(),
            (version, gone),
            (LIMITS, Some(parent.id)),
        )
        .unwrap();
    assert!(matches!(
        queued,
        NativePrompt::Submitted(Submitted::Queued(_))
    ));
    assert_eq!(env.db.expired_native_turns().unwrap(), []);

    env.clock.advance(60_000);
    assert_eq!(env.db.expired_native_turns().unwrap(), [child]);
    let closed = env.db.close_expired_turn(child).unwrap().unwrap();

    assert_eq!(closed.id, turn.id);
    assert_eq!(
        env.db.open_turn(child).unwrap(),
        None,
        "the follow-up does not open a turn without a slot (H10)"
    );
    let waiting = env.db.subagent_queue().unwrap();
    assert_eq!(waiting.len(), 1);
    assert_eq!((waiting[0].child, waiting[0].owner), (child, None));
    assert_eq!(env.db.undelivered_native_reports(TTL).unwrap(), []);
    env.clock.advance(31_000);
    assert_eq!(env.db.undelivered_native_reports(TTL).unwrap(), [turn.id]);
    let version = env.db.thread(child).unwrap().mutation_version;
    let resumed = env
        .db
        .resume_queued_subagent((child, parent.id), turn.id, (version, gone), LIMITS)
        .unwrap();
    let NativeResume::Started(next) = resumed else {
        panic!("the free slot opens the follow-up: {resumed:?}");
    };
    assert_eq!(
        env.db.native_report_parent(next.id).unwrap(),
        Some(parent.id)
    );
    assert!(env.db.subagent_queue().unwrap().is_empty());
}

#[test]
fn prompts_that_cannot_start_end_in_a_failed_turn_that_reports() {
    let mut env = env();
    let (parent, _) = env.streaming();
    let child = child(&mut env, &parent);
    let owner = LeaseOwnerId::new();
    let version = env.db.thread(child).unwrap().mutation_version;
    let turn = env
        .db
        .submit_native_task(child, text("Task"), &model(), (version, owner), LIMITS)
        .unwrap()
        .submitted()
        .unwrap()
        .turn()
        .unwrap()
        .0;
    let version = env.db.thread(child).unwrap().mutation_version;
    env.db
        .submit_subagent_prompt(
            (child, parent.id),
            text("Follow-up"),
            &model(),
            (version, owner),
            (LIMITS, Some(parent.id)),
        )
        .unwrap();

    assert_eq!(
        env.db
            .fail_opened_native_turn(turn.id, "no model", true)
            .unwrap(),
        Some(turn.id)
    );
    assert_eq!(
        env.db
            .fail_opened_native_turn(turn.id, "no model", true)
            .unwrap(),
        None,
        "a closed turn stays as it is"
    );
    assert!(!admit(&mut env, child, LeaseOwnerId::new(), LIMITS));
    assert_eq!(
        order(&env),
        [child],
        "a stale first admission preserves the follow-up"
    );
    let failed = env
        .db
        .fail_queued_native_prompts(child, (turn.id, owner), "still no model")
        .unwrap()
        .unwrap();

    let state = env.db.turn(failed).unwrap().state;
    assert!(
        matches!(&state, TurnState::Failed { message, .. } if message == "still no model"),
        "{state:?}"
    );
    assert_eq!(
        env.db.native_report_parent(failed).unwrap(),
        Some(parent.id)
    );
    assert!(env.db.queue(child).unwrap().is_empty());
    assert!(env.db.subagent_queue().unwrap().is_empty());
    assert_eq!(
        env.db
            .fail_queued_native_prompts(child, (turn.id, owner), "again")
            .unwrap(),
        None
    );
}

#[test]
fn a_spawn_that_tells_the_parent_itself_leaves_no_report() {
    let mut env = env();
    let (parent, _) = env.streaming();
    let child = child(&mut env, &parent);
    let owner = LeaseOwnerId::new();
    let version = env.db.thread(child).unwrap().mutation_version;
    let turn = env
        .db
        .submit_native_task(child, text("Task"), &model(), (version, owner), LIMITS)
        .unwrap()
        .submitted()
        .unwrap()
        .turn()
        .unwrap()
        .0;

    assert_eq!(
        env.db
            .fail_opened_native_turn(turn.id, "no model", false)
            .unwrap(),
        None
    );
    assert_eq!(env.db.native_report_parent(turn.id).unwrap(), None);
    assert!(!env.db.native_work_pending(child).unwrap());
}

#[test]
fn deleting_the_parent_empties_its_queue() {
    let mut env = env();
    let (parent, turn) = env.streaming();
    let owner = LeaseOwnerId::new();
    let child = child(&mut env, &parent);
    queue_task(&mut env, child, owner);
    assert!(env.db.native_work_pending(child).unwrap());
    let version = env.version(&parent);
    env.db
        .close_turn(turn.id, None, TurnState::Cancelled, None, version)
        .unwrap();

    env.db.delete_thread(parent.id).unwrap();

    assert!(env.db.subagent_queue().unwrap().is_empty());
}

#[test]
fn the_migration_queues_the_children_that_waited_in_memory() {
    let mut env = env();
    let (parent, _) = env.streaming();
    let child = child(&mut env, &parent);
    let owner = LeaseOwnerId::new();
    let version = env.db.thread(child).unwrap().mutation_version;
    let turn = env
        .db
        .submit_native_task(child, text("Task"), &model(), (version, owner), LIMITS)
        .unwrap()
        .submitted()
        .unwrap()
        .turn()
        .unwrap()
        .0;
    let version = env.db.thread(child).unwrap().mutation_version;
    env.db
        .submit_subagent_prompt(
            (child, parent.id),
            text("Follow-up"),
            &model(),
            (version, owner),
            (LIMITS, None),
        )
        .unwrap();
    let version = env.db.thread(child).unwrap().mutation_version;
    env.db
        .close_turn(turn.id, None, TurnState::Cancelled, None, version)
        .unwrap();
    assert_eq!(order(&env), [child]);

    rusqlite::Connection::open(env.db_path())
        .unwrap()
        .execute_batch(
            "ALTER TABLE turns DROP COLUMN native_start_failed;
             DROP TABLE subagent_queue_parents;
             DROP TABLE subagent_queue;
             DELETE FROM schema_migrations WHERE version >= 64;
             PRAGMA user_version = 63;",
        )
        .unwrap();
    env.reopen();

    let queued = env.db.subagent_queue().unwrap();
    assert_eq!(queued.len(), 1);
    assert_eq!(
        (queued[0].child, queued[0].parent, queued[0].owner),
        (child, parent.id, None)
    );
    assert!(queued[0].task.is_none());
}
