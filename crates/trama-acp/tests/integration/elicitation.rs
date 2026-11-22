#![cfg(test)]

//! Os pedidos de elicitation do agente: chegam a quem chama, que responde, recusa ou cancela
//! (G13).

use crate::common;

use common::{FakeAgent, Script, collect, eventually, next, session, within};
use serde_json::{Value, json};
use trama_acp::{
    CancellationToken, ElicitationAnswer, ElicitationMode, ElicitationRequest, Outcome,
    PermissionAnswer, ReplyError, RequestId, TurnEnd, TurnEvent, TurnStream,
};
use trama_core::StopReason;

fn turn_start() -> Script {
    Script::new()
        .handshake()
        .new_session("sess-1")
        .accept_prompt("user-1")
        .running("sess-1")
}

fn schema() -> Value {
    json!({
        "type": "object",
        "title": "Quem é você?",
        "properties": {"name": {"type": "string", "title": "Nome"}},
        "required": ["name"],
    })
}

/// Um `elicitation/create` em form, da sessão.
fn ask_form(script: Script, id: &str) -> Script {
    script.request(
        json!(id),
        "elicitation/create",
        json!({
            "sessionId": "sess-1",
            "mode": "form",
            "message": "Preciso do seu nome",
            "requestedSchema": schema(),
        }),
    )
}

