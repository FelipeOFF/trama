//! A reserva dos turnos (H10): quem executa um turno o reserva com dono e prazo e renova a reserva
//! enquanto ele anda; um turno aberto com a reserva vencida é encerrado por quem o encontra.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::time::Duration;

use common::{START, env, model, text};
use trama_core::{
    FailureCategory, LeaseOwnerId, Role, StopReason, Timestamp, TurnLease, TurnState,
};
use trama_db::{DbError, INTERRUPTED};

const TTL: Duration = Duration::from_secs(30);

const fn at(offset: i64) -> Timestamp {
    Timestamp::from_millis(START.as_millis() + offset)
}

fn interrupted() -> TurnState {
    TurnState::Failed {
        category: FailureCategory::Internal,
        message: INTERRUPTED.to_owned(),
        resume_at: None,
    }
}

#[test]
fn the_owner_reserves_an_open_turn_until_the_deadline_and_renewing_moves_it() {
    let mut env = env();
    let (_, turn) = env.streaming();
    let owner = LeaseOwnerId::new();
    assert_eq!(env.db.turn_lease(turn.id).unwrap(), None);

    let claimed = env.db.claim_turn(turn.id, owner, TTL).unwrap();
    assert_eq!(
        claimed,
        TurnLease {
            owner,
            expires_at: at(30_000)
        }
    );
    assert_eq!(env.db.turn_lease(turn.id).unwrap(), Some(claimed));

    env.clock.advance(10_000);
    let renewed = env.db.renew_turn_lease(turn.id, owner, TTL).unwrap();
    assert_eq!(renewed.expires_at, at(40_000));
    assert_eq!(env.db.turn_lease(turn.id).unwrap(), Some(renewed));
    assert_eq!(env.db.claim_turn(turn.id, owner, TTL).unwrap(), renewed);
}

#[test]
fn a_turn_reserved_by_another_owner_is_refused_and_its_lease_cannot_be_renewed() {
    let mut env = env();
    let (_, turn) = env.streaming();
    let owner = LeaseOwnerId::new();
    let other = LeaseOwnerId::new();
    env.db.claim_turn(turn.id, owner, TTL).unwrap();

    assert!(matches!(
        env.db.claim_turn(turn.id, other, TTL),
        Err(DbError::TurnLeased { owner: holder, .. }) if holder == owner.to_string()
    ));
    assert!(matches!(
        env.db.renew_turn_lease(turn.id, other, TTL),
        Err(DbError::LeaseLost { .. })
    ));
    assert!(matches!(
        env.db.renew_turn_lease(turn.id, owner, Duration::MAX),
        Ok(TurnLease { expires_at, .. }) if expires_at == Timestamp::from_millis(i64::MAX)
    ));
}

#[test]
fn a_finished_turn_is_neither_reserved_nor_renewed() {
    let mut env = env();
    let (thread, turn) = env.streaming();
    let owner = LeaseOwnerId::new();
    env.db.claim_turn(turn.id, owner, TTL).unwrap();
    let version = env.version(&thread);
    env.db
        .advance_turn(turn.id, TurnState::Cancelled, None, version)
        .unwrap();

    assert!(matches!(
        env.db.claim_turn(turn.id, owner, TTL),
        Err(DbError::TurnClosed { .. })
    ));
    assert!(matches!(
        env.db.renew_turn_lease(turn.id, owner, TTL),
        Err(DbError::LeaseLost { .. })
    ));
}

#[test]
fn an_open_turn_whose_lease_expired_fails_as_interrupted_and_keeps_the_partial() {
    let mut env = env();
    let (thread, turn) = env.streaming();
    env.db
        .claim_turn(turn.id, LeaseOwnerId::new(), TTL)
        .unwrap();
    let version = env.version(&thread);
    env.db
        .append_message(turn.id, Role::Assistant, text("Olá"), version)
        .unwrap();

    env.clock.advance(30_000);
    assert_eq!(env.db.close_expired_turn(thread.id).unwrap(), None);
    assert_eq!(env.db.open_turn(thread.id).unwrap().unwrap().id, turn.id);

    env.clock.advance(1);
    let version = env.version(&thread);
    let closed = env.db.close_expired_turn(thread.id).unwrap().unwrap();

    assert_eq!(closed.id, turn.id);
    assert_eq!(closed.state, interrupted());
    assert_eq!(closed.finished_at, Some(at(30_001)));
    assert!(env.version(&thread) > version);
    assert_eq!(env.db.open_turn(thread.id).unwrap(), None);
    let transcript = env.db.load_transcript(thread.id).unwrap();
    let messages: Vec<_> = transcript.turns[0]
        .messages
        .iter()
        .map(|message| (message.role, message.content.clone()))
        .collect();
    assert_eq!(
        messages,
        [
            (Role::User, text("primeiro")),
            (Role::Assistant, text("Olá"))
        ]
    );
    assert_eq!(env.db.close_expired_turn(thread.id).unwrap(), None);
}

