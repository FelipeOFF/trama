//! O `UserPromptSubmit` pela API do runtime (I17, I24 do grill do M4b): o hook roda no processo
//! que recebe o prompt, antes de ele ser gravado ou entrar na fila, na thread nova, na ociosa, na
//! fila e no enviar agora. Um bloqueio recusa o envio, e nada é gravado; o contexto fica gravado
//! junto com o prompt, e a mensagem que sai da fila não dispara o hook de novo.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use common::agent::{FakeAgent, Script};
use common::anthropic::{block_start, delta, message_end, message_start, text_block};
use common::xprotect;
use common::{Ending, Env, PATIENCE, Reply, TestServer, finish, next};
use serde_json::{Value, json};
use tempfile::TempDir;
use trama_core::{ContentBlock, HookEvent, HookNotice, HookNoticeKind, Role, ThreadId};
use trama_runtime::{ModelSpec, Prompt, RuntimeError, Sent, TurnEvent};

/// Um runtime com hooks declarados nas settings da instância.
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
        Self::with(server, env)
    }

    fn with(server: TestServer, env: Env) -> Self {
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

    /// Grava as settings da instância com hooks `UserPromptSubmit`.
    fn prompt_hooks(&self, hooks: &[Value]) {
        let file = self.env.runtime.instance().settings();
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        let settings = json!({ "hooks": { "UserPromptSubmit": [{ "hooks": hooks }] } });
        fs::write(file, settings.to_string()).unwrap();
    }

    /// Um hook `command` com o corpo em bash.
    fn hook(&self, name: &str, body: &str) -> Value {
        let path = self.scratch(name);
        fs::write(&path, format!("#!/bin/bash\n{body}\n")).unwrap();
        json!({ "type": "command", "command": xprotect::bash(&path) })
    }

    /// Um hook que acrescenta cada entrada como uma linha de `file`.
    fn recording(&self, file: &Path) -> Value {
        self.hook(
            "record.sh",
            &format!("cat >> '{0}'; echo >> '{0}'", file.display()),
        )
    }

    /// A primeira thread do workspace do projeto, se há uma.
    async fn threads(&self) -> usize {
        let opened = self
            .env
            .runtime
            .open_workspace(self.env.project())
            .await
            .unwrap();
        self.env
            .runtime
            .threads(opened.opened.workspace.id)
            .await
            .unwrap()
            .len()
    }

    async fn checkout(&self) -> trama_core::CheckoutId {
        let opened = self
            .env
            .runtime
            .open_workspace(self.env.project())
            .await
            .unwrap();
        opened.opened.checkout.id
    }
}

