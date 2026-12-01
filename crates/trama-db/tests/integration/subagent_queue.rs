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

#[test]
fn retrying_a_send_now_queued_before_the_first_turn_does_not_enqueue_twice() {
    let mut env = env();
    let parent = env.thread();
    let child = child(&mut env, &parent);
    let owner = LeaseOwnerId::new();
    queue_task(&mut env, child, owner);
    let request = trama_db::SendNowRequest {
        turn: trama_core::TurnId::new(),
        owner,
        model: model(),
        content: text("Pending Send now"),
        environments: None,
        skill: None,
    };
    let version = env.db.thread(child).unwrap().mutation_version;
    let Some(trama_db::SendNow::Queued(queued)) = env
        .db
        .request_send_now_in_limits(child, &request, version, Some(LIMITS))
        .unwrap()
    else {
        panic!("the request waits behind the first task");
    };
    let version = env.db.thread(child).unwrap().mutation_version;
    assert_eq!(
        env.db
            .request_send_now_in_limits(child, &request, version, Some(LIMITS))
            .unwrap(),
        Some(trama_db::SendNow::Queued(queued.clone()))
    );
    assert_eq!(
        env.db.queue(child).unwrap().as_slice(),
        std::slice::from_ref(&queued)
    );

    env.db.remove_queued(queued.id, version).unwrap();
    let version = env.db.thread(child).unwrap().mutation_version;
    assert_eq!(
        env.db
            .request_send_now_in_limits(child, &request, version, Some(LIMITS))
            .unwrap(),
        Some(trama_db::SendNow::Queued(queued))
    );
    assert!(env.db.queue(child).unwrap().is_empty());
}

