//! Cancelamento e falhas nos limites entre o banco e a sessão ACP.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use common::agent::{FakeAgent, Script, model_option};
use common::{Env, PATIENCE, TestServer, finish, next};
use serde_json::json;
use trama_core::{FailureCategory, TurnState};
use trama_db::DbError;
use trama_runtime::{ModelSpec, PermissionAnswer, Prompt, TurnEvent, TurnHandle};

async fn start(env: &Env, model: &str) -> TurnHandle {
    let opened = env.runtime.open_workspace(env.project()).await.unwrap();
    env.runtime
        .start_thread(
            opened.opened.checkout.id,
            Prompt::text("Oi").with_model(ModelSpec::new("claude-agent", model)),
        )
        .await
        .unwrap()
}

async fn cancel_pending(env: &Env, fake: &FakeAgent, handle: TurnHandle, method: &str) {
    fake.wait_for(method).await;
    let thread = handle.thread();
    let prompts = fake.params("session/prompt").len();
    handle.cancel();
    let (_, outcome) = finish(handle).await;
    assert_eq!(outcome.turn.state, TurnState::Cancelled);
    assert_eq!(fake.params("session/prompt").len(), prompts);
    assert_eq!(
        env.other_connection()
            .load_transcript(thread)
            .unwrap()
            .turns
            .last()
            .unwrap()
            .turn,
        outcome.turn
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn cancelling_a_pending_new_session_finishes_without_sending_a_prompt() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([Script::handshake().expect("session/new")]);
    let env = Env::with_agent(&server, &fake).await;

    cancel_pending(&env, &fake, start(&env, "default").await, "session/new").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn cancelling_a_pending_model_change_finishes_without_sending_a_prompt() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([Script::handshake()
        .new_session("sess-1", &[model_option("default")])
        .expect("session/set_config_option")]);
    let env = Env::with_agent(&server, &fake).await;

    cancel_pending(
        &env,
        &fake,
        start(&env, "opus").await,
        "session/set_config_option",
    )
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn cancelling_a_pending_resume_finishes_without_sending_another_prompt() {
    for cached in [false, true] {
        cancel_pending_resume(cached).await;
    }
}

async fn cancel_pending_resume(cached: bool) {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([
        Script::handshake()
            .new_session("sess-1", &[model_option("default")])
            .accept_prompt()
            .idle("sess-1", "end_turn")
            .exit(0),
        Script::handshake().expect("session/resume"),
    ]);
    let env = Env::with_agent(&server, &fake).await;
    let (_, first) = finish(start(&env, "default").await).await;
    fake.gone(0).await;
    let reopened = if cached {
        env.runtime.clone()
    } else {
        env.reopen_with_agent(&server, &fake).await
    };
    let handle = reopened
        .prompt_thread(first.turn.thread_id, Prompt::text("Continua"))
        .await
        .unwrap()
        .started()
        .unwrap();

    cancel_pending(&env, &fake, handle, "session/resume").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_model_absent_from_the_session_options_fails_without_a_configuration_request() {
    let server = TestServer::start().await;
    let fake =
        FakeAgent::new([Script::handshake().new_session("sess-1", &[model_option("default")])]);
    let env = Env::with_agent(&server, &fake).await;

    let (_, outcome) = finish(start(&env, "missing").await).await;

    assert!(matches!(
        outcome.turn.state,
        TurnState::Failed {
            category: FailureCategory::NotFound,
            ..
        }
    ));
    assert!(fake.params("session/set_config_option").is_empty());
    assert!(fake.params("session/prompt").is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_model_after_resuming_never_sends_the_next_prompt() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([
        Script::handshake()
            .new_session("sess-1", &[model_option("default")])
            .accept_prompt()
            .idle("sess-1", "end_turn")
            .exit(0),
        Script::handshake()
            .expect("session/resume")
            .reply(json!({"configOptions": [model_option("default")]}))
            .expect("session/set_config_option")
            .fail(-32000, "Authentication required"),
    ]);
    let env = Env::with_agent(&server, &fake).await;
    let (_, first) = finish(start(&env, "default").await).await;
    fake.gone(0).await;

    let handle = env
        .runtime
        .prompt_thread(
            first.turn.thread_id,
            Prompt::text("Continua").with_model(ModelSpec::new("claude-agent", "opus")),
        )
        .await
        .unwrap()
        .started()
        .unwrap();
    let (_, outcome) = finish(handle).await;

    assert!(matches!(
        outcome.turn.state,
        TurnState::Failed {
            category: FailureCategory::Authentication,
            ..
        }
    ));
    assert_eq!(fake.params("session/prompt").len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn authentication_required_to_change_the_model_is_an_authentication_failure() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([Script::handshake()
        .new_session("sess-1", &[model_option("default")])
        .expect("session/set_config_option")
        .fail(-32000, "Authentication required")]);
    let env = Env::with_agent(&server, &fake).await;

    let (_, outcome) = finish(start(&env, "opus").await).await;

    assert!(
        matches!(
            outcome.turn.state,
            TurnState::Failed {
                category: FailureCategory::Authentication,
                ..
            }
        ),
        "{:?}",
        outcome.turn.state
    );
    assert!(fake.params("session/prompt").is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn losing_the_open_turn_stops_the_agent_before_returning_the_saved_outcome() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([Script::handshake()
        .new_session("sess-1", &[model_option("default")])
        .accept_prompt()
        .chunk("sess-1", "msg-1", "Parcial")
        .request(
            json!(7),
            "session/request_permission",
            json!({
                "sessionId": "sess-1", "title": "Continuar?", "options": [],
            }),
        )
        .response(json!(7))
        .chunk("sess-1", "msg-1", " depois do fechamento")
        .expect("session/cancel")
        .idle("sess-1", "cancelled")]);
    let env = Env::with_agent(&server, &fake).await;
    let mut handle = start(&env, "default").await;
    let thread = handle.thread();
    assert!(next(&mut handle).await.is_some());
    let Some(TurnEvent::Permission(permission)) = next(&mut handle).await else {
        panic!("esperava o pedido antes de fechar o turno");
    };
    let mut db = env.other_connection();
    loop {
        let version = db.thread(thread).unwrap().mutation_version;
        match db.advance_turn(handle.turn(), TurnState::Cancelled, None, version) {
            Err(DbError::Conflict { .. }) => {}
            result => {
                result.unwrap();
                break;
            }
        }
    }
    let _ = permission.answer(PermissionAnswer::Dismissed);

    let result = tokio::time::timeout(PATIENCE, handle.outcome())
        .await
        .unwrap();

    assert_eq!(result.unwrap().turn.state, TurnState::Cancelled);
    assert_eq!(
        fake.params("session/cancel"),
        [json!({"sessionId": "sess-1"})]
    );
    assert_eq!(
        db.load_transcript(thread).unwrap().turns[0].turn.state,
        TurnState::Cancelled
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn send_now_waits_for_agent_cancellation_and_preserves_its_last_updates() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([Script::handshake()
        .new_session("sess-1", &[model_option("default")])
        .accept_prompt()
        .chunk("sess-1", "msg-1", "Parcial")
        .expect("session/cancel")
        .chunk("sess-1", "msg-1", " no cancelamento")
        .idle("sess-1", "cancelled")
        .accept_prompt()
        .chunk("sess-1", "msg-2", "Novo")
        .idle("sess-1", "end_turn")]);
    let env = Env::with_agent(&server, &fake).await;
    let mut old = start(&env, "default").await;
    let (thread, old_id) = (old.thread(), old.turn());
    assert!(matches!(next(&mut old).await, Some(TurnEvent::External(_))));

    let now = tokio::time::timeout(
        PATIENCE,
        env.runtime.send_now(thread, Prompt::text("Agora")),
    )
    .await
    .unwrap()
    .unwrap()
    .started()
    .unwrap();
    let (_, completed) = finish(now).await;
    let (events, cancelled) = finish(old).await;

    assert_eq!(cancelled.turn.id, old_id);
    assert_eq!(cancelled.turn.state, TurnState::Cancelled);
    assert!(matches!(completed.turn.state, TurnState::Completed { .. }));
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, TurnEvent::NextTurn { .. }))
    );
    let methods: Vec<_> = fake
        .received()
        .iter()
        .filter_map(|message| message["method"].as_str().map(str::to_owned))
        .filter(|method| {
            matches!(
                method.as_str(),
                "session/new" | "session/prompt" | "session/cancel"
            )
        })
        .collect();
    assert_eq!(
        methods,
        [
            "session/new",
            "session/prompt",
            "session/cancel",
            "session/prompt"
        ]
    );
    let transcript = env.other_connection().load_transcript(thread).unwrap();
    let encoded = serde_json::to_string(&transcript.turns[0].messages[1].content).unwrap();
    assert!(encoded.contains("Parcial no cancelamento"), "{encoded}");
    assert_eq!(transcript.turns.len(), 2);
}