/// Cada JSON que um hook acrescentou como uma linha de `file`.
fn lines(file: &Path) -> Vec<Value> {
    fs::read_to_string(file)
        .unwrap_or_default()
        .lines()
        .filter(|line| !line.is_empty())
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

/// Os prompts que o hook recebeu, na ordem.
fn prompts(file: &Path) -> Vec<String> {
    lines(file)
        .iter()
        .map(|input| input["prompt"].as_str().unwrap().to_owned())
        .collect()
}

/// Uma resposta de texto, com que o modelo para.
fn said(id: &str, text: &str) -> Reply {
    Reply::sse(message_start(id, 10) + &text_block(0, &[text]) + &message_end("end_turn", 1))
}

/// Uma resposta que manda "Olá" e espera, com a conexão aberta, até o turno desistir dela.
fn hanging() -> Reply {
    Reply::sse(
        message_start("msg_1", 10)
            + &block_start(0, json!({ "type": "text", "text": "" }))
            + &delta(0, json!({ "type": "text_delta", "text": "Olá" })),
    )
    .ending(Ending::Hang)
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

/// O lembrete com o contexto do hook, como o modelo o lê.
fn reminder(text: &str) -> String {
    format!(
        "<system-reminder>\nUserPromptSubmit hook additional context: {text}\n</system-reminder>"
    )
}

/// O conteúdo da primeira mensagem `user` do primeiro turno da thread.
async fn first_prompt(scene: &Scene, thread: ThreadId) -> Vec<ContentBlock> {
    let transcript = scene.env.runtime.transcript(thread).await.unwrap();
    transcript.turns[0].messages[0].content.clone()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_hook_gets_the_prompt_of_a_new_thread_before_the_thread_is_recorded() {
    let scene = Scene::new().await;
    let stdin = scene.scratch("stdin.json");
    let (started, release) = (scene.scratch("started"), scene.scratch("release"));
    let hook = scene.hook(
        "wait.sh",
        &format!(
            "cat > '{stdin}'; touch '{started}'; while ! test -e '{release}'; do sleep 0.02; done",
            stdin = stdin.display(),
            started = started.display(),
            release = release.display(),
        ),
    );
    scene.prompt_hooks(&[hook]);
    scene.server.reply(said("msg_1", "Olá."));
    let checkout = scene.checkout().await;

    let runtime = scene.env.runtime.clone();
    let starting = tokio::spawn(async move {
        runtime
            .start_thread(checkout, Prompt::text("Oi, Trama"))
            .await
    });
    appears(&started).await;
    let before = scene.threads().await;
    fs::write(&release, "").unwrap();
    let handle = starting.await.unwrap().unwrap();
    let thread = handle.thread();
    finish(handle).await;

    assert_eq!(before, 0, "a thread foi gravada antes do hook");
    let input: Value = serde_json::from_str(&fs::read_to_string(&stdin).unwrap()).unwrap();
    assert_eq!(input["hook_event_name"], "UserPromptSubmit");
    assert_eq!(input["session_id"], thread.to_string());
    assert_eq!(input["prompt"], "Oi, Trama");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_blocked_prompt_is_refused_with_the_reason_and_nothing_is_recorded() {
    let scene = Scene::new().await;
    scene.prompt_hooks(&[scene.hook("block.sh", "echo 'o prompt tem um token' >&2; exit 2")]);
    let checkout = scene.checkout().await;

    let refused = scene
        .env
        .runtime
        .start_thread(checkout, Prompt::text("meu token é abc"))
        .await
        .unwrap_err();

    assert!(
        matches!(&refused, RuntimeError::PromptBlocked { reason } if reason == "o prompt tem um token"),
        "{refused:?}"
    );
    assert_eq!(
        refused.to_string(),
        "um hook UserPromptSubmit recusou o prompt, que não foi enviado: o prompt tem um token"
    );
    assert_eq!(scene.threads().await, 0);
    assert!(scene.server.requests().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_hook_that_asks_to_stop_also_refuses_the_prompt() {
    let scene = Scene::new().await;
    scene.prompt_hooks(&[scene.hook(
        "halt.sh",
        r#"echo '{"continue": false, "stopReason": "fora do horário"}'"#,
    )]);
    let checkout = scene.checkout().await;

    let refused = scene
        .env
        .runtime
        .start_thread(checkout, Prompt::text("Oi"))
        .await
        .unwrap_err();

    assert!(
        matches!(&refused, RuntimeError::PromptBlocked { reason } if reason == "fora do horário"),
        "{refused:?}"
    );
    assert_eq!(scene.threads().await, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_context_and_the_plain_text_of_the_hooks_are_recorded_with_the_prompt() {
    let scene = Scene::new().await;
    let json = scene.hook(
        "json.sh",
        r#"echo '{"hookSpecificOutput": {"hookEventName": "UserPromptSubmit", "additionalContext": "o projeto usa Rust"}}'"#,
    );
    let plain = scene.hook("plain.sh", "echo 'hoje é sexta'");
    scene.prompt_hooks(&[json.clone(), plain.clone()]);
    scene.server.reply(said("msg_1", "Olá."));

    let handle = scene.env.start("Oi").await;
    let thread = handle.thread();
    let (events, _) = finish(handle).await;

    let context = format!(
        "{}\n{}",
        reminder("o projeto usa Rust"),
        reminder("hoje é sexta")
    );
    let notice = |hook: &Value, text: &str| HookNotice {
        event: HookEvent::UserPromptSubmit,
        subject: None,
        hook: hook["command"].as_str().unwrap().to_owned(),
        kind: HookNoticeKind::Context,
        text: text.to_owned(),
    };
    let notices = [
        notice(&json, "o projeto usa Rust"),
        notice(&plain, "hoje é sexta"),
    ];
    assert_eq!(
        first_prompt(&scene, thread).await,
        [
            ContentBlock::Text {
                text: "Oi".to_owned()
            },
            ContentBlock::Text {
                text: context.clone()
            },
            ContentBlock::Hook(notices[0].clone()),
            ContentBlock::Hook(notices[1].clone()),
        ]
    );
    for notice in &notices {
        assert!(
            events.contains(&TurnEvent::Hook(notice.clone())),
            "{events:?}"
        );
    }
    let sent = scene.server.requests()[0].json();
    let first = &sent["messages"][0]["content"];
    assert_eq!(first[0]["text"], "Oi");
    assert_eq!(first[1]["text"], context.as_str());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_prompt_to_an_idle_thread_runs_the_hook_and_a_refusal_records_nothing() {
    let scene = Scene::new().await;
    let inputs = scene.scratch("inputs.jsonl");
    scene.prompt_hooks(&[scene.recording(&inputs)]);
    scene.server.reply(said("msg_1", "Olá."));
    let handle = scene.env.start("Oi").await;
    let thread = handle.thread();
    finish(handle).await;
    let block = scene.hook("block.sh", "echo 'agora não' >&2; exit 2");
    scene.prompt_hooks(&[scene.recording(&inputs), block]);

    let refused = scene
        .env
        .runtime
        .prompt_thread(thread, Prompt::text("De novo"))
        .await
        .unwrap_err();

    assert!(
        matches!(refused, RuntimeError::PromptBlocked { .. }),
        "{refused:?}"
    );
    assert_eq!(prompts(&inputs), ["Oi", "De novo"]);
    let transcript = scene.env.runtime.transcript(thread).await.unwrap();
    assert_eq!(transcript.turns.len(), 1);
    assert_eq!(scene.server.requests().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_queued_message_runs_the_hook_where_it_is_sent_and_not_again_when_it_leaves_the_queue() {
    let scene = Scene::new().await;
    let inputs = scene.scratch("inputs.jsonl");
    let context = scene.hook(
        "context.sh",
        r#"input=$(cat)
[[ "$input" == *'"prompt":"Na fila"'* ]] || exit 0
echo 'veio da fila'"#,
    );
    scene.prompt_hooks(&[scene.recording(&inputs), context]);
    scene.server.reply(hanging());
    scene.server.reply(said("msg_2", "Li a fila."));
    let mut handle = scene.env.start("Oi").await;
    let thread = handle.thread();
    next(&mut handle).await;

    let sent = scene
        .env
        .runtime
        .prompt_thread(thread, Prompt::text("Na fila"))
        .await
        .unwrap();
    let Sent::Queued(queued) = sent else {
        panic!("a mensagem não entrou na fila");
    };
    handle.cancel();
    let (events, _) = finish(handle).await;

    assert_eq!(
        queued.content[..2],
        [
            ContentBlock::Text {
                text: "Na fila".to_owned()
            },
            ContentBlock::Text {
                text: reminder("veio da fila")
            },
        ]
    );
    assert!(
        events
            .iter()
            .any(|event| matches!(event, TurnEvent::NextTurn { .. })),
        "a fila não abriu o turno seguinte: {events:?}"
    );
    assert_eq!(prompts(&inputs), ["Oi", "Na fila"]);
    let transcript = scene.env.runtime.transcript(thread).await.unwrap();
    let delivered = &transcript.turns[1].messages[0];
    assert_eq!(delivered.role, Role::User);
    assert_eq!(delivered.content, queued.content);
}

/// Whether the thread is on the default model now.
async fn on_default(scene: &Scene, thread: ThreadId) -> bool {
    scene
        .env
        .runtime
        .thread_default_model(thread)
        .await
        .unwrap()
        .follows()
}

/// A prompt that asks for Opus.
fn asking(text: &str) -> Prompt {
    Prompt::text(text).with_model("anthropic/claude-opus-5-5".parse().unwrap())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_prompt_or_edit_that_asks_for_a_model_leaves_the_thread_on_the_default() {
    let scene = Scene::new().await;
    scene.server.reply(said("msg_1", "Olá."));
    let handle = scene.env.start("Oi").await;
    let thread = handle.thread();
    finish(handle).await;
    let born = on_default(&scene, thread).await;
    let block = scene.hook("block.sh", "echo 'agora não' >&2; exit 2");
    scene.prompt_hooks(&[block]);
    let runtime = &scene.env.runtime;

    let prompt = runtime
        .prompt_thread(thread, asking("No Opus"))
        .await
        .unwrap_err();
    let now = runtime
        .send_now(thread, asking("Já no Opus"))
        .await
        .unwrap_err();
    scene.prompt_hooks(&[]);
    let edit = runtime
        .edit_message(thread, trama_core::MessageId::new(), asking("Editado"))
        .await
        .unwrap_err();

    assert!(born);
    for refused in [&prompt, &now] {
        assert!(
            matches!(refused, RuntimeError::PromptBlocked { .. }),
            "{refused:?}"
        );
    }
    assert!(
        matches!(edit, RuntimeError::Db(trama_db::DbError::NotFound { .. })),
        "{edit:?}"
    );
    assert!(on_default(&scene, thread).await);
}

#[tokio::test(flavor = "multi_thread")]
async fn send_now_runs_the_hook_before_cancelling_the_open_turn() {
    let scene = Scene::new().await;
    let inputs = scene.scratch("inputs.jsonl");
    scene.prompt_hooks(&[scene.recording(&inputs)]);
    scene.server.reply(hanging());
    let mut handle = scene.env.start("Oi").await;
    let thread = handle.thread();
    next(&mut handle).await;
    let block = scene.hook("block.sh", "echo 'agora não' >&2; exit 2");
    scene.prompt_hooks(&[scene.recording(&inputs), block]);

    let refused = scene
        .env
        .runtime
        .send_now(thread, Prompt::text("Já"))
        .await
        .unwrap_err();

    assert!(
        matches!(refused, RuntimeError::PromptBlocked { .. }),
        "{refused:?}"
    );
    assert_eq!(prompts(&inputs), ["Oi", "Já"]);
    let open = scene.env.other_connection().open_turn(thread).unwrap();
    assert_eq!(open.map(|turn| turn.id), Some(handle.turn()));
    handle.cancel();
    finish(handle).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_thread_of_an_external_agent_leaves_the_hook_to_the_agent() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([Script::handshake()
        .new_session("sess-1", &[])
        .accept_prompt()
        .chunk("sess-1", "msg-1", "Olá")
        .idle("sess-1", "end_turn")]);
    let command = fake.executable().display().to_string();
    let env = Env::with(&server, move |options| {
        options
            .with_setting("agents.agy", json!({ "command": command }))
            .with_agent_environment([("PATH", std::ffi::OsString::from("/usr/bin:/bin"))])
    })
    .await;
    let scene = Scene::with(server, env);
    let inputs = scene.scratch("inputs.jsonl");
    scene.prompt_hooks(&[scene.recording(&inputs)]);
    let checkout = scene.checkout().await;

    let handle = scene
        .env
        .runtime
        .start_thread(
            checkout,
            Prompt::text("Oi").with_model(ModelSpec::new("agy", "default")),
        )
        .await
        .unwrap();
    finish(handle).await;

    assert!(lines(&inputs).is_empty(), "o Trama rodou o hook do agente");
}
