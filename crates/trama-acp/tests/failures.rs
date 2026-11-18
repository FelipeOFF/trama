//! Os erros do agente no turno e o prompt recusado (G08), contra o agente falso.

mod common;

use common::{
    CHECKOUT, FakeAgent, Script, agent_chunk, agent_message, agent_piece, collect, next, session,
    within,
};
use serde_json::{Value, json};
use trama_acp::{CancellationToken, Failure, Outcome, TurnEnd, TurnEvent};
use trama_core::{FailureCategory, StopReason, ThreadId};

/// Um `idle` que termina o turno com `stopReason: error` e este erro.
fn idle_with_error(code: i64, message: &str) -> Value {
    json!({
        "sessionUpdate": "state_update",
        "state": "idle",
        "stopReason": "error",
        "error": {"code": code, "message": message},
    })
}

fn failed(category: FailureCategory, message: &str) -> Outcome {
    Outcome::Failed(Failure::new(category, message))
}

#[tokio::test]
async fn an_error_answer_to_the_prompt_ends_the_turn_failed_with_the_acp_error() {
    let fake = FakeAgent::new(
        Script::new()
            .handshake()
            .new_session("sess-1")
            .expect("session/prompt")
            .fail(-32603, "Internal error"),
    );
    let (_agent, session) = session(&fake).await;

    let events = collect(session.prompt("Oi", CancellationToken::new())).await;

    assert_eq!(
        events,
        [TurnEvent::End(TurnEnd {
            outcome: failed(FailureCategory::Unknown, "ACP error -32603: Internal error"),
            content: vec![],
        })]
    );
}

#[tokio::test]
async fn an_error_stop_reason_ends_the_turn_failed_with_the_acp_error_and_keeps_the_partial() {
    let fake = FakeAgent::new(
        Script::new()
            .handshake()
            .new_session("sess-1")
            .accept_prompt("user-1")
            .running("sess-1")
            .update("sess-1", agent_chunk("agent-1", "Olá"))
            .update("sess-1", idle_with_error(-32099, "Provider unavailable")),
    );
    let (_agent, session) = session(&fake).await;

    let events = collect(session.prompt("Oi", CancellationToken::new())).await;

    assert_eq!(
        events,
        [
            agent_piece("agent-1", "Olá"),
            TurnEvent::End(TurnEnd {
                outcome: failed(
                    FailureCategory::Unknown,
                    "ACP error -32099: Provider unavailable"
                ),
                content: vec![agent_message("agent-1", "Olá")],
            }),
        ]
    );
}

#[tokio::test]
async fn the_auth_required_error_ends_the_turn_as_an_authentication_failure() {
    let fake = FakeAgent::new(
        Script::new()
            .handshake()
            .new_session("sess-1")
            .expect("session/prompt")
            .fail(-32000, "Authentication required")
            .accept_prompt("user-2")
            .running("sess-1")
            .update("sess-1", idle_with_error(-32000, "Authentication required")),
    );
    let (_agent, session) = session(&fake).await;
    let expected = [TurnEvent::End(TurnEnd {
        outcome: failed(
            FailureCategory::Authentication,
            "ACP error -32000: Authentication required",
        ),
        content: vec![],
    })];

    let refused = collect(session.prompt("Oi", CancellationToken::new())).await;
    let stopped = collect(session.prompt("Oi", CancellationToken::new())).await;

    assert_eq!(refused, expected, "no erro do session/prompt");
    assert_eq!(stopped, expected, "no stopReason do idle");
}

/// A recusa de um prompt numa sessão que ainda trabalha.
const BUSY: &str = "a sessão do agente ainda está trabalhando ou esperando uma ação da pessoa. \
                    Nada foi enviado; tente de novo quando esse trabalho acabar.";

#[tokio::test]
async fn a_prompt_while_the_turn_is_open_is_refused_without_sending_and_the_open_turn_goes_on() {
    let fake = FakeAgent::new(
        Script::new()
            .handshake()
            .new_session("sess-1")
            .accept_prompt("user-1")
            .running("sess-1")
            .update("sess-1", agent_chunk("agent-1", "Olá")),
    );
    let (_agent, session) = session(&fake).await;
    let mut open = session.prompt("Oi", CancellationToken::new());
    assert_eq!(next(&mut open).await, Some(agent_piece("agent-1", "Olá")));

    let refused = collect(session.prompt("De novo", CancellationToken::new())).await;

    assert_eq!(
        refused,
        [TurnEvent::End(TurnEnd {
            outcome: failed(FailureCategory::Unknown, BUSY),
            content: vec![],
        })]
    );
    assert_eq!(
        fake.params("session/prompt"),
        [json!({"sessionId": "sess-1", "prompt": [{"type": "text", "text": "Oi"}]})]
    );
    drop(open);
}

#[tokio::test]
async fn a_prompt_while_the_agent_works_on_its_own_is_refused_until_it_goes_idle() {
    let fake = FakeAgent::new(
        Script::new()
            .handshake()
            .expect("session/new")
            // Trabalho que o agente começou sozinho, antes de a sessão chegar ao Trama.
            .running("sess-1")
            .reply(json!({"sessionId": "sess-1"}))
            // O trabalho acaba antes da resposta a outro pedido, que serve de marco no fio.
            .expect("session/new")
            .idle("sess-1", None)
            .reply(json!({"sessionId": "sess-2"}))
            .accept_prompt("user-1")
            .running("sess-1")
            .idle("sess-1", Some("end_turn")),
    );
    let (agent, session) = session(&fake).await;

    let refused = collect(session.prompt("Oi", CancellationToken::new())).await;
    within(agent.new_session(ThreadId::new(), CHECKOUT.as_ref()))
        .await
        .unwrap();
    let accepted = collect(session.prompt("Oi", CancellationToken::new())).await;

    assert_eq!(
        refused,
        [TurnEvent::End(TurnEnd {
            outcome: failed(FailureCategory::Unknown, BUSY),
            content: vec![],
        })]
    );
    assert_eq!(
        accepted,
        [TurnEvent::End(TurnEnd {
            outcome: Outcome::Completed {
                stop: StopReason::EndTurn
            },
            content: vec![],
        })]
    );
    assert_eq!(fake.params("session/prompt").len(), 1);
}

#[tokio::test]
async fn falta_de_login_na_abertura_retomada_e_opcoes_tem_categoria_tipada() {
    use trama_acp::{Error, SessionBinding, SessionSetup};
    for method in ["session/new", "session/resume", "session/options"] {
        let fake = FakeAgent::new(
            Script::new()
                .handshake_with(json!({"session": {"options": {}}}))
                .expect(method)
                .fail(-32000, "Entre na conta"),
        );
        let agent = common::start(&fake).await;
        let setup = SessionSetup::new(ThreadId::new(), CHECKOUT);
        let error = match method {
            "session/new" => within(agent.open_session(&setup)).await.unwrap_err(),
            "session/resume" => within(agent.resume_session(
                &setup,
                &SessionBinding {
                    session_id: "sess-1".into(),
                    cwd: CHECKOUT.into(),
                    cursor: None,
                },
            ))
            .await
            .unwrap_err(),
            _ => within(agent.session_options(CHECKOUT.as_ref()))
                .await
                .unwrap_err(),
        };
        assert!(error.to_string().contains("Entre na conta"));
        assert!(matches!(error, Error::Authentication { .. }));
    }
}