#[test]
fn the_queue_of_an_interrupted_turn_opens_the_next_turn() {
    let mut env = env();
    let (thread, turn) = env.streaming();
    env.db
        .claim_turn(turn.id, LeaseOwnerId::new(), TTL)
        .unwrap();
    let version = env.version(&thread);
    env.db
        .submit_prompt(thread.id, text("segundo"), model(), version)
        .unwrap()
        .queued()
        .unwrap();

    env.clock.advance(31_000);
    env.db.close_expired_turn(thread.id).unwrap().unwrap();

    let next = env.db.open_turn(thread.id).unwrap().unwrap();
    assert_ne!(next.id, turn.id);
    assert_eq!(next.state, TurnState::Pending);
    assert_eq!(env.db.turn_lease(next.id).unwrap(), None);
    let transcript = env.db.load_transcript(thread.id).unwrap();
    assert_eq!(transcript.turns[1].messages[0].content, text("segundo"));
}

#[test]
fn the_turn_the_queue_opens_when_a_reserved_turn_ends_stays_reserved_for_the_same_owner() {
    let mut env = env();
    let (thread, turn) = env.streaming();
    let owner = LeaseOwnerId::new();
    env.db.claim_turn(turn.id, owner, TTL).unwrap();
    let version = env.version(&thread);
    env.db
        .submit_prompt(thread.id, text("segundo"), model(), version)
        .unwrap()
        .queued()
        .unwrap();

    env.clock.advance(5_000);
    let version = env.version(&thread);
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

    let next = env.db.open_turn(thread.id).unwrap().unwrap();
    assert_ne!(next.id, turn.id);
    assert_eq!(
        env.db.queued_turn_after(turn.id, owner).unwrap(),
        Some(next.clone())
    );
    assert_eq!(
        env.db
            .queued_turn_after(turn.id, LeaseOwnerId::new())
            .unwrap(),
        None
    );
    assert_eq!(
        env.db.turn_lease(next.id).unwrap(),
        Some(TurnLease {
            owner,
            expires_at: at(35_000)
        })
    );
    assert_eq!(env.db.claim_turn(next.id, owner, TTL).unwrap().owner, owner);
    assert!(matches!(
        env.db.claim_turn(next.id, LeaseOwnerId::new(), TTL),
        Err(DbError::TurnLeased { .. })
    ));

    let version = env.version(&thread);
    let (replacement, _) = env
        .db
        .send_now(thread.id, text("agora"), model(), version)
        .unwrap();
    env.db.claim_turn(replacement.id, owner, TTL).unwrap();
    assert_eq!(env.db.queued_turn_after(turn.id, owner).unwrap(), None);
    assert_eq!(env.db.queued_turn_after(next.id, owner).unwrap(), None);
}

#[test]
fn the_turn_the_queue_opens_when_an_unreserved_turn_ends_stays_unreserved() {
    let mut env = env();
    let (thread, turn) = env.streaming();
    let version = env.version(&thread);
    env.db
        .submit_prompt(thread.id, text("segundo"), model(), version)
        .unwrap()
        .queued()
        .unwrap();

    let version = env.version(&thread);
    env.db
        .advance_turn(turn.id, TurnState::Cancelled, None, version)
        .unwrap();

    let next = env.db.open_turn(thread.id).unwrap().unwrap();
    assert_eq!(env.db.turn_lease(next.id).unwrap(), None);
}

