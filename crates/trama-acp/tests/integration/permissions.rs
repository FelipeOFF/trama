#![cfg(test)]

//! Os pedidos de permissão do agente: chegam a quem chama e voltam com a escolha (G12).

use crate::common;

use common::{FakeAgent, Script, collect, eventually, next, session};
use serde_json::{Value, json};
use trama_acp::{
    CancellationToken, Outcome, PermissionAnswer, PermissionKind, PermissionOption,
    PermissionRequest, PermissionSubject, ReplyError, RequestId, TurnEnd, TurnEvent, TurnStream,
};
use trama_core::StopReason;
use trama_core::external::{ExternalEvent, MessageKind, Patch, ToolCallPatch};

/// As quatro opções, na ordem em que o Claude Agent manda.
fn options() -> Value {
    json!([
        {"optionId": "allow-once", "name": "Permitir", "kind": "allow_once"},
        {"optionId": "allow-always", "name": "Sempre permitir", "kind": "allow_always"},
        {"optionId": "reject", "name": "Rejeitar", "kind": "reject_once"},
        {"optionId": "reject-always", "name": "Sempre rejeitar", "kind": "reject_always"},
    ])
}

/// Um `session/request_permission` da sessão sobre a tool call `call-1`.
fn ask(script: Script, id: Value, session: &str) -> Script {
    script.request(
        id,
        "session/request_permission",
        json!({
            "sessionId": session,
            "title": "Rodar cargo test?",
            "description": "O agente quer rodar um comando",
            "subject": {"type": "tool_call", "toolCall": {"toolCallId": "call-1", "title": "cargo test"}},
            "options": options(),
        }),
    )
}

fn turn_start() -> Script {
    Script::new()
        .handshake()
        .new_session("sess-1")
        .accept_prompt("user-1")
        .running("sess-1")
}

fn agent_says(script: Script, text: &str) -> Script {
    script.update(
        "sess-1",
        json!({
            "sessionUpdate": "agent_message_chunk",
            "messageId": "agent-1",
            "content": {"type": "text", "text": text},
        }),
    )
}

/// O próximo evento, que precisa ser um pedido de permissão.
async fn permission(stream: &mut TurnStream) -> PermissionRequest {
    match next(stream).await {
        Some(TurnEvent::Permission(request)) => request,
        other => panic!("esperava um pedido de permissão: {other:?}"),
    }
}

const fn completed(events: &[TurnEvent]) -> bool {
    matches!(
        events.last(),
        Some(TurnEvent::End(TurnEnd {
            outcome: Outcome::Completed {
                stop: StopReason::EndTurn
            },
            ..
        }))
    )
}

#[tokio::test]
async fn a_permission_request_reaches_the_caller_with_the_agent_options_and_returns_the_choice() {
    let script = ask(turn_start(), json!("perm-1"), "sess-1").response(json!("perm-1"));
    let fake = FakeAgent::new(agent_says(script, "Rodei").idle("sess-1", Some("end_turn")));
    let (_agent, session) = session(&fake).await;
    let mut stream = session.prompt("Oi", CancellationToken::new()).unwrap();
    let replies = stream.replies();

    let request = permission(&mut stream).await;
    let refused = replies.permission(&request.id, PermissionAnswer::Selected("bogus".to_owned()));
    replies
        .permission(
            &request.id,
            PermissionAnswer::Selected("allow-once".to_owned()),
        )
        .unwrap();
    let rest = collect(stream).await;

    let option = |option_id: &str, name: &str, kind| PermissionOption {
        option_id: option_id.to_owned(),
        name: name.to_owned(),
        kind,
    };
    assert_eq!(
        request,
        PermissionRequest {
            id: RequestId::Text("perm-1".to_owned()),
            session_id: "sess-1".into(),
            title: "Rodar cargo test?".to_owned(),
            description: Some("O agente quer rodar um comando".to_owned()),
            subject: Some(PermissionSubject::ToolCall(ToolCallPatch {
                title: Patch::Set("cargo test".to_owned()),
                ..ToolCallPatch::new("call-1")
            })),
            options: vec![
                option("allow-once", "Permitir", PermissionKind::AllowOnce),
                option(
                    "allow-always",
                    "Sempre permitir",
                    PermissionKind::AllowAlways
                ),
                option("reject", "Rejeitar", PermissionKind::RejectOnce),
                option(
                    "reject-always",
                    "Sempre rejeitar",
                    PermissionKind::RejectAlways
                ),
            ],
        }
    );
    assert!(
        matches!(&refused, Err(ReplyError::UnknownOption { option_id, .. }) if option_id == "bogus"),
        "{refused:?}"
    );
    assert_eq!(
        fake.answers(&json!("perm-1")),
        [json!({"outcome": {"outcome": "selected", "optionId": "allow-once"}})]
    );
    assert_eq!(
        rest[0],
        TurnEvent::External(ExternalEvent::MessageChunk {
            kind: MessageKind::Agent,
            message_id: "agent-1".to_owned(),
            content: trama_core::external::ExternalContent::Text {
                text: "Rodei".to_owned()
            },
        })
    );
    assert!(completed(&rest), "{rest:?}");
}

