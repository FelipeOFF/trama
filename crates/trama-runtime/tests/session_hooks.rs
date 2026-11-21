//! A sessão dos hooks e o `transcript_path` (I08, I20, I40 e I53 (5) do grill do M4b): a thread é
//! a sessão, o `SessionStart` dispara quando um processo começa a executar a thread e depois de
//! cada compactação, o `SessionEnd` dispara no fechamento do runtime, e cada thread mantém um JSONL
//! no formato do Claude Code, para onde o `transcript_path` aponta.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

mod common;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use common::agent::{FakeAgent, Script, model_option};
use common::anthropic::{block_start, block_stop, delta, message_end, message_start, text_block};
use common::{Env, Reply, TestServer, finish, tool_use_block};
use serde_json::{Value, json};
use tempfile::TempDir;
use trama_core::{ContentBlock, Role, ThreadId};
use trama_runtime::{ModelSpec, Prompt, Sent};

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

    /// Um hook que grava o stdin em `<name>.json` e copia o arquivo do `transcript_path` para
    /// `<name>.jsonl`, como ele estava quando o hook rodou.
    fn copying(&self, name: &str) -> Value {
        let hook = self.script(
            &format!("{name}.sh"),
            &format!(
                "input=$(cat); printf '%s' \"$input\" > '{stdin}'\n\
                 path=$(printf '%s' \"$input\" | sed -n 's/.*\"transcript_path\":\"\\([^\"]*\\)\".*/\\1/p')\n\
                 cp \"$path\" '{copy}'",
                stdin = self.stdin(name).display(),
                copy = self.copy(name).display(),
            ),
        );
        json!({ "type": "command", "command": format!("'{}'", hook.display()) })
    }

    /// O stdin que o hook [`Scene::copying`] `name` recebeu.
    fn stdin(&self, name: &str) -> PathBuf {
        self.scratch(&format!("{name}.json"))
    }

    /// A cópia do transcript que o hook [`Scene::copying`] `name` fez.
    fn copy(&self, name: &str) -> PathBuf {
        self.scratch(&format!("{name}.jsonl"))
    }

    /// O JSONL da thread na instância.
    fn transcript(&self, thread: ThreadId) -> PathBuf {
        self.env
            .instance()
            .join("transcripts")
            .join(format!("{thread}.jsonl"))
    }
}

/// Um grupo de hooks de um evento sem matcher.
fn every(hooks: &[Value]) -> Value {
    json!([{ "hooks": hooks }])
}

/// O JSON que um hook gravou em `file` a partir do stdin.
fn received(file: &Path) -> Value {
    let text = fs::read_to_string(file)
        .unwrap_or_else(|error| panic!("o hook não gravou {}: {error}", file.display()));
    serde_json::from_str(&text).unwrap()
}