#[test]
fn whoever_closes_an_expired_turn_for_itself_gets_the_turn_the_queue_opens() {
    let mut env = env();
    let (thread, turn) = env.streaming();
    env.db
        .claim_turn(turn.id, LeaseOwnerId::new(), TTL)
        .unwrap();
    let version = env.version(&thread);
    env.db
        .submit_prompt(thread.id, text("segundo"), model(), version)
        .unwrap()
        .queued()
        .unwrap();
    let closer = LeaseOwnerId::new();

    env.clock.advance(30_000);
    assert_eq!(
        env.db.close_expired_turn_for(thread.id, closer).unwrap(),
        None
    );
    env.clock.advance(1);
    let closed = env
        .db
        .close_expired_turn_for(thread.id, closer)
        .unwrap()
        .unwrap();

    assert_eq!((closed.id, closed.state), (turn.id, interrupted()));
    let next = env.db.open_turn(thread.id).unwrap().unwrap();
    assert_eq!(
        env.db.turn_lease(next.id).unwrap(),
        Some(TurnLease {
            owner: closer,
            expires_at: at(60_001)
        })
    );
    let transcript = env.db.load_transcript(thread.id).unwrap();
    assert_eq!(transcript.turns[1].messages[0].content, text("segundo"));
}

#[test]
fn a_turn_nobody_reserved_counts_as_reserved_for_thirty_seconds_after_it_opened() {
    let mut env = env();
    let (thread, turn) = env.prompted();

    env.clock.advance(30_000);
    assert_eq!(env.db.close_expired_turn(thread.id).unwrap(), None);

    env.clock.advance(1);
    let closed = env.db.close_expired_turn(thread.id).unwrap().unwrap();
    assert_eq!(closed.id, turn.id);
    assert_eq!(closed.state, interrupted());
}

#[test]
fn a_waiting_turn_with_an_expired_lease_is_interrupted_too() {
    let mut env = env();
    let (thread, turn) = env.streaming();
    env.db
        .claim_turn(turn.id, LeaseOwnerId::new(), TTL)
        .unwrap();
    let version = env.version(&thread);
    env.db
        .hit_usage_limit(turn.id, Some(at(3_600_000)), true, "limite", version)
        .unwrap();

    env.clock.advance(60_000);
    let closed = env.db.close_expired_turn(thread.id).unwrap().unwrap();

    assert_eq!(closed.state, interrupted());
}

#[test]
fn a_thread_without_an_open_turn_has_nothing_to_close() {
    let mut env = env();
    let idle = env.thread();

    assert_eq!(env.db.close_expired_turn(idle.id).unwrap(), None);
    assert!(matches!(
        env.db.close_expired_turn(trama_core::ThreadId::new()),
        Err(DbError::NotFound { .. })
    ));
    assert!(matches!(
        env.db
            .claim_turn(trama_core::TurnId::new(), LeaseOwnerId::new(), TTL),
        Err(DbError::NotFound { .. })
    ));
    assert!(matches!(
        env.db.turn_lease(trama_core::TurnId::new()),
        Err(DbError::NotFound { .. })
    ));
}

#[test]
fn the_streaming_turns_count_only_those_with_a_live_lease_in_any_process() {
    let mut env = env();
    assert_eq!(env.db.streaming_turns().unwrap(), 0);
    let (_, first) = env.streaming();
    let (_, second) = env.streaming();
    let (_, pending) = env.prompted();
    let (waiting_thread, waiting) = env.streaming();
    // Um turno em `streaming` que ninguém reservou conta enquanto o prazo de quem o abriu
    // reservá-lo não passou, como nos turnos abertos do checkout (K04).
    assert_eq!(env.db.streaming_turns().unwrap(), 3);

    env.db
        .claim_turn(first.id, LeaseOwnerId::new(), TTL)
        .unwrap();
    env.db
        .claim_turn(second.id, LeaseOwnerId::new(), Duration::from_secs(10))
        .unwrap();
    env.db
        .claim_turn(pending.id, LeaseOwnerId::new(), TTL)
        .unwrap();
    env.db
        .claim_turn(waiting.id, LeaseOwnerId::new(), TTL)
        .unwrap();
    let version = env.version(&waiting_thread);
    env.db
        .hit_usage_limit(waiting.id, Some(at(3_600_000)), true, "limite", version)
        .unwrap();
    assert_eq!(env.db.streaming_turns().unwrap(), 2);

    // A reserva vale até o instante do prazo, inclusive.
    env.clock.advance(10_000);
    assert_eq!(env.db.streaming_turns().unwrap(), 2);
    env.clock.advance(1);
    assert_eq!(env.db.streaming_turns().unwrap(), 1);
}
