//! O título vem da sessão mesmo quando nenhum turno está lendo os seus eventos.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use common::agent::{FakeAgent, Script, model_option};
use common::{Env, PATIENCE, TestServer, finish};
use serde_json::{Value, json};
use trama_core::{ThreadId, TurnState};
use trama_runtime::{ModelSpec, Prompt, TurnHandle};

fn title(value: Value) -> Value {
    json!({"sessionUpdate": "session_info_update", "title": value})
}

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

async fn wait_title(env: &Env, thread: ThreadId, expected: Option<&str>) {
    let db = env.other_connection();
    tokio::time::timeout(PATIENCE, async move {
        loop {
            if db.thread(thread).unwrap().title.as_deref() == expected {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("o título não foi persistido");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_title_before_the_prompt_is_saved_even_while_model_configuration_is_pending() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([Script::handshake()
        .new_session("sess-1", &[model_option("default")])
        .update("sess-1", title(json!("Antes do prompt")))
        .expect("session/set_config_option")]);
    let env = Env::with_agent(&server, &fake).await;
    let handle = start(&env, "opus").await;
    fake.wait_for("session/set_config_option").await;

    wait_title(&env, handle.thread(), Some("Antes do prompt")).await;
    handle.cancel();
    let (_, outcome) = finish(handle).await;
    assert_eq!(outcome.turn.state, TurnState::Cancelled);
    assert!(fake.params("session/prompt").is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn titles_between_turns_and_after_process_exit_replace_the_older_titles() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([Script::handshake()
        .new_session("sess-1", &[model_option("default")])
        .update("sess-1", title(json!("Antes")))
        .accept_prompt()
        .update("sess-1", title(json!("Durante")))
        .idle("sess-1", "end_turn")
        .update("sess-1", title(json!("Entre turnos")))
        .accept_prompt()
        .update("sess-1", title(json!("Segundo")))
        .idle("sess-1", "end_turn")
        .update("sess-1", title(Value::Null))
        .exit(0)]);
    let env = Env::with_agent(&server, &fake).await;
    let (_, first) = finish(start(&env, "default").await).await;
    let thread = first.turn.thread_id;
    wait_title(&env, thread, Some("Entre turnos")).await;

    let handle = env
        .runtime
        .prompt_thread(thread, Prompt::text("Continua"))
        .await
        .unwrap()
        .started()
        .unwrap();
    let (_, second) = finish(handle).await;
    fake.gone(0).await;
    wait_title(&env, thread, None).await;

    assert!(matches!(second.turn.state, TurnState::Completed { .. }));
    assert_eq!(fake.params("session/new").len(), 1);
    assert_eq!(fake.params("session/prompt").len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_resumed_session_updates_its_title_without_receiving_a_prompt() {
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
            .update("sess-1", title(json!("Retomada")))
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
    let (_, second) = finish(handle).await;

    assert!(matches!(second.turn.state, TurnState::Failed { .. }));
    assert_eq!(
        env.other_connection()
            .thread(first.turn.thread_id)
            .unwrap()
            .title
            .as_deref(),
        Some("Retomada")
    );
    assert_eq!(fake.params("session/prompt").len(), 1);
}
