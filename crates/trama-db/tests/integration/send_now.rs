//! A transferência do enviar agora entre executores, observada por conexões independentes.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;

use std::sync::Arc;
use std::time::Duration;

use common::{env, model, text};
use trama_core::{Effort, LeaseOwnerId, Role, StopReason, TurnId, TurnState};
use trama_db::{Db, DbError, ModelChoice, SendNowRequest, TurnReply};

const TTL: Duration = Duration::from_secs(30);

fn request(prompt: &str) -> SendNowRequest {
    SendNowRequest {
        turn: TurnId::new(),
        owner: LeaseOwnerId::new(),
        model: model(),
        content: text(prompt),
        environments: None,
        skill: None,
    }
}

#[test]
fn a_live_owner_finishes_with_its_partial_before_the_reserved_substitute_opens() {
    let mut env = env();
    let (thread, turn) = env.streaming();
    let owner = LeaseOwnerId::new();
    env.db.claim_turn(turn.id, owner, TTL).unwrap();
    let version = env.version(&thread);
    env.db
        .submit_prompt(thread.id, text("fila"), model(), version)
        .unwrap();
    let mut other = Db::open(&env.db_path(), Arc::clone(&env.clock)).unwrap();
    let mut request = request("agora");
    request.model.effort = Some(Effort::High);
    let before = env.version(&thread);

    assert!(
        other
            .request_send_now(thread.id, &request, before)
            .unwrap()
            .is_none()
    );
    assert_eq!(env.db.open_turn(thread.id).unwrap().unwrap().id, turn.id);
    assert!(env.db.turn_cancel_requested(turn.id).unwrap());
    let version = env.version(&thread);
    assert!(env.db.deliver_queue(turn.id, version).unwrap().is_empty());
    assert_eq!(env.version(&thread), version);
    assert_eq!(env.db.queue(thread.id).unwrap()[0].content, text("fila"));
    let closed = env
        .db
        .close_turn(
            turn.id,
            Some(TurnReply::Append(text("parcial"))),
            TurnState::Completed {
                stop: StopReason::EndTurn,
            },
            None,
            version,
        )
        .unwrap();

    assert_eq!(closed.state, TurnState::Cancelled);
    let version = env.version(&thread);
    let next = other
        .request_send_now(thread.id, &request, version)
        .unwrap()
        .unwrap();
    assert_eq!(next.id, request.turn);
    assert_eq!(next.model, request.model);
    assert_eq!(env.version(&thread), version);
    assert_eq!(
        env.db.turn_lease(next.id).unwrap().unwrap().owner,
        request.owner
    );
    assert_eq!(env.db.queued_turn_after(turn.id, owner).unwrap(), None);
    let transcript = env.db.load_transcript(thread.id).unwrap();
    assert_eq!(transcript.turns[0].messages[1].content, text("parcial"));
    assert_eq!(
        transcript.turns[1]
            .messages
            .iter()
            .map(|m| m.content.clone())
            .collect::<Vec<_>>(),
        [text("fila"), text("agora")]
    );
    assert!(
        transcript.turns[1]
            .messages
            .iter()
            .all(|m| m.role == Role::User)
    );
    assert!(env.db.queue(thread.id).unwrap().is_empty());
}

#[test]
fn an_idle_unclaimed_or_expired_turn_needs_no_acknowledgement() {
    for state in ["idle", "unclaimed", "expired"] {
        let mut env = env();
        let (thread, old) = env.prompted();
        if state == "idle" {
            let version = env.version(&thread);
            env.db
                .advance_turn(old.id, TurnState::Cancelled, None, version)
                .unwrap();
        } else if state == "expired" {
            env.db.claim_turn(old.id, LeaseOwnerId::new(), TTL).unwrap();
            env.clock.advance(30_001);
        }
        let request = request("agora");
        let version = env.version(&thread);
        let opened = env
            .db
            .request_send_now(thread.id, &request, version)
            .unwrap()
            .unwrap();
        assert_eq!(opened.id, request.turn);
        assert_eq!(env.db.turn(old.id).unwrap().state, TurnState::Cancelled);
        assert_eq!(
            env.db.turn_lease(opened.id).unwrap().unwrap().owner,
            request.owner
        );
    }
}