/// O próximo evento, que precisa ser um pedido de elicitation.
async fn elicitation(stream: &mut TurnStream) -> ElicitationRequest {
    match next(stream).await {
        Some(TurnEvent::Elicitation(request)) => request,
        other => panic!("esperava um pedido de elicitation: {other:?}"),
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
async fn a_form_reaches_the_caller_with_its_schema_and_the_answer_goes_back_to_the_agent() {
    let script = ask_form(turn_start(), "el-1").response(json!("el-1"));
    let fake = FakeAgent::new(script.idle("sess-1", Some("end_turn")));
    let (_agent, session) = session(&fake).await;
    let mut stream = session.prompt("Oi", CancellationToken::new()).unwrap();
    let replies = stream.replies();

    let request = elicitation(&mut stream).await;
    let wrong = replies.permission(&request.id, PermissionAnswer::Dismissed);
    let mut content = serde_json::Map::new();
    content.insert("name".to_owned(), json!("Felipe"));
    replies
        .elicitation(&request.id, ElicitationAnswer::Accept(Some(content)))
        .unwrap();
    let rest = collect(stream).await;

    assert_eq!(
        request,
        ElicitationRequest {
            id: RequestId::Text("el-1".to_owned()),
            session_id: "sess-1".into(),
            tool_call_id: None,
            message: "Preciso do seu nome".to_owned(),
            mode: ElicitationMode::Form { schema: schema() },
        }
    );
    assert_eq!(
        wrong,
        Err(ReplyError::WrongKind {
            id: RequestId::Text("el-1".to_owned()),
            expected: "permissão",
        })
    );
    assert_eq!(
        fake.answers(&json!("el-1")),
        [json!({"action": "accept", "content": {"name": "Felipe"}})]
    );
    assert!(completed(&rest), "{rest:?}");
}

#[tokio::test]
async fn a_url_reaches_the_caller_and_the_agent_tells_when_it_completes() {
    let script = turn_start().request(
        json!(3),
        "elicitation/create",
        json!({
            "sessionId": "sess-1",
            "toolCallId": "call-1",
            "mode": "url",
            "elicitationId": "login-1",
            "url": "https://example.com/login",
            "message": "Entre na sua conta",
        }),
    );
    let script = script
        .response(json!(3))
        .notify("elicitation/complete", json!({"elicitationId": "login-1"}));
    let fake = FakeAgent::new(script.idle("sess-1", Some("end_turn")));
    let (_agent, session) = session(&fake).await;
    let mut stream = session.prompt("Oi", CancellationToken::new()).unwrap();
    let replies = stream.replies();

    let request = elicitation(&mut stream).await;
    replies
        .elicitation(&request.id, ElicitationAnswer::Accept(None))
        .unwrap();
    let rest = collect(stream).await;

    assert_eq!(
        request,
        ElicitationRequest {
            id: RequestId::Number(3),
            session_id: "sess-1".into(),
            tool_call_id: Some("call-1".into()),
            message: "Entre na sua conta".to_owned(),
            mode: ElicitationMode::Url {
                elicitation_id: "login-1".to_owned(),
                url: "https://example.com/login".to_owned(),
            },
        }
    );
    assert_eq!(fake.answers(&json!(3)), [json!({"action": "accept"})]);
    assert_eq!(
        rest[0],
        TurnEvent::ElicitationComplete {
            elicitation_id: "login-1".to_owned()
        }
    );
    assert!(completed(&rest), "{rest:?}");
}

#[tokio::test]
async fn the_caller_can_decline_or_cancel_an_elicitation() {
    let script = ask_form(turn_start(), "el-1").response(json!("el-1"));
    let script = ask_form(script, "el-2").response(json!("el-2"));
    let fake = FakeAgent::new(script.idle("sess-1", Some("end_turn")));
    let (_agent, session) = session(&fake).await;
    let mut stream = session.prompt("Oi", CancellationToken::new()).unwrap();
    let replies = stream.replies();

    let first = elicitation(&mut stream).await;
    replies
        .elicitation(&first.id, ElicitationAnswer::Decline)
        .unwrap();
    let second = elicitation(&mut stream).await;
    replies
        .elicitation(&second.id, ElicitationAnswer::Cancel)
        .unwrap();
    let rest = collect(stream).await;

    assert_eq!(fake.answers(&json!("el-1")), [json!({"action": "decline"})]);
    assert_eq!(fake.answers(&json!("el-2")), [json!({"action": "cancel"})]);
    assert!(completed(&rest), "{rest:?}");
}

#[tokio::test]
async fn a_pending_elicitation_is_cancelled_when_the_turn_ends() {
    let script = ask_form(turn_start(), "el-1").idle("sess-1", Some("end_turn"));
    let fake = FakeAgent::new(script.response(json!("el-1")));
    let (_agent, session) = session(&fake).await;

    let events = collect(session.prompt("Oi", CancellationToken::new()).unwrap()).await;

    assert!(matches!(events[0], TurnEvent::Elicitation(_)), "{events:?}");
    assert!(completed(&events), "{events:?}");
    assert_eq!(
        eventually(|| Some(fake.answers(&json!("el-1"))).filter(|answers| !answers.is_empty()))
            .await,
        [json!({"action": "cancel"})]
    );
}

#[tokio::test]
async fn an_elicitation_without_a_session_listener_is_cancelled() {
    let script = ask_form(
        Script::new()
            .handshake()
            .new_session("sess-1")
            .expect("terminal/cancel")
            .reply(json!({})),
        "unobserved",
    );
    let fake = FakeAgent::new(script.response(json!("unobserved")));
    let (_agent, session) = session(&fake).await;
    within(session.cancel_terminal(&"ready".into()))
        .await
        .unwrap();

    assert_eq!(
        eventually(|| {
            let answers = fake.answers(&json!("unobserved"));
            (!answers.is_empty()).then_some(answers)
        })
        .await,
        [json!({"action": "cancel"})]
    );
    assert!(fake.params("session/prompt").is_empty());
}

#[tokio::test]
async fn an_elicitation_tied_to_a_request_and_not_to_a_session_has_nobody_to_answer() {
    let script = turn_start().request(
        json!("el-1"),
        "elicitation/create",
        json!({
            "requestId": 1,
            "mode": "form",
            "message": "Escolha a conta",
            "requestedSchema": schema(),
        }),
    );
    let fake = FakeAgent::new(
        script
            .response(json!("el-1"))
            .idle("sess-1", Some("end_turn")),
    );
    let (_agent, session) = session(&fake).await;

    let events = collect(session.prompt("Oi", CancellationToken::new()).unwrap()).await;

    assert_eq!(events.len(), 1, "{events:?}");
    assert_eq!(fake.answers(&json!("el-1")), [json!({"action": "cancel"})]);
}
