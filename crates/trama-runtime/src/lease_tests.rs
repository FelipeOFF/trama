#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use std::sync::Arc;
use std::time::Duration;

use trama_core::{FailureCategory, FixedClock, ModelRef, Timestamp, Turn, TurnId, TurnState};
use trama_db::{Db, DbError};
use trama_llm::CancellationToken;

use crate::tools::TerminalSettings;
use crate::{Instance, Options, Runtime, RuntimeError, TurnOutcome, acp_turn, provider_turn};

async fn pending() -> (tempfile::TempDir, Runtime, Turn) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("project");
    std::fs::create_dir(&root).unwrap();
    let runtime = Runtime::open_with(
        Instance::at(dir.path().join("instance")),
        Options::default()
            .with_home(dir.path().join("home"))
            .with_env(|_| None)
            .with_clock(FixedClock::at(Timestamp::from_millis(0)))
            .with_turn_lease(Duration::from_secs(30), Duration::from_secs(3_600)),
    )
    .await
    .unwrap();
    let turn = runtime
        .inner
        .db
        .run(move |db| {
            let opened = db.open_workspace(&root)?;
            let thread = db.create_thread(opened.checkout.id, None)?;
            let model = ModelRef {
                provider_id: "test".to_owned(),
                model_id: "test".to_owned(),
                effort: None,
            };
            Ok(db
                .submit_prompt(thread.id, Vec::new(), model, thread.mutation_version)?
                .turn()
                .unwrap()
                .0)
        })
        .await
        .unwrap();
    (dir, runtime, turn)
}

fn recover(runtime: &Runtime, turn: &Turn) -> Turn {
    let mut other = Db::open(
        &runtime.instance().database(),
        FixedClock::at(Timestamp::from_millis(60_000)),
    )
    .unwrap();
    other.close_expired_turn(turn.thread_id).unwrap().unwrap()
}

#[tokio::test]
async fn a_recovered_pending_turn_returns_its_outcome_before_either_runner_can_claim_it() {
    for agent in [false, true] {
        let (_dir, runtime, turn) = pending().await;
        let closed = recover(&runtime, &turn);
        let inner = Arc::clone(&runtime.inner);
        let (events, _) = tokio::sync::mpsc::unbounded_channel();
        let cancel = CancellationToken::new();
        let outcome = if agent {
            acp_turn::run(
                runtime.clone(),
                turn,
                Err(trama_acp::Failure::new(FailureCategory::Internal, "unused")),
                cancel,
                events,
            )
            .await
        } else {
            Box::pin(provider_turn::run(
                inner,
                turn,
                Err(trama_llm::Failure::new(
                    FailureCategory::Internal,
                    None,
                    "unused",
                )),
                provider_turn::TurnStart {
                    settings: provider_turn::TurnSettings {
                        auto_resume: true,
                        compaction: crate::compaction::CompactionSettings::default(),
                        terminal: TerminalSettings::default(),
                        mcp: std::sync::Arc::default(),
                        max_stop_continuations: crate::stop_hook::MAX_STOP_CONTINUATIONS,
                        external_edits: crate::external_edits::ExternalEditsSettings::default(),
                    },
                    environments: crate::environments::TurnEnvironments::default(),
                    runtime: None,
                },
                cancel,
                events,
            ))
            .await
        }
        .unwrap();

        assert_eq!(outcome.turn, closed);
    }
}

#[tokio::test]
async fn recovery_after_claim_and_before_streaming_returns_the_saved_outcome() {
    let (_dir, runtime, turn) = pending().await;
    let (thread, id) = (turn.thread_id, turn.id);
    let result = super::run(&runtime.inner, id, CancellationToken::new(), async {
        let lease = runtime
            .inner
            .db
            .run(move |db| db.turn_lease(id))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(lease.owner, runtime.lease_owner());
        recover(&runtime, &turn);
        let started = runtime
            .inner
            .db
            .write(thread, move |db, version| {
                db.advance_turn(id, TurnState::Streaming, None, version)
            })
            .await;
        assert!(matches!(
            &started,
            Err(RuntimeError::Db(DbError::InvalidTransition { .. }))
        ));
        started.map(|turn| TurnOutcome { turn })
    })
    .await
    .unwrap();

    assert!(matches!(result.turn.state, TurnState::Failed { .. }));
    assert_eq!(
        result.turn,
        runtime.inner.db.run(move |db| db.turn(id)).await.unwrap()
    );
}

#[tokio::test]
async fn an_open_turn_or_an_unknown_turn_keeps_its_original_error() {
    let (_dir, runtime, turn) = pending().await;
    let error = super::run(&runtime.inner, turn.id, CancellationToken::new(), async {
        Err(RuntimeError::Stopped)
    })
    .await
    .unwrap_err();
    assert!(matches!(error, RuntimeError::Stopped));

    let unknown = super::run(
        &runtime.inner,
        TurnId::new(),
        CancellationToken::new(),
        async { panic!("um turno inexistente não deve executar a operação") },
    )
    .await
    .unwrap_err();
    assert!(matches!(
        unknown,
        RuntimeError::Db(DbError::NotFound { .. })
    ));
}