#[test]
fn a_stale_request_writes_neither_a_cancellation_nor_a_prompt() {
    let mut env = env();
    let (thread, turn) = env.streaming();
    env.db
        .claim_turn(turn.id, LeaseOwnerId::new(), TTL)
        .unwrap();
    let before = env.db.load_transcript(thread.id).unwrap();
    assert!(matches!(
        env.db
            .request_send_now(thread.id, &request("agora"), thread.mutation_version),
        Err(DbError::Conflict { .. })
    ));
    assert!(!env.db.turn_cancel_requested(turn.id).unwrap());
    assert_eq!(env.db.load_transcript(thread.id).unwrap(), before);
}

#[test]
fn competing_sends_are_serialized_without_overwriting_either_prompt() {
    let mut env = env();
    let (thread, old) = env.streaming();
    env.db.claim_turn(old.id, LeaseOwnerId::new(), TTL).unwrap();
    let a = request("A");
    let b = request("B");
    let version = env.version(&thread);
    assert!(
        env.db
            .request_send_now(thread.id, &a, version)
            .unwrap()
            .is_none()
    );
    let version = env.version(&thread);
    assert!(
        env.db
            .request_send_now(thread.id, &b, version)
            .unwrap()
            .is_none()
    );
    assert_eq!(env.version(&thread), version);
    env.db
        .advance_turn(old.id, TurnState::Cancelled, None, version)
        .unwrap();
    let version = env.version(&thread);
    assert!(
        env.db
            .request_send_now(thread.id, &b, version)
            .unwrap()
            .is_none()
    );
    let version = env.version(&thread);
    env.db
        .advance_turn(a.turn, TurnState::Cancelled, None, version)
        .unwrap();
    let version = env.version(&thread);
    assert_eq!(
        env.db
            .request_send_now(thread.id, &a, version)
            .unwrap()
            .unwrap()
            .state,
        TurnState::Cancelled
    );
    assert_eq!(
        env.db
            .request_send_now(thread.id, &b, version)
            .unwrap()
            .unwrap()
            .id,
        b.turn
    );
    let transcript = env.db.load_transcript(thread.id).unwrap();
    assert_eq!(transcript.turns.len(), 3);
    assert_eq!(transcript.turns[1].messages[0].content, text("A"));
    assert_eq!(transcript.turns[2].messages[0].content, text("B"));
}

#[test]
fn recovery_keeps_the_pending_senders_reservation_and_saved_partial() {
    for recovery in ["poll", "claim", "close"] {
        let mut env = env();
        let (thread, old) = env.streaming();
        env.db.claim_turn(old.id, LeaseOwnerId::new(), TTL).unwrap();
        let version = env.version(&thread);
        env.db
            .append_message(old.id, Role::Assistant, text("parcial"), version)
            .unwrap();
        let request = request("agora");
        let version = env.version(&thread);
        assert!(
            env.db
                .request_send_now(thread.id, &request, version)
                .unwrap()
                .is_none()
        );
        env.clock.advance(30_001);
        if recovery == "claim" {
            env.db
                .close_expired_turn_for(thread.id, LeaseOwnerId::new())
                .unwrap()
                .unwrap();
        } else if recovery == "close" {
            env.db.close_expired_turn(thread.id).unwrap().unwrap();
        } else {
            let version = env.version(&thread);
            assert_eq!(
                env.db
                    .request_send_now(thread.id, &request, version)
                    .unwrap()
                    .unwrap()
                    .id,
                request.turn
            );
        }
        assert_eq!(env.db.turn(old.id).unwrap().state, TurnState::Cancelled);
        assert_eq!(
            env.db.turn_lease(request.turn).unwrap().unwrap().owner,
            request.owner
        );
        let transcript = env.db.load_transcript(thread.id).unwrap();
        assert_eq!(transcript.turns[0].messages[1].content, text("parcial"));
    }
}