#[tokio::test]
async fn dismissing_a_permission_request_answers_cancelled_and_the_turn_goes_on() {
    let script = ask(turn_start(), json!(7), "sess-1").response(json!(7));
    let fake = FakeAgent::new(agent_says(script, "Tudo bem").idle("sess-1", Some("end_turn")));
    let (_agent, session) = session(&fake).await;
    let mut stream = session.prompt("Oi", CancellationToken::new()).unwrap();
    let replies = stream.replies();

    let request = permission(&mut stream).await;
    replies
        .permission(&request.id, PermissionAnswer::Dismissed)
        .unwrap();
    let again = replies.permission(&request.id, PermissionAnswer::Dismissed);
    let rest = collect(stream).await;

    assert_eq!(request.id, RequestId::Number(7));
    assert_eq!(
        again,
        Err(ReplyError::NotPending {
            id: RequestId::Number(7)
        })
    );
    assert_eq!(
        fake.answers(&json!(7)),
        [json!({"outcome": {"outcome": "cancelled"}})]
    );
    assert_eq!(rest.len(), 2, "{rest:?}");
    assert!(completed(&rest), "{rest:?}");
}

#[tokio::test]
async fn pending_permission_requests_are_interrupted_when_the_turn_ends() {
    let script = ask(turn_start(), json!("perm-1"), "sess-1").idle("sess-1", Some("end_turn"));
    let fake = FakeAgent::new(script.response(json!("perm-1")));
    let (_agent, session) = session(&fake).await;
    let stream = session.prompt("Oi", CancellationToken::new()).unwrap();
    let replies = stream.replies();

    let events = collect(stream).await;
    let late = replies.permission(
        &RequestId::Text("perm-1".to_owned()),
        PermissionAnswer::Selected("allow-once".to_owned()),
    );

    assert!(matches!(events[0], TurnEvent::Permission(_)), "{events:?}");
    assert!(completed(&events), "{events:?}");
    assert_eq!(
        late,
        Err(ReplyError::NotPending {
            id: RequestId::Text("perm-1".to_owned())
        })
    );
    assert_eq!(
        eventually(|| Some(fake.answers(&json!("perm-1"))).filter(|answers| !answers.is_empty()))
            .await,
        [json!({"outcome": {"outcome": "cancelled"}})]
    );
}

#[tokio::test]
async fn cancelling_the_turn_interrupts_the_pending_requests_and_the_ones_that_arrive_after() {
    let script = ask(turn_start(), json!("perm-1"), "sess-1")
        .expect("session/cancel")
        .response(json!("perm-1"));
    let script = ask(script, json!("perm-2"), "sess-1")
        .response(json!("perm-2"))
        .idle("sess-1", Some("cancelled"));
    let fake = FakeAgent::new(script);
    let (_agent, session) = session(&fake).await;
    let cancel = CancellationToken::new();
    let mut stream = session.prompt("Oi", cancel.clone()).unwrap();

    permission(&mut stream).await;
    cancel.cancel();
    let events = collect(stream).await;

    let [TurnEvent::End(end)] = &events[..] else {
        panic!("o pedido depois do cancelamento chegou a quem chama: {events:?}");
    };
    assert_eq!(end.outcome, Outcome::Cancelled);
    for id in ["perm-1", "perm-2"] {
        assert_eq!(
            fake.answers(&json!(id)),
            [json!({"outcome": {"outcome": "cancelled"}})],
            "{id}"
        );
    }
}

