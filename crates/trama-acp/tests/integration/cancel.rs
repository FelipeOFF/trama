#![cfg(test)]

//! O cancelamento do turno (G08): `session/cancel`, `$/cancel_request`, `session/close` e, em
//! último caso, o reinício do agente, contra o agente falso.

use crate::common;

use common::{
    ANSWERS_THE_CANCEL, ANSWERS_THE_CLOSE, FakeAgent, SHORT, Script, agent_chunk, agent_message,
    agent_piece, collect, next, open_session, session_with_deadlines, start_with_deadlines,
};
use serde_json::json;
use trama_acp::{CancellationToken, Failure, Outcome, StartReason, TurnEnd, TurnEvent};
use trama_core::FailureCategory;

#[tokio::test]
async fn cancelling_before_the_prompt_is_accepted_cancels_the_pending_request_too() {
    let fake = FakeAgent::new(
        Script::new()
            .handshake()
            .new_session("sess-1")
            .expect("session/prompt")
            .expect("session/cancel")
            .expect("$/cancel_request")
            .fail(-32800, "Request cancelled"),
    );
    let (_agent, session) = session_with_deadlines(&fake, ANSWERS_THE_CANCEL).await;
    let cancel = CancellationToken::new();
    let stream = session.prompt("Oi", cancel.clone()).unwrap();

    cancel.cancel();
    let events = collect(stream).await;

    assert_eq!(
        events,
        [TurnEvent::End(TurnEnd {
            outcome: Outcome::Cancelled,
            content: vec![],
        })]
    );
    let prompt = fake
        .received()
        .into_iter()
        .find(|message| message["method"] == "session/prompt")
        .unwrap();
    assert_eq!(
        fake.params("session/cancel"),
        [json!({"sessionId": "sess-1"})]
    );
    assert_eq!(
        fake.params("$/cancel_request"),
        [json!({"requestId": prompt["id"]})]
    );
}

#[tokio::test]
async fn a_session_that_does_not_stop_is_closed_and_the_turn_ends_cancelled_with_the_partial() {
    let fake = FakeAgent::new(
        Script::new()
            .handshake()
            .new_session("sess-1")
            .accept_prompt("user-1")
            .running("sess-1")
            .update("sess-1", agent_chunk("agent-1", "Olá"))
            .expect("session/cancel")
            // O agente ignora o cancelamento até o `session/close`.
            .expect("session/close")
            .reply(json!({})),
    );
    let (_agent, session) = session_with_deadlines(&fake, ANSWERS_THE_CLOSE).await;
    let cancel = CancellationToken::new();
    let mut stream = session.prompt("Oi", cancel.clone()).unwrap();
    assert_eq!(next(&mut stream).await, Some(agent_piece("agent-1", "Olá")));

    cancel.cancel();
    let events = collect(stream).await;

    assert_eq!(
        events,
        [TurnEvent::End(TurnEnd {
            outcome: Outcome::Cancelled,
            content: vec![agent_message("agent-1", "Olá")],
        })]
    );
    assert_eq!(
        fake.params("session/close"),
        [json!({"sessionId": "sess-1"})]
    );
    assert_eq!(fake.params("session/prompt").len(), 1, "nada foi reenviado");
}

#[tokio::test]
async fn an_error_while_closing_restarts_the_agent_and_preserves_the_partial() {
    let fake = FakeAgent::relaunching([
        Script::new()
            .handshake()
            .new_session("sess-1")
            .accept_prompt("user-1")
            .running("sess-1")
            .update("sess-1", agent_chunk("agent-1", "Parcial"))
            .expect("session/cancel")
            .expect("session/close")
            .fail(-32603, "close failed"),
        Script::new().handshake().new_session("replacement"),
    ]);
    let (agent, session) = session_with_deadlines(&fake, ANSWERS_THE_CLOSE).await;
    let cancel = CancellationToken::new();
    let mut stream = session.prompt("Oi", cancel.clone()).unwrap();
    assert_eq!(
        next(&mut stream).await,
        Some(agent_piece("agent-1", "Parcial"))
    );

    cancel.cancel();
    assert_eq!(
        collect(stream).await,
        [TurnEvent::End(TurnEnd {
            outcome: Outcome::Cancelled,
            content: vec![agent_message("agent-1", "Parcial")],
        })]
    );
    let replacement = open_session(&agent).await;
    assert_eq!(replacement.id().as_str(), "replacement");
    assert_eq!(agent.start_reason(), StartReason::CloseFailed);
    assert_eq!(fake.params("session/prompt").len(), 1);
}

