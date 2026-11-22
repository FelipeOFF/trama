//! Os pedidos do Claude Agent no meio do turno pela API do runtime: chegam em eventos com o jeito
//! de respondê-los, e o que ninguém responde vai ao agente como `cancelled` (G12, G13).

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use common::agent::{FakeAgent, Script, model_option};
use common::{Env, PATIENCE, TestServer, finish, next};
use serde_json::{Value, json};
use trama_core::{StopReason, TurnState};
use trama_runtime::{
    ElicitationAnswer, ElicitationMode, ElicitationRequest, ModelSpec, PermissionAnswer, Prompt,
    ReplyError, RequestId, TurnEvent, TurnHandle,
};

async fn start(env: &Env) -> TurnHandle {
    let opened = env.runtime.open_workspace(env.project()).await.unwrap();
    env.runtime
        .start_thread(
            opened.opened.checkout.id,
            Prompt::text("Oi").with_model(ModelSpec::new("claude-agent", "default")),
        )
        .await
        .unwrap()
}

fn turn() -> Script {
    Script::handshake()
        .new_session("sess-1", &[model_option("default")])
        .accept_prompt()
}

fn ask_permission(script: Script, id: Value) -> Script {
    script.request(
        id,
        "session/request_permission",
        json!({
            "sessionId": "sess-1",
            "title": "Rodar cargo test?",
            "options": [
                {"optionId": "allow-once", "name": "Permitir", "kind": "allow_once"},
                {"optionId": "reject", "name": "Rejeitar", "kind": "reject_once"},
            ],
        }),
    )
}

fn ask_form(script: Script, id: Value) -> Script {
    script.request(
        id,
        "elicitation/create",
        json!({
            "sessionId": "sess-1",
            "mode": "form",
            "message": "Preciso do seu nome",
            "requestedSchema": {
                "type": "object",
                "properties": {"name": {"type": "string", "title": "Nome"}},
                "required": ["name"],
            },
        }),
    )
}

/// Lê o turno até o fim sem guardar nenhum evento, como quem não responde aos pedidos, e devolve
/// o estado final.
async fn ignore(mut handle: TurnHandle) -> TurnState {
    tokio::time::timeout(PATIENCE, async move {
        while handle.next_event().await.is_some() {}
        handle.outcome().await.unwrap().turn.state
    })
    .await
    .expect("o turno não terminou a tempo")
}

