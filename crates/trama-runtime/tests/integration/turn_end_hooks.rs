//! Os hooks do fim do turno de provider (F09, F10, I17, I53 do grill do M4b): o `StopFailure`
//! depois de fechar um turno `failed`, ou `completed` com `max_tokens`, inclusive no processo que
//! encerra um turno de reserva vencida; o `Stop`, antes de fechar os outros `completed`, que pode
//! continuar o turno; e o `PostToolBatch`, uma vez por rodada com tools, antes do request seguinte.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use common::anthropic::{api_error, block_start, delta, message_end, message_start, text_block};
use common::{Ending, Env, PATIENCE, Reply, TestServer, finish, next, text_blocks, tool_use_block};
use serde_json::{Value, json};
use tempfile::TempDir;
use trama_core::{
    ContentBlock, HookEvent, HookNotice, HookNoticeKind, LeaseOwnerId, ModelRef, Role, StopReason,
    ThreadId, TurnState,
};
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
        self.settings(&json!({ "hooks": hooks }));
    }

    /// Grava as settings da instância.
    fn settings(&self, settings: &Value) {
        let file = self.env.runtime.instance().settings();
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, settings.to_string()).unwrap();
    }

    /// Os avisos de hook gravados no transcript da thread.
    async fn recorded(&self, thread: ThreadId) -> Vec<HookNotice> {
        let transcript = self.env.runtime.transcript(thread).await.unwrap();
        transcript
            .turns
            .iter()
            .flat_map(|record| &record.messages)
            .flat_map(|message| &message.content)
            .filter_map(|block| match block {
                ContentBlock::Hook(notice) => Some(notice.clone()),
                _ => None,
            })
            .collect()
    }

    /// As mensagens do request `index` ao modelo.
    fn sent(&self, index: usize) -> Vec<Value> {
        self.server.requests()[index].json()["messages"]
            .as_array()
            .unwrap()
            .clone()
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

/// O texto dos avisos de hook que o turno mandou.
fn hook_notices(events: &[trama_runtime::TurnEvent]) -> Vec<String> {
    events
        .iter()
        .filter_map(|event| match event {
            trama_runtime::TurnEvent::Hook(notice) => {
                Some(format!("{}: {}", notice.hook, notice.text))
            }
            _ => None,
        })
        .collect()
}

/// Cada JSON que um hook acrescentou como uma linha de `file`.
fn lines(file: &Path) -> Vec<Value> {
    fs::read_to_string(file)
        .unwrap_or_default()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

/// Uma resposta de texto, com que o modelo para.
fn said(id: &str, text: &str) -> Reply {
    Reply::sse(message_start(id, 10) + &text_block(0, &[text]) + &message_end("end_turn", 1))
}

/// Uma resposta que pede o `terminal` com `echo oi`.
fn asks_terminal(id: &str, call: &str) -> Reply {
    Reply::sse(
        message_start(id, 10)
            + &tool_use_block(0, call, "terminal", &json!({ "command": "echo oi" }))
            + &message_end("tool_use", 1),
    )
}

/// O texto do último bloco da mensagem.
fn last_text(message: &Value) -> &str {
    let content = message["content"].as_array().unwrap();
    content.last().unwrap()["text"].as_str().unwrap()
}

/// Um hook `Stop` que acrescenta cada entrada a `file` e bloqueia com o motivo `reason`; com
/// `once`, só enquanto o `stop_hook_active` é falso.
fn blocking_stop(scene: &Scene, file: &Path, reason: &str, once: bool) -> Value {
    let guard = if once {
        r#"[[ "$input" == *'"stop_hook_active":false'* ]] || exit 0"#
    } else {
        ""
    };
    let hook = scene.script(
        "stop.sh",
        &format!(
            "input=$(cat); echo \"$input\" >> '{file}'\n{guard}\necho '{reason}' >&2; exit 2",
            file = file.display()
        ),
    );
    script(&hook)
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

/// A entrada que o hook gravou, sem o `cwd` e o `transcript_path`, que variam com a pasta
/// temporária.
fn without_cwd(mut input: Value) -> Value {
    let input_fields = input.as_object_mut().unwrap();
    input_fields.remove("cwd");
    input_fields.remove("transcript_path");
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
    let (events, outcome) = finish(sent.started().unwrap()).await;

    assert!(matches!(outcome.turn.state, TurnState::Completed { .. }));
    // O StopFailure roda antes de o prompt_thread voltar; sem a entrada, os avisos dizem por quê,
    // como um hook que não chegou a começar.
    assert!(
        stdin.exists(),
        "o StopFailure não gravou a entrada; avisos dos hooks: {:?}",
        hook_notices(&events)
    );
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

#[tokio::test(flavor = "multi_thread")]
async fn the_stop_hook_runs_before_the_turn_closes_with_the_last_reply() {
    let scene = Scene::new().await;
    let stdin = scene.scratch("stdin.json");
    let (started, release) = (scene.scratch("started"), scene.scratch("release"));
    let hook = scene.script(
        "stop.sh",
        &format!(
            "cat > '{stdin}'; touch '{started}'; while ! test -e '{release}'; do sleep 0.02; done",
            stdin = stdin.display(),
            started = started.display(),
            release = release.display(),
        ),
    );
    scene.hooks(&json!({ "Stop": every(&[script(&hook)]) }));
    scene.server.reply(said("msg_1", "Pronto."));

    let handle = scene.env.start("Oi").await;
    let (thread, turn) = (handle.thread(), handle.turn());
    appears(&started).await;
    let running = scene.env.other_connection().turn(turn).unwrap();
    fs::write(&release, "").unwrap();
    let (_, outcome) = finish(handle).await;

    assert!(running.state.is_open(), "o turno fechou antes do Stop");
    assert_eq!(
        outcome.turn.state,
        TurnState::Completed {
            stop: StopReason::EndTurn
        }
    );
    assert_eq!(
        without_cwd(received(&stdin)),
        json!({
            "session_id": thread.to_string(),
            "hook_event_name": "Stop",
            "stop_hook_active": false,
            "last_assistant_message": "Pronto.",
        })
    );
    assert!(scene.recorded(thread).await.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_blocked_stop_continues_the_turn_with_the_reason_and_stop_hook_active() {
    let scene = Scene::new().await;
    let inputs = scene.scratch("inputs.jsonl");
    let hook = blocking_stop(&scene, &inputs, "rode os testes", true);
    scene.hooks(&json!({ "Stop": every(std::slice::from_ref(&hook)) }));
    scene.server.reply(said("msg_1", "Pronto."));
    scene.server.reply(said("msg_2", "Agora sim."));

    let handle = scene.env.start("Oi").await;
    let thread = handle.thread();
    let (events, outcome) = finish(handle).await;

    assert_eq!(
        outcome.turn.state,
        TurnState::Completed {
            stop: StopReason::EndTurn
        }
    );
    let sent = scene.sent(1);
    assert_eq!(sent.len(), 3, "{sent:?}");
    assert_eq!(sent[1]["role"], "assistant");
    assert_eq!(last_text(&sent[1]), "Pronto.");
    assert_eq!(sent[2]["role"], "user");
    assert_eq!(last_text(&sent[2]), "Stop hook feedback:\nrode os testes");
    let inputs = lines(&inputs);
    let seen: Vec<(&Value, &Value)> = inputs
        .iter()
        .map(|input| (&input["stop_hook_active"], &input["last_assistant_message"]))
        .collect();
    assert_eq!(
        seen,
        [
            (&json!(false), &json!("Pronto.")),
            (&json!(true), &json!("Agora sim.")),
        ]
    );
    let blocked = HookNotice {
        event: HookEvent::Stop,
        subject: None,
        hook: hook["command"].as_str().unwrap().to_owned(),
        kind: HookNoticeKind::Blocked,
        text: "rode os testes".to_owned(),
    };
    assert!(events.contains(&trama_runtime::TurnEvent::Hook(blocked.clone())));
    assert_eq!(scene.recorded(thread).await, [blocked]);
    let transcript = scene.env.runtime.transcript(thread).await.unwrap();
    let roles: Vec<Role> = transcript.turns[0]
        .messages
        .iter()
        .map(|message| message.role)
        .collect();
    assert_eq!(
        roles,
        [Role::User, Role::Assistant, Role::User, Role::Assistant]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_context_of_a_stop_hook_also_continues_the_turn() {
    let scene = Scene::new().await;
    let hook = scene.script(
        "stop.sh",
        r#"input=$(cat)
[[ "$input" == *'"stop_hook_active":false'* ]] || exit 0
echo '{"hookSpecificOutput": {"hookEventName": "Stop", "additionalContext": "confira o lint"}}'"#,
    );
    scene.hooks(&json!({ "Stop": every(&[script(&hook)]) }));
    scene.server.reply(said("msg_1", "Pronto."));
    scene.server.reply(said("msg_2", "Lint ok."));

    let (_, outcome) = finish(scene.env.start("Oi").await).await;

    assert!(matches!(outcome.turn.state, TurnState::Completed { .. }));
    let sent = scene.sent(1);
    assert_eq!(
        last_text(sent.last().unwrap()),
        "<system-reminder>\nStop hook additional context: confira o lint\n</system-reminder>"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stop_that_always_blocks_continues_up_to_the_limit_and_a_tool_call_resets_the_count() {
    let scene = Scene::new().await;
    let inputs = scene.scratch("inputs.jsonl");
    let hook = blocking_stop(&scene, &inputs, "de novo", false);
    scene.settings(&json!({
        "hooks": { "Stop": every(std::slice::from_ref(&hook)) },
        "max_stop_hook_continuations": 1,
    }));
    scene.server.reply(said("msg_1", "Um."));
    scene.server.reply(asks_terminal("msg_2", "toolu_1"));
    scene.server.reply(said("msg_3", "Três."));
    scene.server.reply(said("msg_4", "Quatro."));
    scene.server.reply(said("msg_5", "Cinco."));

    let handle = scene.env.start("Oi").await;
    let thread = handle.thread();
    let (_, outcome) = finish(handle).await;

    assert_eq!(
        outcome.turn.state,
        TurnState::Completed {
            stop: StopReason::EndTurn
        }
    );
    assert_eq!(scene.server.requests().len(), 4);
    assert_eq!(lines(&inputs).len(), 3);
    let ignored = HookNotice {
        event: HookEvent::Stop,
        subject: None,
        hook: hook["command"].as_str().unwrap().to_owned(),
        kind: HookNoticeKind::Ignored,
        text: "o turno já continuou 1 vez seguida por um Stop, o limite de \
               max_stop_hook_continuations"
            .to_owned(),
    };
    assert_eq!(scene.recorded(thread).await.last(), Some(&ignored));
}

#[tokio::test(flavor = "multi_thread")]
async fn without_the_setting_the_stop_continues_the_turn_8_times_in_a_row() {
    let scene = Scene::new().await;
    let inputs = scene.scratch("inputs.jsonl");
    let hook = blocking_stop(&scene, &inputs, "de novo", false);
    scene.hooks(&json!({ "Stop": every(&[hook]) }));
    for round in 1..=10 {
        scene
            .server
            .reply(said(&format!("msg_{round}"), &format!("Rodada {round}.")));
    }

    let (_, outcome) = finish(scene.env.start("Oi").await).await;

    assert!(matches!(outcome.turn.state, TurnState::Completed { .. }));
    assert_eq!(scene.server.requests().len(), 9);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stop_cannot_continue_a_turn_that_a_hook_already_stopped() {
    let scene = Scene::new().await;
    let inputs = scene.scratch("inputs.jsonl");
    let hook = blocking_stop(&scene, &inputs, "de novo", false);
    let halt = json!({ "type": "command", "command": r#"echo '{"continue": false}'"# });
    scene.hooks(&json!({
        "Stop": every(std::slice::from_ref(&hook)),
        "PostToolUse": group("Bash", &[halt]),
    }));
    scene.server.reply(Reply::sse(
        message_start("msg_1", 10)
            + &text_block(0, &["Vou rodar."])
            + &tool_use_block(1, "toolu_1", "terminal", &json!({ "command": "echo oi" }))
            + &message_end("tool_use", 1),
    ));
    scene.server.reply(said("msg_2", "Não devia chegar aqui."));

    let handle = scene.env.start("Oi").await;
    let thread = handle.thread();
    let (_, outcome) = finish(handle).await;

    assert_eq!(
        outcome.turn.state,
        TurnState::Completed {
            stop: StopReason::ToolUse
        }
    );
    assert_eq!(scene.server.requests().len(), 1);
    let inputs = lines(&inputs);
    assert_eq!(inputs.len(), 1);
    assert_eq!(inputs[0]["last_assistant_message"], "Vou rodar.");
    let recorded = scene.recorded(thread).await;
    let ignored: Vec<&HookNotice> = recorded
        .iter()
        .filter(|notice| notice.kind == HookNoticeKind::Ignored)
        .collect();
    assert_eq!(
        ignored,
        [&HookNotice {
            event: HookEvent::Stop,
            subject: None,
            hook: hook["command"].as_str().unwrap().to_owned(),
            kind: HookNoticeKind::Ignored,
            text: "o turno já tinha parado pelo freio de repetição ou por um hook".to_owned(),
        }]
    );
}

/// Uma rodada em que o modelo pede duas vezes o `terminal`, e depois a resposta que fecha.
fn two_calls_then(scene: &Scene, closing: &str) {
    scene.server.reply(Reply::sse(
        message_start("msg_1", 10)
            + &tool_use_block(0, "toolu_1", "terminal", &json!({ "command": "echo um" }))
            + &tool_use_block(1, "toolu_2", "terminal", &json!({ "command": "echo dois" }))
            + &message_end("tool_use", 1),
    ));
    scene.server.reply(said("msg_2", closing));
}

#[tokio::test(flavor = "multi_thread")]
async fn post_tool_batch_fires_once_per_round_with_each_call_and_its_result() {
    let scene = Scene::new().await;
    let inputs = scene.scratch("inputs.jsonl");
    let hook = json!({
        "type": "command",
        "command": format!("cat >> '{}'; echo >> '{}'", inputs.display(), inputs.display()),
    });
    scene.hooks(&json!({ "PostToolBatch": every(&[hook]) }));
    two_calls_then(&scene, "Pronto.");

    let handle = scene.env.start("Rode").await;
    let thread = handle.thread();
    let (_, outcome) = finish(handle).await;

    assert_eq!(
        outcome.turn.state,
        TurnState::Completed {
            stop: StopReason::EndTurn
        }
    );
    let inputs = lines(&inputs);
    assert_eq!(inputs.len(), 1, "{inputs:?}");
    assert_eq!(
        without_cwd(inputs[0].clone()),
        json!({
            "session_id": thread.to_string(),
            "hook_event_name": "PostToolBatch",
            "tool_calls": [
                {
                    "tool_name": "Bash",
                    "tool_input": { "command": "echo um" },
                    "tool_use_id": "toolu_1",
                    "tool_response": "um\nProcess exited with code 0",
                },
                {
                    "tool_name": "Bash",
                    "tool_input": { "command": "echo dois" },
                    "tool_use_id": "toolu_2",
                    "tool_response": "dois\nProcess exited with code 0",
                },
            ],
        })
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_context_of_post_tool_batch_reaches_the_model_before_the_next_request() {
    let scene = Scene::new().await;
    let hook = json!({
        "type": "command",
        "command": r#"echo '{"hookSpecificOutput": {"hookEventName": "PostToolBatch", "additionalContext": "rode o lint"}}'"#,
    });
    scene.hooks(&json!({ "PostToolBatch": every(&[hook]) }));
    two_calls_then(&scene, "Pronto.");

    let (_, outcome) = finish(scene.env.start("Rode").await).await;

    assert!(matches!(outcome.turn.state, TurnState::Completed { .. }));
    let sent = scene.sent(1);
    let last = sent.last().unwrap();
    assert_eq!(last["role"], "user");
    assert_eq!(
        last_text(last),
        "<system-reminder>\nPostToolBatch hook additional context: rode o lint\n</system-reminder>"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_blocking_post_tool_batch_ends_the_turn_without_another_request() {
    let scene = Scene::new().await;
    let hook = json!({ "type": "command", "command": "echo 'chega por hoje' >&2; exit 2" });
    scene.hooks(&json!({ "PostToolBatch": every(std::slice::from_ref(&hook)) }));
    two_calls_then(&scene, "Não devia chegar aqui.");

    let handle = scene.env.start("Rode").await;
    let thread = handle.thread();
    let (events, outcome) = finish(handle).await;

    assert_eq!(
        outcome.turn.state,
        TurnState::Completed {
            stop: StopReason::ToolUse
        }
    );
    assert_eq!(scene.server.requests().len(), 1);
    let blocked = HookNotice {
        event: HookEvent::PostToolBatch,
        subject: None,
        hook: hook["command"].as_str().unwrap().to_owned(),
        kind: HookNoticeKind::Blocked,
        text: "chega por hoje".to_owned(),
    };
    assert!(events.contains(&trama_runtime::TurnEvent::Hook(blocked.clone())));
    assert_eq!(scene.recorded(thread).await, [blocked]);
}
