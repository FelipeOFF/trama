#![cfg(test)]

//! Parar o trabalho do agente: um terminal, uma tool call ou um subagente (G04, G10).

use crate::common;

use common::{FakeAgent, Script, collect, eventually, next, session, within};
use serde_json::json;
use trama_acp::{CancellationToken, Error, Outcome, TurnEnd, TurnEvent};
use trama_core::StopReason;
use trama_core::external::{ExternalEvent, Patch, TerminalExit, TerminalPatch};

#[tokio::test]
async fn a_terminal_of_the_agent_can_be_cancelled_in_the_middle_of_the_turn() {
    let fake = FakeAgent::new(
        Script::new()
            .handshake()
            .new_session("sess-1")
            .accept_prompt("user-1")
            .running("sess-1")
            .update(
                "sess-1",
                json!({"sessionUpdate": "terminal_update", "terminalId": "term-1", "command": "sleep 99"}),
            )
            .expect("terminal/cancel")
            .reply(json!({}))
            .update(
                "sess-1",
                json!({"sessionUpdate": "terminal_update", "terminalId": "term-1", "exitStatus": {"signal": "SIGTERM"}}),
            )
            .idle("sess-1", Some("end_turn")),
    );
    let (_agent, session) = session(&fake).await;
    let mut stream = session.prompt("Oi", CancellationToken::new()).unwrap();

    next(&mut stream).await;
    within(session.cancel_terminal(&"term-1".into()))
        .await
        .unwrap();
    let rest = collect(stream).await;

    assert_eq!(
        fake.params("terminal/cancel"),
        [json!({"sessionId": "sess-1", "terminalId": "term-1"})]
    );
    assert_eq!(
        rest[0],
        TurnEvent::External(ExternalEvent::Terminal(TerminalPatch {
            exit_status: Patch::Set(TerminalExit {
                exit_code: None,
                signal: Some("SIGTERM".to_owned()),
            }),
            ..TerminalPatch::new("term-1")
        }))
    );
    assert!(
        matches!(
            rest.last(),
            Some(TurnEvent::End(TurnEnd {
                outcome: Outcome::Completed {
                    stop: StopReason::EndTurn
                },
                ..
            }))
        ),
        "{rest:?}"
    );
}

#[tokio::test]
async fn cancelling_a_tool_call_goes_to_the_agent_and_its_refusal_comes_back() {
    let fake = FakeAgent::new(
        Script::new()
            .handshake()
            .new_session("sess-1")
            .expect("tool_call/cancel")
            .reply(json!({}))
            .expect("tool_call/cancel")
            .fail(-32602, "tool call is not cancellable"),
    );
    let (_agent, session) = session(&fake).await;

    let cancelled = within(session.cancel_tool_call(&"call-1".into())).await;
    let refused = within(session.cancel_tool_call(&"call-2".into())).await;

    assert!(cancelled.is_ok(), "{cancelled:?}");
    assert!(
        matches!(
            &refused,
            Err(Error::Rejected { method: "tool_call/cancel", code: -32602, message })
                if message == "tool call is not cancellable"
        ),
        "{refused:?}"
    );
    assert_eq!(
        fake.params("tool_call/cancel"),
        [
            json!({"sessionId": "sess-1", "toolCallId": "call-1"}),
            json!({"sessionId": "sess-1", "toolCallId": "call-2"}),
        ]
    );
}

#[tokio::test]
async fn cancelling_a_subagent_cancels_the_work_of_its_session() {
    let fake = FakeAgent::new(Script::new().handshake().new_session("sess-1"));
    let (_agent, session) = session(&fake).await;

    session.cancel_subagent(&"child-1".into()).unwrap();

    assert_eq!(
        eventually(|| Some(fake.params("session/cancel")).filter(|sent| !sent.is_empty())).await,
        [json!({"sessionId": "child-1"})]
    );
}
