//! Os hooks do fim do turno de provider (F09, F10, I17, I53 do grill do M4b): o `StopFailure`
//! depois de fechar um turno `failed`, ou `completed` com `max_tokens`, inclusive no processo que
//! encerra um turno de reserva vencida; o `Stop`, antes de fechar os outros `completed`, que pode
//! continuar o turno; e o `PostToolBatch`, uma vez por rodada com tools, antes do request seguinte.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

mod common;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use common::anthropic::{api_error, block_start, delta, message_end, message_start, text_block};
use common::{Ending, Env, PATIENCE, Reply, TestServer, finish, next, text_blocks};
use serde_json::{Value, json};
use tempfile::TempDir;
use trama_core::{LeaseOwnerId, ModelRef, ThreadId, TurnState};
use trama_db::{Db, INTERRUPTED};

/// Um turno de provider com hooks declarados nas settings da instância.
struct Scene {
    server: TestServer,
    env: Env,
    /// Onde os scripts de hook guardam o que receberam.
    scratch: TempDir,
}

impl Scene {
    async fn new() -> Self {
        let server = TestServer::start().await;
        let env = Env::new(&server).await;
        Self {
            server,
            env,
            scratch: tempfile::tempdir().unwrap(),
        }
    }

    /// Um caminho na pasta dos scripts.
    fn scratch(&self, name: &str) -> PathBuf {
        self.scratch.path().join(name)
    }