#[test]
fn an_archived_first_turn_edit_rejoins_the_queue_after_unarchive() {
    let mut env = env();
    let parent = env.thread();
    let child = child(&mut env, &parent);
    let owner = LeaseOwnerId::new();
    assert!(admit(&mut env, child, owner, LIMITS));
    let previous = &env.db.load_transcript(child).unwrap().turns[0];
    let version = env.db.thread(child).unwrap().mutation_version;
    env.db
        .close_turn(previous.turn.id, None, TurnState::Cancelled, None, version)
        .unwrap();

    let paused = SubagentLimits { total: 0, ..LIMITS };
    let cited = trama_db::TurnEnvironments {
        environments: vec!["staging".to_owned()],
        principal: "staging".to_owned(),
        ..trama_db::TurnEnvironments::default()
    };
    let skill = trama_db::InvokedSkill {
        name: "check".to_owned(),
        path: "check/SKILL.md".into(),
        hooks: None,
    };
    let version = env.db.thread(child).unwrap().mutation_version;
    assert!(matches!(
        env.db
            .edit_message_in_limits(
                child,
                previous.messages[0].id,
                text("Edited task"),
                model(),
                version,
                (Some((paused, owner)), Some(&cited), Some(&skill)),
            )
            .unwrap(),
        trama_db::Edited::Queued(_)
    ));
    let version = env.db.thread(child).unwrap().mutation_version;
    let archived = env.db.set_archived(child, true, version).unwrap();
    assert!(
        env.db
            .fail_queued_native_prompts(child, (None, owner), "Archived")
            .unwrap()
            .is_none()
    );
    assert!(env.db.subagent_queue().unwrap().is_empty());
    assert_eq!(env.db.queue(child).unwrap()[0].content, text("Edited task"));

    let restored = env
        .db
        .set_archived(child, false, archived.mutation_version)
        .unwrap();
    assert!(matches!(
        env.db
            .submit_subagent_prompt(
                (child, parent.id),
                text("New prompt"),
                &model(),
                (restored.mutation_version, owner),
                (paused, None),
            )
            .unwrap(),
        NativePrompt::Deferred(_)
    ));
    let version = env.db.thread(child).unwrap().mutation_version;
    let NativeResume::Started(turn) = env
        .db
        .resume_queued_subagent((child, parent.id), None, (version, owner), LIMITS)
        .unwrap()
    else {
        panic!("the edit follows D30 and runs when a slot is free");
    };
    let transcript = env.db.load_transcript(child).unwrap();
    let contents: Vec<_> = transcript.turns[0]
        .messages
        .iter()
        .map(|message| message.content.clone())
        .collect();
    assert_eq!(contents, [text("Edited task"), text("New prompt")]);
    assert_eq!(env.db.turn_environments(turn.id).unwrap(), Some(cited));
    assert_eq!(env.db.skill_invocations(child).unwrap()[0].turn_id, turn.id);
}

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
    assert_eq!(
        env.db.undelivered_native_reports(TTL).unwrap(),
        [(turn.id, child)]
    );
    let version = env.db.thread(child).unwrap().mutation_version;
    let resumed = env
        .db
        .resume_queued_subagent((child, parent.id), Some(turn.id), (version, gone), LIMITS)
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
        .fail_queued_native_prompts(child, (Some(turn.id), owner), "still no model")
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
            .fail_queued_native_prompts(child, (Some(turn.id), owner), "again")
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
fn a_send_now_left_by_a_lapsed_reservation_waits_at_the_front_of_the_queue() {
    let mut env = env();
    let (first, _) = env.streaming();
    let (second, _) = env.streaming();
    let (gone, app) = (LeaseOwnerId::new(), LeaseOwnerId::new());
    let one = SubagentLimits {
        per_thread: 1,
        total: 1,
    };
    let stopped = child(&mut env, &first);
    assert!(admit(&mut env, stopped, gone, one));
    let previous = env.db.open_turn(stopped).unwrap().unwrap();
    let environments = trama_db::TurnEnvironments {
        environments: vec!["staging".to_owned()],
        principal: "staging".to_owned(),
        divergences: vec!["The checkout has a different commit.".to_owned()],
        block: None,
    };
    let request = trama_db::SendNowRequest {
        turn: trama_core::TurnId::new(),
        owner: app,
        model: model(),
        content: text("Do this instead."),
        environments: Some(environments.clone()),
        skill: Some(trama_db::InvokedSkill {
            name: "check".to_owned(),
            path: "check/SKILL.md".into(),
            hooks: Some(serde_json::json!({ "Stop": [] })),
        }),
    };
    let version = env.db.thread(stopped).unwrap().mutation_version;
    let pending = env
        .db
        .request_send_now_in_limits(stopped, &request, version, Some(one))
        .unwrap();
    assert_eq!(pending, None, "the live turn ends before its replacement");

    // The process of the turn went down; another child took the only slot, and one more waits.
    env.clock.advance(60_000);
    let holder = child(&mut env, &second);
    assert!(admit(&mut env, holder, app, one));
    let waiting = child(&mut env, &second);
    queue_task(&mut env, waiting, app);
    let (_, _, before_send_now) = env.db.subagent_admission().unwrap();

    let version = env.db.thread(stopped).unwrap().mutation_version;
    let sent = env
        .db
        .request_send_now_in_limits(stopped, &request, version, Some(one))
        .unwrap();

    let Some(trama_db::SendNow::Queued(queued)) = sent else {
        panic!("the replacement waits for a slot (L119): {sent:?}");
    };
    assert_eq!(queued.content, text("Do this instead."));
    assert_eq!(env.db.open_turn(stopped).unwrap(), None);
    assert_eq!(
        order(&env),
        [stopped, waiting],
        "the replacement goes before the children waiting"
    );
    let entry = &env.db.subagent_queue().unwrap()[0];
    assert_eq!(
        (entry.owner, entry.resume_model.clone()),
        (Some(app), Some(model()))
    );
    let again = env
        .db
        .request_send_now_in_limits(stopped, &request, version, Some(one))
        .unwrap();
    assert!(
        matches!(again, Some(trama_db::SendNow::Queued(_))),
        "asking again finds it queued"
    );

    let holding = env.db.open_turn(holder).unwrap().unwrap();
    let version = env.db.thread(holder).unwrap().mutation_version;
    env.db
        .close_turn(holding.id, None, TurnState::Cancelled, None, version)
        .unwrap();
    let version = env.db.thread(waiting).unwrap().mutation_version;
    assert!(
        matches!(
            env.db
                .submit_native_task_in_order(
                    waiting,
                    text("Waiting task"),
                    &model(),
                    (version, app),
                    (one, Some(before_send_now))
                )
                .unwrap(),
            NativeTask::Full
        ),
        "a candidate picked before Send now cannot take the priority slot"
    );
    let version = env.db.thread(stopped).unwrap().mutation_version;
    let NativeResume::Started(replacement) = env
        .db
        .resume_queued_subagent((stopped, first.id), Some(previous.id), (version, app), one)
        .unwrap()
    else {
        panic!("the replacement opens when the slot is free");
    };
    assert_send_now_metadata(&env.db, &replacement, environments);
}

fn assert_send_now_metadata(
    db: &trama_db::Db,
    replacement: &trama_core::Turn,
    environments: trama_db::TurnEnvironments,
) {
    assert_eq!(
        db.turn_environments(replacement.id).unwrap(),
        Some(environments)
    );
    let invocations = db.skill_invocations(replacement.thread_id).unwrap();
    assert_eq!(invocations.len(), 1);
    assert_eq!(invocations[0].turn_id, replacement.id);
    assert_eq!(invocations[0].name, "check");
    assert_eq!(
        invocations[0].hooks,
        Some(serde_json::json!({ "Stop": [] }))
    );
}
