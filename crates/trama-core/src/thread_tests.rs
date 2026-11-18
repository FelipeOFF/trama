// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use super::*;
use crate::{FailureCategory, StopReason};

#[test]
fn the_status_is_derived_from_the_last_turn() {
    let resume_at = Timestamp::from_millis(1);
    assert_eq!(ThreadStatus::derive(None), ThreadStatus::Idle);
    for open in [
        TurnState::Pending,
        TurnState::Streaming,
        TurnState::Waiting { resume_at },
    ] {
        assert_eq!(ThreadStatus::derive(Some(&open)), ThreadStatus::Running);
    }
    let failed = TurnState::Failed {
        category: FailureCategory::Authentication,
        message: "chave inválida".to_owned(),
        resume_at: None,
    };
    assert_eq!(ThreadStatus::derive(Some(&failed)), ThreadStatus::Failed);
    let completed = TurnState::Completed {
        stop: StopReason::EndTurn,
    };
    assert_eq!(ThreadStatus::derive(Some(&completed)), ThreadStatus::Idle);
    assert_eq!(
        ThreadStatus::derive(Some(&TurnState::Cancelled)),
        ThreadStatus::Idle
    );
}

#[test]
fn a_new_thread_starts_at_version_zero_and_each_mutation_adds_one() {
    let version = MutationVersion::INITIAL;
    assert_eq!(version.get(), 0);
    assert_eq!(version.next().next(), MutationVersion::new(2));
}