const fn completed() -> TurnState {
    TurnState::Completed {
        stop: StopReason::EndTurn,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn requests_nobody_answers_go_to_the_agent_as_cancelled_and_the_turn_goes_on() {
    let server = TestServer::start().await;
    let script = ask_permission(turn(), json!(7)).response(json!(7));
    let fake = FakeAgent::new([ask_form(script, json!("el-1"))
        .response(json!("el-1"))
        .idle("sess-1", "end_turn")]);
    let env = Env::with_agent(&server, &fake).await;

    let state = ignore(start(&env).await).await;

    assert_eq!(state, completed());
    assert_eq!(
        fake.answers(&json!(7)),
        [json!({"outcome": {"outcome": "cancelled"}})]
    );
    assert_eq!(fake.answers(&json!("el-1")), [json!({"action": "cancel"})]);
}

#[tokio::test(flavor = "multi_thread")]
async fn waiting_only_for_the_outcome_dismisses_unread_requests() {
    let server = TestServer::start().await;
    let script = ask_permission(turn(), json!(7)).response(json!(7));
    let fake = FakeAgent::new([ask_form(script, json!("el-1"))
        .response(json!("el-1"))
        .idle("sess-1", "end_turn")]);
    let env = Env::with_agent(&server, &fake).await;

    let handle = start(&env).await;
    let thread = handle.thread();
    let outcome = tokio::time::timeout(PATIENCE, handle.outcome())
        .await
        .expect("os pedidos não lidos impediram o turno de terminar")
        .unwrap();

    assert_eq!(outcome.turn.state, completed());
    assert_eq!(
        fake.answers(&json!(7)),
        [json!({"outcome": {"outcome": "cancelled"}})]
    );
    assert_eq!(fake.answers(&json!("el-1")), [json!({"action": "cancel"})]);
    assert_eq!(
        env.other_connection()
            .load_transcript(thread)
            .unwrap()
            .turns[0]
            .turn,
        outcome.turn
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_permission_request_shows_the_options_and_takes_the_chosen_one() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([ask_permission(turn(), json!(7))
        .response(json!(7))
        .idle("sess-1", "end_turn")]);
    let env = Env::with_agent(&server, &fake).await;

    let mut handle = start(&env).await;
    let event = next(&mut handle).await.unwrap();
    let cloned = event.clone();
    assert_eq!(event, cloned);
    drop(event);
    let TurnEvent::Permission(prompt) = cloned else {
        panic!("esperava o pedido de permissão");
    };
    let request = prompt.request().clone();
    let unknown = prompt.answer(PermissionAnswer::Selected("sempre".to_owned()));
    prompt
        .answer(PermissionAnswer::Selected("allow-once".to_owned()))
        .unwrap();
    let state = ignore(handle).await;
    drop(prompt);

    assert_eq!(request.id, RequestId::Number(7));
    assert_eq!(request.title, "Rodar cargo test?");
    let options: Vec<_> = request
        .options
        .iter()
        .map(|option| (option.option_id.as_str(), option.name.as_str()))
        .collect();
    assert_eq!(
        options,
        [("allow-once", "Permitir"), ("reject", "Rejeitar")]
    );
    assert!(
        matches!(unknown, Err(ReplyError::UnknownOption { .. })),
        "{unknown:?}"
    );
    assert_eq!(state, completed());
    assert_eq!(
        fake.answers(&json!(7)),
        [json!({"outcome": {"outcome": "selected", "optionId": "allow-once"}})]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_url_elicitation_can_be_answered_through_a_clone_and_reports_its_completion() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([turn()
        .request(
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
        )
        .response(json!(3))
        .notify("elicitation/complete", json!({"elicitationId": "login-1"}))
        .idle("sess-1", "end_turn")]);
    let env = Env::with_agent(&server, &fake).await;

    let mut handle = start(&env).await;
    let event = next(&mut handle).await.unwrap();
    let cloned = event.clone();
    assert_eq!(event, cloned);
    drop(event);
    let TurnEvent::Elicitation(prompt) = cloned else {
        panic!("esperava a elicitation");
    };
    assert_eq!(
        prompt.request(),
        &ElicitationRequest {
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
    prompt.answer(ElicitationAnswer::Accept(None)).unwrap();
    let (events, outcome) = finish(handle).await;
    drop(prompt);

    assert_eq!(
        events,
        [
            TurnEvent::ElicitationComplete {
                elicitation_id: "login-1".to_owned(),
            },
            TurnEvent::Synced {
                warnings: Vec::new()
            },
        ]
    );
    assert_eq!(outcome.turn.state, completed());
    assert_eq!(fake.answers(&json!(3)), [json!({"action": "accept"})]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_withdrawn_permission_reaches_the_caller_and_cannot_be_answered_anymore() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([ask_permission(turn(), json!("perm-1"))
        .notify("$/cancel_request", json!({"requestId": "perm-1"}))
        .response(json!("perm-1"))
        .idle("sess-1", "end_turn")]);
    let env = Env::with_agent(&server, &fake).await;

    let mut handle = start(&env).await;
    let Some(TurnEvent::Permission(prompt)) = next(&mut handle).await else {
        panic!("esperava o pedido de permissão");
    };
    assert_eq!(prompt.request().id, RequestId::Text("perm-1".to_owned()));
    assert_eq!(
        next(&mut handle).await,
        Some(TurnEvent::Withdrawn(RequestId::Text("perm-1".to_owned())))
    );
    assert_eq!(
        prompt.answer(PermissionAnswer::Selected("allow-once".to_owned())),
        Err(ReplyError::NotPending {
            id: RequestId::Text("perm-1".to_owned())
        })
    );
    let state = ignore(handle).await;
    drop(prompt);

    assert_eq!(state, completed());
    assert_eq!(
        fake.answers(&json!("perm-1")),
        [json!({"outcome": {"outcome": "cancelled"}})]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_elicitation_is_answered_with_the_form_fields() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([ask_form(turn(), json!("el-1"))
        .response(json!("el-1"))
        .idle("sess-1", "end_turn")]);
    let env = Env::with_agent(&server, &fake).await;

    let mut handle = start(&env).await;
    let Some(TurnEvent::Elicitation(prompt)) = next(&mut handle).await else {
        panic!("esperava a elicitation");
    };
    let fields = json!({"name": "Felipe"}).as_object().cloned();
    prompt.answer(ElicitationAnswer::Accept(fields)).unwrap();
    let state = ignore(handle).await;

    assert_eq!(prompt.request().message, "Preciso do seu nome");
    assert!(matches!(
        prompt.request().mode,
        ElicitationMode::Form { .. }
    ));
    assert_eq!(state, completed());
    assert_eq!(
        fake.answers(&json!("el-1")),
        [json!({"action": "accept", "content": {"name": "Felipe"}})]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_old_request_cannot_answer_or_dismiss_a_new_request_with_the_same_id() {
    for form in [false, true] {
        let server = TestServer::start().await;
        let ask = if form { ask_form } else { ask_permission };
        let script = ask(turn(), json!(7))
            .notify("$/cancel_request", json!({"requestId": 7}))
            .response(json!(7));
        let fake = FakeAgent::new([ask(script, json!(7))
            .response(json!(7))
            .idle("sess-1", "end_turn")]);
        let env = Env::with_agent(&server, &fake).await;
        let mut handle = start(&env).await;
        let old = next(&mut handle).await.unwrap();
        assert_eq!(
            next(&mut handle).await,
            Some(TurnEvent::Withdrawn(RequestId::Number(7)))
        );
        let new = next(&mut handle).await.unwrap();
        match (&old, &new) {
            (TurnEvent::Permission(old), TurnEvent::Permission(_)) => {
                assert!(matches!(
                    old.answer(PermissionAnswer::Selected("allow-once".into())),
                    Err(ReplyError::NotPending { .. })
                ));
            }
            (TurnEvent::Elicitation(old), TurnEvent::Elicitation(_)) => {
                assert!(matches!(
                    old.answer(ElicitationAnswer::Decline),
                    Err(ReplyError::NotPending { .. })
                ));
            }
            _ => panic!("pedidos inesperados"),
        }
        drop(old);
        match new {
            TurnEvent::Permission(prompt) => prompt
                .answer(PermissionAnswer::Selected("reject".into()))
                .unwrap(),
            TurnEvent::Elicitation(prompt) => prompt
                .answer(ElicitationAnswer::Accept(Some(serde_json::Map::new())))
                .unwrap(),
            _ => unreachable!(),
        }
        assert_eq!(ignore(handle).await, completed());
        let expected = if form {
            vec![
                json!({"action": "cancel"}),
                json!({"action": "accept", "content": {}}),
            ]
        } else {
            vec![
                json!({"outcome": {"outcome": "cancelled"}}),
                json!({"outcome": {"outcome": "selected", "optionId": "reject"}}),
            ]
        };
        assert_eq!(fake.answers(&json!(7)), expected);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn requests_outside_any_turn_go_to_the_agent_as_cancelled() {
    let server = TestServer::start().await;
    let gate = tempfile::tempdir().unwrap();
    let release = gate.path().join("release");
    let script = turn()
        .chunk("sess-1", "msg-1", "Pronto")
        .idle("sess-1", "end_turn")
        .wait_for_file(&release);
    let fake = FakeAgent::new([ask_form(ask_permission(script, json!(42)), json!("el-9"))]);
    let env = Env::with_agent(&server, &fake).await;

    let (_, outcome) = finish(start(&env).await).await;
    assert_eq!(outcome.turn.state, completed());
    std::fs::write(&release, "").unwrap();
    tokio::time::timeout(PATIENCE, async {
        while fake.answers(&json!(42)).is_empty() || fake.answers(&json!("el-9")).is_empty() {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("os pedidos fora do turno não foram respondidos");

    assert_eq!(
        fake.answers(&json!(42)),
        [json!({"outcome": {"outcome": "cancelled"}})]
    );
    assert_eq!(fake.answers(&json!("el-9")), [json!({"action": "cancel"})]);
}
