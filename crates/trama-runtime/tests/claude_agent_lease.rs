//! A reserva do turno ACP durante a abertura, o stream e a recuperação por outro processo.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

mod common;

use std::time::Duration;

use common::agent::{FakeAgent, Script, model_option};
use common::{Env, PATIENCE, START, TestServer, eventually, finish, next, reply};
use serde_json::json;
use trama_core::{FixedClock, Timestamp, TurnState};
use trama_db::Db;
use trama_runtime::{ModelSpec, PermissionAnswer, PermissionPrompt, Prompt, TurnEvent, TurnHandle};

async fn environment(server: &TestServer, fake: &FakeAgent, renew: Duration) -> Env {
    let executable = fake.executable().display().to_string();
    Env::with(server, move |options| {
        options
            .with_env(move |name| {
                (name == "TRAMA_CLAUDE_ACP_EXECUTABLE").then(|| executable.clone())
            })
            .with_agent_environment([("PATH", "/usr/bin:/bin")])
            .with_turn_lease(Duration::from_secs(30), renew)
            .with_flush_interval(Duration::from_millis(20))
    })
    .await
}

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

fn pending_permission() -> Script {
    Script::handshake()
        .new_session("sess-1", &[model_option("default")])
        .accept_prompt()
        .chunk("sess-1", "msg-1", "Parcial")
        .request(
            json!(7),
            "session/request_permission",
            json!({"sessionId": "sess-1", "title": "Continuar?", "options": []}),
        )
}

async fn permission(handle: &mut TurnHandle) -> PermissionPrompt {
    loop {
        match next(handle).await.unwrap() {
            TurnEvent::Permission(request) => return request,
            TurnEvent::External(_) => {}
            event => panic!("evento inesperado antes da permissão: {event:?}"),
        }
    }
}