#[tokio::test]
async fn the_agent_can_withdraw_a_request_before_the_answer() {
    let script = ask(turn_start(), json!("perm-1"), "sess-1")
        .notify("$/cancel_request", json!({"requestId": "perm-1"}))
        .response(json!("perm-1"));
    let fake = FakeAgent::new(agent_says(script, "Deixa").idle("sess-1", Some("end_turn")));
    let (_agent, session) = session(&fake).await;
    let mut stream = session.prompt("Oi", CancellationToken::new()).unwrap();
    let replies = stream.replies();

    let request = permission(&mut stream).await;
    let withdrawn = next(&mut stream).await;
    let late = replies.permission(&request.id, PermissionAnswer::Dismissed);
    let rest = collect(stream).await;

    assert_eq!(
        withdrawn,
        Some(TurnEvent::Withdrawn(RequestId::Text("perm-1".to_owned())))
    );
    assert!(
        matches!(late, Err(ReplyError::NotPending { .. })),
        "{late:?}"
    );
    assert_eq!(
        fake.answers(&json!("perm-1")),
        [json!({"outcome": {"outcome": "cancelled"}})]
    );
    assert!(completed(&rest), "{rest:?}");
}

#[tokio::test]
async fn a_request_with_no_open_turn_is_interrupted_at_once() {
    let script = Script::new().handshake().new_session("sess-1");
    let fake = FakeAgent::new(ask(script, json!("perm-1"), "sess-1").response(json!("perm-1")));
    let (_agent, _session) = session(&fake).await;

    let answers =
        eventually(|| Some(fake.answers(&json!("perm-1"))).filter(|answers| !answers.is_empty()))
            .await;

    assert_eq!(answers, [json!({"outcome": {"outcome": "cancelled"}})]);
}

#[tokio::test]
async fn a_subagent_asks_through_the_turn_of_its_parent_session() {
    let script = turn_start().update(
        "sess-1",
        json!({"sessionUpdate": "subagent_update", "sessionId": "child-1"}),
    );
    let script = script.request(
        json!("perm-1"),
        "session/request_permission",
        json!({
            "sessionId": "child-1",
            "title": "Rodar ls?",
            "subject": {"type": "command", "command": "ls", "cwd": "/repo", "terminalId": "term-1"},
            "options": [{"optionId": "ok", "name": "Ok", "kind": "allow_once"}, {"optionId": "x", "name": "X", "kind": "maybe"}],
        }),
    );
    let fake = FakeAgent::new(
        script
            .response(json!("perm-1"))
            .idle("sess-1", Some("end_turn")),
    );
    let (_agent, session) = session(&fake).await;
    let mut stream = session.prompt("Oi", CancellationToken::new()).unwrap();
    let replies = stream.replies();

    next(&mut stream).await;
    let request = permission(&mut stream).await;
    replies
        .permission(&request.id, PermissionAnswer::Selected("x".to_owned()))
        .unwrap();
    let rest = collect(stream).await;

    assert_eq!(
        request,
        PermissionRequest {
            id: RequestId::Text("perm-1".to_owned()),
            session_id: "child-1".into(),
            title: "Rodar ls?".to_owned(),
            description: None,
            subject: Some(PermissionSubject::Command {
                command: "ls".to_owned(),
                cwd: "/repo".into(),
                tool_call_id: None,
                terminal_id: Some("term-1".into()),
            }),
            options: vec![
                PermissionOption {
                    option_id: "ok".to_owned(),
                    name: "Ok".to_owned(),
                    kind: PermissionKind::AllowOnce,
                },
                PermissionOption {
                    option_id: "x".to_owned(),
                    name: "X".to_owned(),
                    kind: PermissionKind::Other,
                },
            ],
        }
    );
    assert_eq!(
        fake.answers(&json!("perm-1")),
        [json!({"outcome": {"outcome": "selected", "optionId": "x"}})]
    );
    assert!(completed(&rest), "{rest:?}");
}