#[test]
fn a_direct_send_cannot_forget_a_cooperative_send_that_was_already_accepted() {
    let mut env = env();
    let (thread, old) = env.streaming();
    env.db.claim_turn(old.id, LeaseOwnerId::new(), TTL).unwrap();
    let request = request("A");
    let version = env.version(&thread);
    assert!(
        env.db
            .request_send_now(thread.id, &request, version)
            .unwrap()
            .is_none()
    );

    let version = env.version(&thread);
    let (last, _) = env
        .db
        .send_now(thread.id, text("B"), model(), version)
        .unwrap();

    let transcript = env.db.load_transcript(thread.id).unwrap();
    assert_eq!(transcript.turns.len(), 3);
    assert_eq!(transcript.turns[1].turn.id, request.turn);
    assert_eq!(transcript.turns[1].turn.state, TurnState::Cancelled);
    assert_eq!(transcript.turns[1].messages[0].content, text("A"));
    assert_eq!(transcript.turns[2].turn.id, last.id);
    assert_eq!(transcript.turns[2].messages[0].content, text("B"));
    let version = env.version(&thread);
    assert_eq!(
        env.db
            .request_send_now(thread.id, &request, version)
            .unwrap()
            .unwrap()
            .state,
        TurnState::Cancelled
    );
}

#[test]
fn recovery_in_the_same_runtime_does_not_leave_the_successor_to_the_interrupted_handle() {
    let mut env = env();
    let (thread, old) = env.streaming();
    let owner = LeaseOwnerId::new();
    env.db.claim_turn(old.id, owner, TTL).unwrap();
    let version = env.version(&thread);
    env.db
        .submit_prompt(thread.id, text("fila"), model(), version)
        .unwrap();
    env.clock.advance(30_001);

    env.db
        .close_expired_turn_for(thread.id, owner)
        .unwrap()
        .unwrap();

    let next = env.db.open_turn(thread.id).unwrap().unwrap();
    assert_eq!(env.db.turn_lease(next.id).unwrap().unwrap().owner, owner);
    assert_eq!(env.db.queued_turn_after(old.id, owner).unwrap(), None);
}

#[test]
fn archiving_while_cancelling_preserves_the_requested_prompt_in_the_queue_once() {
    let mut env = env();
    let (thread, old) = env.streaming();
    env.db.claim_turn(old.id, LeaseOwnerId::new(), TTL).unwrap();
    let request = request("agora");
    let version = env.version(&thread);
    assert!(
        env.db
            .request_send_now(thread.id, &request, version)
            .unwrap()
            .is_none()
    );
    let version = env.version(&thread);
    env.db.set_archived(thread.id, true, version).unwrap();
    let version = env.version(&thread);
    env.db
        .advance_turn(old.id, TurnState::Cancelled, None, version)
        .unwrap();
    assert!(env.db.open_turn(thread.id).unwrap().is_none());
    let version = env.version(&thread);
    assert!(matches!(
        env.db.request_send_now(thread.id, &request, version),
        Err(DbError::ThreadArchived { .. })
    ));
    env.db.set_archived(thread.id, false, version).unwrap();
    let version = env.version(&thread);
    assert!(matches!(
        env.db.request_send_now(thread.id, &request, version),
        Err(DbError::TurnClosed { .. })
    ));
    assert_eq!(
        env.db
            .queue(thread.id)
            .unwrap()
            .iter()
            .map(|m| m.content.clone())
            .collect::<Vec<_>>(),
        [text("agora")]
    );
}

#[test]
fn only_recording_a_new_send_now_with_a_model_leaves_the_default() {
    let mut env = env();
    let (thread, turn) = env.streaming();
    env.db
        .claim_turn(turn.id, LeaseOwnerId::new(), TTL)
        .unwrap();
    env.db.set_model_follows_default(thread.id, true).unwrap();

    let first = request("primeiro");
    let second = request("segundo");
    let choice = ModelChoice::asked(model());
    let mut other = Db::open(&env.db_path(), Arc::clone(&env.clock)).unwrap();
    for pending in [&first, &second] {
        let version = env.version(&thread);
        assert!(
            other
                .request_send_now_with_drafts(
                    thread.id,
                    pending,
                    version,
                    None,
                    (None, Some(&choice))
                )
                .unwrap()
                .is_none()
        );
        if pending.turn == first.turn {
            assert!(!env.db.model_follows_default(thread.id).unwrap());
            env.db.set_model_follows_default(thread.id, true).unwrap();
        }
    }
    assert!(env.db.model_follows_default(thread.id).unwrap());

    let version = env.version(&thread);
    assert!(
        other
            .request_send_now_with_drafts(thread.id, &first, version, None, (None, Some(&choice)))
            .unwrap()
            .is_none()
    );
    assert!(env.db.model_follows_default(thread.id).unwrap());
}