#[tokio::test]
async fn closing_a_missing_session_keeps_the_agent_running_and_preserves_the_partial() {
    let fake = FakeAgent::new(
        Script::new()
            .handshake()
            .new_session("sess-1")
            .accept_prompt("user-1")
            .running("sess-1")
            .update("sess-1", agent_chunk("agent-1", "Parcial"))
            .expect("session/cancel")
            .expect("session/close")
            .fail(
                i64::from(agent_client_protocol::ErrorCode::RESOURCE_NOT_FOUND.value()),
                "session not found",
            )
            .new_session("next"),
    );
    let (agent, session) = session_with_deadlines(&fake, ANSWERS_THE_CLOSE).await;
    let cancel = CancellationToken::new();
    let mut stream = session.prompt("Oi", cancel.clone()).unwrap();
    assert_eq!(
        next(&mut stream).await,
        Some(agent_piece("agent-1", "Parcial"))
    );

    cancel.cancel();
    assert_eq!(
        collect(stream).await,
        [TurnEvent::End(TurnEnd {
            outcome: Outcome::Cancelled,
            content: vec![agent_message("agent-1", "Parcial")],
        })]
    );
    let next_session = open_session(&agent).await;
    assert_eq!(next_session.id().as_str(), "next");
    assert_eq!(agent.start_reason(), StartReason::FirstUse);
    assert_eq!(fake.params("initialize").len(), 1);
    assert_eq!(fake.params("session/prompt").len(), 1);
}

#[tokio::test]
async fn a_session_that_does_not_close_restarts_the_agent_and_ends_the_other_sessions_with_why() {
    let fake = FakeAgent::relaunching([
        Script::new()
            .handshake()
            .new_session("sess-1")
            .new_session("sess-2")
            // O turno da outra sessão.
            .accept_prompt("user-a")
            .running("sess-2")
            .update("sess-2", agent_chunk("agent-a", "Outra"))
            // O turno cancelado, que não para nem fecha.
            .accept_prompt("user-b")
            .running("sess-1")
            .update("sess-1", agent_chunk("agent-b", "Olá"))
            .expect("session/cancel")
            .expect("session/close"),
        Script::new().handshake().new_session("sess-3"),
    ]);
    let agent = start_with_deadlines(&fake, SHORT).await;
    let stuck = open_session(&agent).await;
    let other = open_session(&agent).await;
    let mut other_turn = other.prompt("Oi", CancellationToken::new()).unwrap();
    assert_eq!(
        next(&mut other_turn).await,
        Some(agent_piece("agent-a", "Outra"))
    );
    let cancel = CancellationToken::new();
    let mut stuck_turn = stuck.prompt("Oi", cancel.clone()).unwrap();
    assert_eq!(
        next(&mut stuck_turn).await,
        Some(agent_piece("agent-b", "Olá"))
    );

    cancel.cancel();
    let stuck_events = collect(stuck_turn).await;
    let other_events = collect(other_turn).await;
    let replacement = open_session(&agent).await;

    assert_eq!(
        stuck_events,
        [TurnEvent::End(TurnEnd {
            outcome: Outcome::Cancelled,
            content: vec![agent_message("agent-b", "Olá")],
        })]
    );
    assert_eq!(
        other_events,
        [TurnEvent::End(TurnEnd {
            outcome: Outcome::Failed(Failure::new(
                FailureCategory::Unknown,
                "o Trama reiniciou o agente para parar o trabalho de uma sessão que não fechou, o \
                 que encerrou esta resposta. O parcial ficou, e nada foi reenviado."
            )),
            content: vec![agent_message("agent-a", "Outra")],
        })]
    );
    assert_eq!(
        fake.params("session/close"),
        [json!({"sessionId": "sess-1"})]
    );
    assert_eq!(replacement.id().as_str(), "sess-3");
    assert_eq!(agent.start_reason(), StartReason::CloseFailed);
}