fn later_connection(env: &Env) -> Db {
    Db::open(
        &env.runtime.instance().database(),
        FixedClock::at(Timestamp::from_millis(START.as_millis() + 60_000)),
    )
    .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_lease_is_held_and_renewed_during_session_opening_and_streaming() {
    for opening in [true, false] {
        let server = TestServer::start().await;
        let script = if opening {
            Script::handshake().expect("session/new")
        } else {
            Script::handshake()
                .new_session("sess-1", &[model_option("default")])
                .accept_prompt()
                .expect("session/cancel")
                .idle("sess-1", "cancelled")
        };
        let fake = FakeAgent::new([script]);
        let env = environment(&server, &fake, Duration::from_millis(20)).await;
        let handle = start(&env).await;
        fake.wait_for(if opening {
            "session/new"
        } else {
            "session/prompt"
        })
        .await;
        let db = env.other_connection();
        let lease = db.turn_lease(handle.turn()).unwrap().unwrap();
        assert_eq!(lease.owner, env.runtime.lease_owner());
        assert_eq!(lease.expires_at.as_millis(), START.as_millis() + 30_000);

        env.clock.advance(10_000);
        tokio::time::timeout(PATIENCE, async {
            loop {
                let renewed = db.turn_lease(handle.turn()).unwrap().unwrap();
                if renewed.expires_at.as_millis() == START.as_millis() + 40_000 {
                    assert_eq!(renewed.owner, lease.owner);
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(
            env.runtime
                .close_expired_turn(handle.thread())
                .await
                .unwrap(),
            None
        );
        handle.cancel();
        let (_, outcome) = finish(handle).await;
        assert_eq!(outcome.turn.state, TurnState::Cancelled);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_expired_turn_returns_the_saved_partial_before_the_next_heartbeat() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([pending_permission()
        .response(json!(7))
        .chunk("sess-1", "msg-1", " depois do fechamento")
        .expect("session/cancel")
        .idle("sess-1", "cancelled")]);
    let env = environment(&server, &fake, Duration::from_secs(3_600)).await;
    let mut handle = start(&env).await;
    let request = permission(&mut handle).await;
    let mut db = later_connection(&env);
    let before = eventually(&db, handle.thread(), |transcript| {
        reply(transcript).is_some()
    });
    let closed = db.close_expired_turn(handle.thread()).unwrap().unwrap();
    request.answer(PermissionAnswer::Dismissed).unwrap();

    let (_, outcome) = finish(handle).await;

    assert_eq!(outcome.turn, closed);
    assert_eq!(
        reply(&db.load_transcript(closed.thread_id).unwrap()),
        reply(&before)
    );
    assert_eq!(
        fake.params("session/cancel"),
        [json!({"sessionId": "sess-1"})]
    );
    assert_eq!(fake.params("session/prompt").len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_late_idle_cannot_replace_the_session_created_after_recovery() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([
        pending_permission()
            .response(json!(7))
            .idle("sess-1", "end_turn"),
        Script::handshake()
            .expect("session/resume")
            .fail(-32002, "Session not found")
            .new_session("sess-2", &[model_option("default")])
            .accept_prompt()
            .idle("sess-2", "end_turn"),
    ]);
    let env = environment(&server, &fake, Duration::from_secs(3_600)).await;
    let mut handle = start(&env).await;
    let thread = handle.thread();
    let request = permission(&mut handle).await;
    let mut db = later_connection(&env);
    eventually(&db, thread, |transcript| reply(transcript).is_some());
    let closed = db.close_expired_turn(thread).unwrap().unwrap();
    let reopened = env.reopen_with_agent(&server, &fake).await;
    let (_, replacement) = finish(
        reopened
            .prompt_thread(thread, Prompt::text("Continua"))
            .await
            .unwrap()
            .started()
            .unwrap(),
    )
    .await;
    let saved = db.session_binding(thread).unwrap().unwrap();
    assert_eq!(saved.session_id.as_str(), "sess-2");
    assert_eq!(saved.cursor, Some(replacement.turn.id));

    request.answer(PermissionAnswer::Dismissed).unwrap();
    let outcome = tokio::time::timeout(PATIENCE, handle.outcome())
        .await
        .unwrap();

    assert_eq!(db.session_binding(thread).unwrap(), Some(saved));
    assert_eq!(outcome.unwrap().turn, closed);
}

#[tokio::test(flavor = "multi_thread")]
async fn losing_the_lease_cancels_session_opening_without_sending_a_prompt() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([Script::handshake().expect("session/new")]);
    let env = environment(&server, &fake, Duration::from_millis(20)).await;
    let handle = start(&env).await;
    fake.wait_for("session/new").await;
    let closed = later_connection(&env)
        .close_expired_turn(handle.thread())
        .unwrap()
        .unwrap();

    let (_, outcome) = finish(handle).await;

    assert_eq!(outcome.turn, closed);
    assert!(fake.params("session/prompt").is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn cancelling_with_a_pending_permission_preserves_the_partial_and_dismisses_the_request() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([pending_permission()
        .expect("session/cancel")
        .idle("sess-1", "cancelled")]);
    let env = environment(&server, &fake, Duration::from_millis(20)).await;
    let mut handle = start(&env).await;
    let request = permission(&mut handle).await;
    let thread = handle.thread();
    let db = env.other_connection();
    let before = eventually(&db, thread, |transcript| reply(transcript).is_some());

    handle.cancel();
    let (_, outcome) = finish(handle).await;

    assert_eq!(outcome.turn.state, TurnState::Cancelled);
    assert_eq!(reply(&db.load_transcript(thread).unwrap()), reply(&before));
    assert_eq!(
        fake.answers(&json!(7)),
        [json!({"outcome": {"outcome": "cancelled"}})]
    );
    assert_eq!(
        fake.params("session/cancel"),
        [json!({"sessionId": "sess-1"})]
    );
    assert_eq!(fake.params("session/prompt").len(), 1);
    assert!(request.answer(PermissionAnswer::Dismissed).is_err());
}