    /// Grava as settings da instância com este bloco `hooks`.
    fn hooks(&self, hooks: &Value) {
        let file = self.env.runtime.instance().settings();
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, json!({ "hooks": hooks }).to_string()).unwrap();
    }

    /// Um script executável na pasta dos scripts, com o corpo em bash.
    fn script(&self, name: &str, body: &str) -> PathBuf {
        let path = self.scratch(name);
        fs::write(&path, format!("#!/bin/bash\n{body}\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        path
    }
}

/// Um grupo de hooks com o matcher.
fn group(matcher: &str, hooks: &[Value]) -> Value {
    json!([{ "matcher": matcher, "hooks": hooks }])
}

/// Um grupo de hooks de um evento sem matcher.
fn every(hooks: &[Value]) -> Value {
    json!([{ "hooks": hooks }])
}

/// Um hook `command` que roda o script.
fn script(path: &Path) -> Value {
    json!({ "type": "command", "command": format!("'{}'", path.display()) })
}

/// Um hook `command` que grava o stdin no arquivo.
fn recording(file: &Path) -> Value {
    json!({ "type": "command", "command": format!("cat > '{}'", file.display()) })
}

/// O JSON que um hook gravou em `file` a partir do stdin.
fn received(file: &Path) -> Value {
    let text = fs::read_to_string(file)
        .unwrap_or_else(|error| panic!("o hook não gravou {}: {error}", file.display()));
    serde_json::from_str(&text).unwrap()
}

/// Espera o arquivo aparecer.
async fn appears(path: &Path) {
    let started = Instant::now();
    while !path.exists() {
        assert!(
            started.elapsed() < PATIENCE,
            "{} não apareceu",
            path.display()
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// A entrada do `StopFailure` que o hook recebe, sem o `cwd`.
fn stop_failure(thread: ThreadId, error: &str, details: Option<&str>, last: &str) -> Value {
    let mut input = json!({
        "session_id": thread.to_string(),
        "hook_event_name": "StopFailure",
        "error": error,
        "last_assistant_message": last,
    });
    if let Some(details) = details {
        input["error_details"] = details.into();
    }
    input
}

/// A entrada que o hook gravou, sem o `cwd`, que varia com a pasta temporária.
fn without_cwd(mut input: Value) -> Value {
    input.as_object_mut().unwrap().remove("cwd");
    input
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_turn_fires_stop_failure_after_it_closes_with_the_error_type_and_the_api_error() {
    let scene = Scene::new().await;
    let stdin = scene.scratch("stdin.json");
    let other = scene.scratch("rate_limit.json");
    let (started, release) = (scene.scratch("started"), scene.scratch("release"));
    let hook = scene.script(
        "stop_failure.sh",
        &format!(
            "cat > '{stdin}'; touch '{started}'; while ! test -e '{release}'; do sleep 0.02; done",
            stdin = stdin.display(),
            started = started.display(),
            release = release.display(),
        ),
    );
    let mut hooks = group("authentication_failed", &[script(&hook)]);
    hooks.as_array_mut().unwrap().extend(
        group("rate_limit", &[recording(&other)])
            .as_array()
            .cloned()
            .unwrap(),
    );
    scene.hooks(&json!({ "StopFailure": hooks }));
    scene
        .server
        .reply(api_error(401, "authentication_error", "invalid x-api-key"));

    let handle = scene.env.start("Oi").await;
    let thread = handle.thread();
    let turn = handle.turn();
    appears(&started).await;
    let closed = scene.env.other_connection().turn(turn).unwrap();
    fs::write(&release, "").unwrap();
    let (_, outcome) = finish(handle).await;

    assert!(
        matches!(closed.state, TurnState::Failed { .. }),
        "o turno ainda não estava fechado: {closed:?}"
    );
    assert_eq!(outcome.turn, closed);
    assert_eq!(
        without_cwd(received(&stdin)),
        stop_failure(
            thread,
            "authentication_failed",
            Some("401 invalid x-api-key"),
            "API Error: 401 invalid x-api-key",
        )
    );
    assert!(!other.exists(), "o matcher de outro erro casou");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reply_cut_by_max_tokens_fires_stop_failure_and_not_stop() {
    let scene = Scene::new().await;
    let (failure, stop) = (scene.scratch("failure.json"), scene.scratch("stop.json"));
    scene.hooks(&json!({
        "StopFailure": every(&[recording(&failure)]),
        "Stop": every(&[recording(&stop)]),
    }));
    scene.server.reply(Reply::sse(
        message_start("msg_1", 12) + &text_block(0, &["Até aqui"]) + &message_end("max_tokens", 7),
    ));

    let handle = scene.env.start("Oi").await;
    let thread = handle.thread();
    let (_, outcome) = finish(handle).await;

    assert_eq!(
        outcome.turn.state,
        TurnState::Completed {
            stop: trama_core::StopReason::MaxTokens
        }
    );
    assert_eq!(
        without_cwd(received(&failure)),
        stop_failure(thread, "max_output_tokens", None, "Até aqui")
    );
    assert!(!stop.exists(), "o Stop disparou");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_turn_that_fails_before_the_first_request_fires_stop_failure() {
    let server = TestServer::start().await;
    let base_url = server.base_url();
    let env = Env::with(&server, move |options| {
        options.with_env(common::without_agent(move |name| {
            (name == "ANTHROPIC_BASE_URL").then(|| base_url.clone())
        }))
    })
    .await;
    let scene = Scene {
        server,
        env,
        scratch: tempfile::tempdir().unwrap(),
    };
    let stdin = scene.scratch("stdin.json");
    scene.hooks(&json!({ "StopFailure": every(&[recording(&stdin)]) }));

    let (_, outcome) = finish(scene.env.start("Oi").await).await;

    let TurnState::Failed { message, .. } = &outcome.turn.state else {
        panic!("o turno não falhou: {outcome:?}");
    };
    let input = received(&stdin);
    assert_eq!(input["error"], "authentication_failed");
    assert_eq!(input["last_assistant_message"], message.as_str());
    assert!(scene.server.requests().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancelled_turn_fires_neither_stop_nor_stop_failure() {
    let scene = Scene::new().await;
    let (failure, stop) = (scene.scratch("failure.json"), scene.scratch("stop.json"));
    scene.hooks(&json!({
        "StopFailure": every(&[recording(&failure)]),
        "Stop": every(&[recording(&stop)]),
    }));
    scene.server.reply(
        Reply::sse(
            message_start("msg_1", 12)
                + &block_start(0, json!({ "type": "text", "text": "" }))
                + &delta(0, json!({ "type": "text_delta", "text": "Olá" })),
        )
        .ending(Ending::Hang),
    );

    let mut handle = scene.env.start("Oi").await;
    next(&mut handle).await;
    handle.cancel();
    let (_, outcome) = finish(handle).await;

    assert_eq!(outcome.turn.state, TurnState::Cancelled);
    assert!(!failure.exists(), "o StopFailure disparou");
    assert!(!stop.exists(), "o Stop disparou");
}

/// Uma thread com um turno que um processo morto deixou aberto num modelo do `provider`,
/// reservado por outro dono por 30 s.
async fn orphan(env: &Env, provider: &str) -> ThreadId {
    let opened = env.runtime.open_workspace(env.project()).await.unwrap();
    let mut db = Db::open(&env.runtime.instance().database(), Arc::clone(&env.clock)).unwrap();
    let thread = db.create_thread(opened.opened.checkout.id, None).unwrap();
    let model = ModelRef {
        provider_id: provider.to_owned(),
        model_id: "claude-opus-5-5".to_owned(),
        effort: None,
    };
    let (turn, _) = db
        .submit_prompt(thread.id, text_blocks("Oi"), model, thread.mutation_version)
        .unwrap()
        .turn()
        .unwrap();
    db.claim_turn(turn.id, LeaseOwnerId::new(), Duration::from_secs(30))
        .unwrap();
    thread.id
}

#[tokio::test(flavor = "multi_thread")]
async fn the_process_that_closes_an_expired_turn_fires_its_stop_failure() {
    let scene = Scene::new().await;
    let stdin = scene.scratch("stdin.json");
    scene.hooks(&json!({ "StopFailure": every(&[recording(&stdin)]) }));
    let thread = orphan(&scene.env, "anthropic").await;
    scene.env.clock.advance(31_000);

    let closed = scene.env.runtime.close_expired_turn(thread).await.unwrap();

    assert!(closed.is_some(), "o turno vencido não foi encerrado");
    assert_eq!(
        without_cwd(received(&stdin)),
        stop_failure(thread, "unknown", Some(INTERRUPTED), INTERRUPTED)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_prompt_that_closes_an_expired_turn_fires_its_stop_failure() {
    let scene = Scene::new().await;
    let stdin = scene.scratch("stdin.json");
    scene.hooks(&json!({ "StopFailure": every(&[recording(&stdin)]) }));
    let thread = orphan(&scene.env, "anthropic").await;
    scene.env.clock.advance(31_000);
    scene.server.reply(Reply::sse(
        message_start("msg_1", 12) + &text_block(0, &["Olá"]) + &message_end("end_turn", 1),
    ));

    let sent = scene
        .env
        .runtime
        .prompt_thread(thread, trama_runtime::Prompt::text("De novo"))
        .await
        .unwrap();
    let (_, outcome) = finish(sent.started().unwrap()).await;

    assert!(matches!(outcome.turn.state, TurnState::Completed { .. }));
    assert_eq!(received(&stdin)["error"], "unknown");
    assert_eq!(received(&stdin)["last_assistant_message"], INTERRUPTED);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_expired_turn_of_an_external_agent_leaves_stop_failure_to_the_agent() {
    let scene = Scene::new().await;
    let stdin = scene.scratch("stdin.json");
    scene.hooks(&json!({ "StopFailure": every(&[recording(&stdin)]) }));
    let thread = orphan(&scene.env, "claude-agent").await;
    scene.env.clock.advance(31_000);

    let closed = scene.env.runtime.close_expired_turn(thread).await.unwrap();

    assert!(closed.is_some(), "o turno vencido não foi encerrado");
    assert!(!stdin.exists(), "o Trama disparou o StopFailure do agente");
}