/// As linhas de um JSONL.
fn lines(file: &Path) -> Vec<Value> {
    fs::read_to_string(file)
        .unwrap_or_else(|error| panic!("{} não existe: {error}", file.display()))
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

/// O texto da última mensagem do assistente num JSONL do Claude Code, como um script de hook o
/// lê: a última linha `assistant`, com os blocos de texto dela.
fn last_assistant_text(lines: &[Value]) -> String {
    let last = lines
        .iter()
        .rfind(|line| line["type"] == "assistant")
        .expect("nenhuma mensagem do assistente no transcript");
    last["message"]["content"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|block| block["type"] == "text")
        .map(|block| block["text"].as_str().unwrap())
        .collect::<Vec<_>>()
        .join("\n")
}

/// Uma resposta de texto, com que o modelo para.
fn said(id: &str, text: &str) -> Reply {
    Reply::sse(message_start(id, 10) + &text_block(0, &[text]) + &message_end("end_turn", 1))
}

#[tokio::test(flavor = "multi_thread")]
async fn the_hooks_read_the_thread_transcript_in_the_claude_code_format() {
    let scene = Scene::new().await;
    scene.hooks(&json!({ "Stop": every(&[scene.copying("stop")]) }));
    scene.server.reply(said("msg_1", "Oi, tudo bem"));

    let handle = scene.env.start("Olá").await;
    let thread = handle.thread();
    finish(handle).await;

    let file = scene.transcript(thread);
    assert_eq!(
        received(&scene.stdin("stop"))["transcript_path"],
        file.display().to_string()
    );
    let seen = lines(&scene.copy("stop"));
    assert_eq!(last_assistant_text(&seen), "Oi, tudo bem");
    let messages: Vec<_> = scene
        .env
        .runtime
        .transcript(thread)
        .await
        .unwrap()
        .turns
        .into_iter()
        .flat_map(|record| record.messages)
        .collect();
    let cwd = fs::canonicalize(scene.env.project()).unwrap();
    assert_eq!(
        seen,
        [
            json!({
                "type": "user",
                "message": { "role": "user", "content": "Olá" },
                "uuid": messages[0].id.to_string(),
                "parentUuid": null,
                "sessionId": thread.to_string(),
                "timestamp": "2025-11-16T17:00:00.000Z",
                "cwd": cwd.display().to_string(),
            }),
            json!({
                "type": "assistant",
                "message": {
                    "role": "assistant",
                    "model": "claude-opus-5-5",
                    "content": [{ "type": "text", "text": "Oi, tudo bem" }],
                },
                "uuid": messages[1].id.to_string(),
                "parentUuid": messages[0].id.to_string(),
                "sessionId": thread.to_string(),
                "timestamp": "2025-11-16T17:00:00.000Z",
                "cwd": cwd.display().to_string(),
            }),
        ]
    );
    assert_eq!(messages[1].role, Role::Assistant);
    assert_eq!(lines(&file), seen, "o fim do turno repetiu linhas");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_transcript_has_each_round_with_the_tools_named_as_in_claude_code() {
    let scene = Scene::new().await;
    scene.hooks(&json!({
        "PreToolUse": every(&[scene.copying("pre")]),
        "PostToolBatch": every(&[
            scene.copying("batch"),
            json!({ "type": "command", "command": "echo '{\"systemMessage\": \"Lote visto\"}'" }),
        ]),
    }));
    scene.server.reply(Reply::sse(
        message_start("msg_1", 10)
            + &tool_use_block(0, "toolu_1", "terminal", &json!({ "command": "echo oi" }))
            + &message_end("tool_use", 1),
    ));
    scene.server.reply(Reply::sse(
        message_start("msg_2", 10)
            + &block_start(0, json!({ "type": "thinking", "thinking": "" }))
            + &delta(
                0,
                json!({ "type": "thinking_delta", "thinking": "Deu certo" }),
            )
            + &delta(0, json!({ "type": "signature_delta", "signature": "sig" }))
            + &block_stop(0)
            + &text_block(1, &["Pronto"])
            + &message_end("end_turn", 1),
    ));

    let handle = scene.env.start("Rode o echo").await;
    let thread = handle.thread();
    finish(handle).await;

    let contents = |lines: &[Value]| -> Vec<Value> {
        lines
            .iter()
            .map(|line| json!([line["type"], line["message"]["content"]]))
            .collect()
    };
    let prompt = json!(["user", "Rode o echo"]);
    let asked = json!(["assistant", [{
        "type": "tool_use",
        "id": "toolu_1",
        "name": "Bash",
        "input": { "command": "echo oi" },
    }]]);
    let answered = json!(["user", [{
        "type": "tool_result",
        "tool_use_id": "toolu_1",
        "content": "oi\nProcess exited with code 0",
        "is_error": false,
    }]]);
    assert_eq!(
        contents(&lines(&scene.copy("pre"))),
        std::slice::from_ref(&prompt)
    );
    assert_eq!(
        contents(&lines(&scene.copy("batch"))),
        [prompt.clone(), asked.clone(), answered.clone()]
    );
    let file = lines(&scene.transcript(thread));
    assert_eq!(
        contents(&file),
        [
            prompt,
            asked,
            answered,
            json!(["assistant", [
                { "type": "thinking", "thinking": "Deu certo" },
                { "type": "text", "text": "Pronto" },
            ]])
        ]
    );
    let recorded = scene.env.runtime.transcript(thread).await.unwrap();
    let notices = recorded
        .turns
        .iter()
        .flat_map(|record| &record.messages)
        .filter(|message| {
            message
                .content
                .iter()
                .all(|block| matches!(block, ContentBlock::Hook(_)))
        })
        .count();
    assert_eq!(
        notices, 1,
        "o aviso do PostToolBatch não ficou numa mensagem própria"
    );
    let parents: Vec<&Value> = file.iter().map(|line| &line["parentUuid"]).collect();
    let uuids: Vec<&Value> = file.iter().map(|line| &line["uuid"]).collect();
    assert_eq!(parents[1..], uuids[..3]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_turn_in_another_process_appends_to_the_transcript_without_repeating_it() {
    let scene = Scene::new().await;
    scene.server.reply(said("msg_1", "Primeira"));
    scene.server.reply(said("msg_2", "Segunda"));
    let handle = scene.env.start("Um").await;
    let thread = handle.thread();
    finish(handle).await;

    let other = scene
        .env
        .other_runtime(&scene.server, |options| options)
        .await;
    let Sent::Started(handle) = other
        .prompt_thread(thread, Prompt::text("Dois"))
        .await
        .unwrap()
    else {
        panic!("o prompt entrou na fila");
    };
    finish(handle).await;

    let file = lines(&scene.transcript(thread));
    let said: Vec<&Value> = file
        .iter()
        .map(|line| &line["message"]["content"])
        .collect();
    assert_eq!(
        said,
        [
            &json!("Um"),
            &json!([{ "type": "text", "text": "Primeira" }]),
            &json!("Dois"),
            &json!([{ "type": "text", "text": "Segunda" }]),
        ]
    );
    assert_eq!(file[2]["parentUuid"], file[1]["uuid"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_claude_agent_thread_keeps_its_transcript_with_the_agent_reply_as_text() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([Script::handshake()
        .new_session("sess-1", &[model_option("default")])
        .accept_prompt()
        .chunk("sess-1", "msg-1", "Olá do agente")
        .idle("sess-1", "end_turn")]);
    let env = Env::with_agent(&server, &fake).await;
    let opened = env.runtime.open_workspace(env.project()).await.unwrap();
    let handle = env
        .runtime
        .start_thread(
            opened.opened.checkout.id,
            Prompt::text("Oi").with_model(ModelSpec::new("claude-agent", "default")),
        )
        .await
        .unwrap();
    let thread = handle.thread();
    finish(handle).await;

    let file = env
        .instance()
        .join("transcripts")
        .join(format!("{thread}.jsonl"));
    let said: Vec<Value> = lines(&file)
        .iter()
        .map(|line| json!([line["type"], line["message"]["content"]]))
        .collect();
    assert_eq!(
        said,
        [
            json!(["user", "Oi"]),
            json!(["assistant", [{ "type": "text", "text": "Olá do agente" }]]),
        ]
    );
}
