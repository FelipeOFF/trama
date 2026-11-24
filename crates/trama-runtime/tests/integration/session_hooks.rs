//! A sessão dos hooks e o `transcript_path` (I08, I20, I40 e I53 (5) do grill do M4b): a thread é
//! a sessão, o `SessionStart` dispara quando um processo começa a executar a thread e depois de
//! cada compactação, o `SessionEnd` dispara no fechamento do runtime, e cada thread mantém um JSONL
//! no formato do Claude Code, para onde o `transcript_path` aponta.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use common::agent::{FakeAgent, Script, model_option};
use common::anthropic::{
    block_start, block_stop, compaction_block, delta, listed, listing, message_end, message_start,
    text_block,
};
use common::xprotect;
use common::{Ending, Env, PATIENCE, Reply, TestServer, finish, next, tool_use_block};
use serde_json::{Value, json};
use tempfile::TempDir;
use trama_core::external::SessionId;
use trama_core::{ContentBlock, HookEvent, HookNotice, HookNoticeKind, Role, ThreadId};
use trama_db::DbError;
use trama_runtime::{ModelSpec, Prompt, Runtime, RuntimeError, Sent, TurnEvent};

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

    /// Um script na pasta dos scripts, com o corpo em bash.
    fn script(&self, name: &str, body: &str) -> PathBuf {
        let path = self.scratch(name);
        fs::write(&path, format!("#!/bin/bash\n{body}\n")).unwrap();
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
        json!({ "type": "command", "command": xprotect::bash(&hook) })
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

/// As linhas sem a do bloco `<checkout-path>` do primeiro turno (K40), que também vai ao JSONL
/// como mensagem da pessoa: os testes que olham a conversa a deixam de fora.
fn talk(lines: &[Value]) -> Vec<Value> {
    lines
        .iter()
        .filter(|line| !common::is_checkout_path(&line["message"]))
        .cloned()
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
    let seen = talk(&lines(&scene.copy("stop")));
    assert_eq!(last_assistant_text(&seen), "Oi, tudo bem");
    let messages: Vec<_> = scene
        .env
        .runtime
        .transcript(thread)
        .await
        .unwrap()
        .turns
        .into_iter()
        .flat_map(|record| {
            common::conversation(&record.messages)
                .into_iter()
                .cloned()
                .collect::<Vec<_>>()
        })
        .collect();
    let block = scene
        .env
        .other_connection()
        .load_transcript(thread)
        .unwrap()
        .turns[0]
        .messages[1]
        .id;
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
                // A linha de antes é a do bloco `<checkout-path>`, fora de `seen`.
                "parentUuid": block.to_string(),
                "sessionId": thread.to_string(),
                "timestamp": "2025-11-16T17:00:00.000Z",
                "cwd": cwd.display().to_string(),
            }),
        ]
    );
    assert_eq!(messages[1].role, Role::Assistant);
    assert_eq!(talk(&lines(&file)), seen, "o fim do turno repetiu linhas");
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
        talk(lines)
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
        .flat_map(|record| common::conversation(&record.messages))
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
    // Cada linha aponta a anterior, inclusive a do bloco `<checkout-path>` do primeiro turno.
    assert_eq!(parents[1..], uuids[..uuids.len() - 1]);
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
    prompted(&other, thread, "Dois").await;

    let file = talk(&lines(&scene.transcript(thread)));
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

/// Um hook que acrescenta cada entrada como uma linha de `file` e escreve `context` no stdout, o
/// contexto em texto puro do `SessionStart`.
fn recording_with(scene: &Scene, file: &Path, context: &str) -> Value {
    let hook = scene.script(
        "start.sh",
        &format!(
            "input=$(cat); echo \"$input\" >> '{file}'; echo '{context}'",
            file = file.display()
        ),
    );
    json!({ "type": "command", "command": xprotect::bash(&hook) })
}

/// O lembrete que o modelo lê com o contexto de um hook `SessionStart`.
fn session_reminder(text: &str) -> String {
    format!("<system-reminder>\nSessionStart hook additional context: {text}\n</system-reminder>")
}

/// As mensagens do request `index` ao modelo.
fn sent(scene: &Scene, index: usize) -> Vec<Value> {
    common::without_checkout_path(&scene.server.requests()[index].json())["messages"]
        .as_array()
        .unwrap()
        .clone()
}

/// Manda o prompt à thread pelo runtime e espera o turno terminar.
async fn prompted(runtime: &Runtime, thread: ThreadId, text: &str) {
    let Sent::Started(handle) = runtime
        .prompt_thread(thread, Prompt::text(text))
        .await
        .unwrap()
    else {
        panic!("o prompt entrou na fila");
    };
    finish(handle).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_thread_fires_session_start_with_startup_and_its_context_comes_before_the_prompt() {
    let scene = Scene::new().await;
    let inputs = scene.scratch("start.jsonl");
    scene.hooks(&json!({ "SessionStart": [{
        "matcher": "startup",
        "hooks": [recording_with(&scene, &inputs, "Contexto do projeto")],
    }] }));
    scene.server.reply(said("msg_1", "Oi"));

    let handle = scene.env.start("Olá").await;
    let thread = handle.thread();
    finish(handle).await;

    let input = &lines(&inputs)[0];
    assert_eq!(input["hook_event_name"], "SessionStart");
    assert_eq!(input["source"], "startup");
    assert_eq!(input["model"], "claude-opus-5-5");
    assert_eq!(input["session_id"], thread.to_string());
    assert_eq!(
        sent(&scene, 0),
        [
            json!({ "role": "user", "content": [
                { "type": "text", "text": session_reminder("Contexto do projeto") },
            ] }),
            json!({ "role": "user", "content": [{ "type": "text", "text": "Olá" }] }),
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_session_starts_once_per_process_and_resumes_in_another_process() {
    let scene = Scene::new().await;
    let inputs = scene.scratch("start.jsonl");
    scene.hooks(&json!({
        "SessionStart": every(&[recording_with(&scene, &inputs, "Contexto do projeto")]),
    }));
    for (id, text) in [("msg_1", "Um"), ("msg_2", "Dois"), ("msg_3", "Três")] {
        scene.server.reply(said(id, text));
    }

    let handle = scene.env.start("Um").await;
    let thread = handle.thread();
    finish(handle).await;
    prompted(&scene.env.runtime, thread, "Dois").await;
    let other = scene
        .env
        .other_runtime(&scene.server, |options| options)
        .await;
    prompted(&other, thread, "Três").await;

    let sources: Vec<Value> = lines(&inputs)
        .iter()
        .map(|input| input["source"].clone())
        .collect();
    assert_eq!(sources, [json!("startup"), json!("resume")]);
    let reminded = sent(&scene, 2)
        .iter()
        .filter(|message| {
            message
                .to_string()
                .contains("SessionStart hook additional context")
        })
        .count();
    assert_eq!(
        reminded, 2,
        "o segundo turno do processo disparou o SessionStart de novo"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn after_a_compaction_session_start_fires_with_compact_and_its_context_follows_the_marker() {
    let scene = Scene::new().await;
    let inputs = scene.scratch("start.jsonl");
    scene.hooks(&json!({ "SessionStart": [{
        "matcher": "compact",
        "hooks": [recording_with(&scene, &inputs, "Releia o plano")],
    }] }));
    let mut model = listed("claude-haiku-4-5", 32_000);
    model["max_input_tokens"] = json!(20_000);
    scene
        .server
        .always("GET", "/v1/models", listing(vec![model]));
    scene
        .server
        .reply(said("msg_1", &"palavra ".repeat(100_000 / 8)));
    scene
        .server
        .reply(said("msg_2", "<summary>\nResumo da conversa.\n</summary>"));
    scene.server.reply(said("msg_3", "Continuando."));
    let opened = scene
        .env
        .runtime
        .open_workspace(scene.env.project())
        .await
        .unwrap();
    let handle = scene
        .env
        .runtime
        .start_thread(
            opened.opened.checkout.id,
            Prompt::text("Escreva bastante")
                .with_model(ModelSpec::new("anthropic", "claude-haiku-4-5")),
        )
        .await
        .unwrap();
    let thread = handle.thread();
    finish(handle).await;
    assert!(
        !inputs.exists(),
        "o SessionStart do startup casou o matcher compact"
    );

    prompted(&scene.env.runtime, thread, "Continue").await;

    let input = &lines(&inputs)[..];
    assert_eq!(input.len(), 1, "{input:?}");
    assert_eq!(input[0]["source"], "compact");
    let after = sent(&scene, 2);
    let texts: Vec<&str> = after
        .iter()
        .flat_map(|message| message["content"].as_array().unwrap())
        .map(|block| block["text"].as_str().unwrap())
        .collect();
    assert_eq!(texts.len(), 3, "{texts:?}");
    assert!(texts[0].ends_with("<summary>\nResumo da conversa.\n</summary>"));
    assert_eq!(texts[1], "Continue");
    assert_eq!(texts[2], session_reminder("Releia o plano"));
}

#[tokio::test(flavor = "multi_thread")]
async fn after_a_native_compaction_in_the_last_round_the_context_reaches_the_next_request() {
    let scene = Scene::new().await;
    let inputs = scene.scratch("start.jsonl");
    scene.hooks(&json!({ "SessionStart": [{
        "matcher": "compact",
        "hooks": [recording_with(&scene, &inputs, "Releia o plano")],
    }] }));
    scene.server.reply(Reply::sse(
        message_start("msg_1", 12)
            + &compaction_block(0, Some("Resumo da conversa."))
            + &text_block(1, &["Primeira"])
            + &message_end("end_turn", 3),
    ));
    scene.server.reply(said("msg_2", "Segunda"));

    let handle = scene.env.start("Oi").await;
    let thread = handle.thread();
    finish(handle).await;
    prompted(&scene.env.runtime, thread, "De novo").await;

    let input = lines(&inputs);
    assert_eq!(input.len(), 1, "{input:?}");
    assert_eq!(input[0]["source"], "compact");
    let next = sent(&scene, 1);
    assert_eq!(
        next[0]["content"][0],
        json!({ "type": "compaction", "content": "Resumo da conversa." })
    );
    assert_eq!(
        next[0]["content"][1],
        json!({ "type": "text", "text": "Primeira" })
    );
    assert_eq!(
        next[1..],
        [
            json!({ "role": "user", "content": [{ "type": "text", "text": "De novo" }] }),
            json!({ "role": "user", "content": [
                { "type": "text", "text": session_reminder("Releia o plano") },
            ] }),
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn closing_the_runtime_fires_session_end_once_for_each_thread_it_ran() {
    let scene = Scene::new().await;
    let inputs = scene.scratch("end.jsonl");
    let recording = scene.script(
        "end.sh",
        &format!("input=$(cat); echo \"$input\" >> '{}'", inputs.display()),
    );
    // O orçamento padrão do SessionEnd, de 1,5 s, não basta para o bash na máquina carregada: o
    // `timeout` declarado o estende até 60 s.
    scene.hooks(&json!({ "SessionEnd": every(&[
        json!({
            "type": "command",
            "command": xprotect::bash(&recording),
            "timeout": 60,
        }),
        json!({ "type": "command", "command": "echo 'sem rede' >&2; exit 1" }),
    ]) }));
    scene.server.reply(said("msg_1", "Um"));
    scene.server.reply(said("msg_2", "Dois"));
    let first = scene.env.start("Um").await;
    let second = scene.env.start("Dois").await;
    let threads = [first.thread(), second.thread()];
    finish(first).await;
    finish(second).await;
    assert!(
        !inputs.exists(),
        "o SessionEnd disparou antes do fechamento"
    );

    let notices = scene.env.runtime.close().await;
    scene.env.runtime.close().await;

    let mut ended: Vec<(String, String)> = lines(&inputs)
        .into_iter()
        .map(|input| {
            assert_eq!(input["hook_event_name"], "SessionEnd");
            (
                input["session_id"].as_str().unwrap().to_owned(),
                input["reason"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    ended.sort();
    let mut expected: Vec<(String, String)> = threads
        .iter()
        .map(|thread| (thread.to_string(), "other".to_owned()))
        .collect();
    expected.sort();
    assert_eq!(ended, expected);
    let failed: Vec<&HookNotice> = notices
        .iter()
        .filter(|notice| notice.kind == HookNoticeKind::Failed)
        .collect();
    assert_eq!(failed.len(), 2, "{notices:?}");
    assert!(
        failed
            .iter()
            .all(|notice| notice.event == HookEvent::SessionEnd)
    );
}

/// Manda prompts à thread pelo runtime, um turno de cada vez, até o transcript dela ter o texto, e
/// desiste depois da paciência. O hook em segundo plano termina quando quer, e o que ele deixou
/// entra na rodada seguinte.
async fn prompted_until(scene: &Scene, runtime: &Runtime, thread: ThreadId, text: &str) {
    let started = Instant::now();
    loop {
        prompted(runtime, thread, "Mais").await;
        let transcript = runtime.transcript(thread).await.unwrap();
        let found = transcript
            .turns
            .iter()
            .flat_map(|record| common::conversation(&record.messages))
            .flat_map(|message| &message.content)
            .any(|block| matches!(block, ContentBlock::Text { text: said } if said.contains(text)));
        if found {
            return;
        }
        assert!(
            started.elapsed() < PATIENCE,
            "o contexto `{text}` não chegou à thread; requests: {}",
            scene.server.fixed_requests().len()
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_async_session_start_does_not_repeat_the_same_context_in_each_process() {
    let scene = Scene::new().await;
    let count = scene.scratch("count");
    let hook = scene.script(
        "start.sh",
        &format!(
            "n=$(( $(cat '{count}' 2>/dev/null || echo 0) + 1 )); echo $n > '{count}'\n\
             echo \"{{\\\"hookSpecificOutput\\\": {{\\\"hookEventName\\\": \\\"SessionStart\\\", \
             \\\"additionalContext\\\": \\\"Contexto fixo\\\"}}, \\\"systemMessage\\\": \\\"Rodada $n\\\"}}\"",
            count = count.display()
        ),
    );
    scene.hooks(&json!({ "SessionStart": every(&[json!({
        "type": "command",
        "command": xprotect::bash(&hook),
        "async": true,
    })]) }));
    scene
        .server
        .always("POST", "/v1/messages", said("msg_1", "Feito"));

    let handle = scene.env.start("Um").await;
    let thread = handle.thread();
    finish(handle).await;
    prompted_until(&scene, &scene.env.runtime, thread, "Rodada 1").await;
    let other = scene
        .env
        .other_runtime(&scene.server, |options| options)
        .await;
    prompted_until(&scene, &other, thread, "Rodada 2").await;

    let transcript = other.transcript(thread).await.unwrap();
    let fixed = transcript
        .turns
        .iter()
        .flat_map(|record| common::conversation(&record.messages))
        .flat_map(|message| &message.content)
        .filter(|block| {
            matches!(block, ContentBlock::Text { text } if text.contains(&session_reminder("Contexto fixo")))
        })
        .count();
    assert_eq!(
        fixed, 1,
        "o mesmo contexto do SessionStart em segundo plano entrou de novo"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn deleting_a_thread_takes_its_transcript_its_files_and_its_children_along() {
    let scene = Scene::new().await;
    let ended = scene.scratch("end.jsonl");
    // O texto do hook passa do limite e vai para um arquivo da thread.
    scene.hooks(&json!({
        "UserPromptSubmit": every(&[json!({
            "type": "command",
            "command": "head -c 12000 /dev/zero | tr '\\0' x",
        })]),
        "SessionEnd": every(&[json!({
            "type": "command",
            "command": format!("input=$(cat); echo \"$input\" >> '{}'", ended.display()),
            "timeout": 60,
        })]),
    }));
    scene.server.reply(said("msg_1", "Um"));
    scene.server.reply(said("msg_2", "Dois"));
    let handle = scene.env.start("Um").await;
    let deleted = handle.thread();
    finish(handle).await;
    let handle = scene.env.start("Dois").await;
    let kept = handle.thread();
    finish(handle).await;
    let mut db = scene.env.other_connection();
    let version = db.thread(deleted).unwrap().mutation_version;
    let child = db
        .child_thread(deleted, &SessionId::new("sess-1"), version)
        .unwrap()
        .id;
    let files = |thread: ThreadId| scene.env.runtime.instance().thread_files(thread);
    for thread in [deleted, kept] {
        assert!(scene.transcript(thread).is_file());
        assert!(files(thread).is_dir(), "o texto longo não virou arquivo");
    }

    scene.env.runtime.delete_thread(deleted).await.unwrap();

    for thread in [deleted, child] {
        assert!(
            matches!(db.thread(thread), Err(DbError::NotFound { .. })),
            "a thread {thread} ficou no banco"
        );
    }
    assert!(!scene.transcript(deleted).exists());
    assert!(!files(deleted).exists());
    assert_eq!(
        scene
            .env
            .runtime
            .transcript(kept)
            .await
            .unwrap()
            .turns
            .len(),
        1
    );
    assert!(scene.transcript(kept).is_file());
    assert!(files(kept).is_dir());
    scene.env.runtime.close().await;
    let sessions: Vec<Value> = lines(&ended)
        .iter()
        .map(|input| input["session_id"].clone())
        .collect();
    assert_eq!(sessions, [json!(kept.to_string())]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_thread_with_an_open_turn_is_not_deleted() {
    let scene = Scene::new().await;
    scene.server.reply(
        Reply::sse(
            message_start("msg_1", 12)
                + &block_start(0, json!({ "type": "text", "text": "" }))
                + &delta(0, json!({ "type": "text_delta", "text": "Olá" })),
        )
        .ending(Ending::Hang),
    );
    let mut handle = scene.env.start("Oi").await;
    let thread = handle.thread();
    loop {
        match next(&mut handle).await {
            Some(TurnEvent::Text { .. }) => break,
            Some(_) => {}
            None => panic!("o turno terminou antes de responder"),
        }
    }

    let refused = scene.env.runtime.delete_thread(thread).await;

    assert!(
        matches!(
            refused,
            Err(RuntimeError::Db(DbError::ThreadRunning { .. }))
        ),
        "{refused:?}"
    );
    handle.cancel();
    finish(handle).await;
    assert_eq!(
        scene
            .env
            .runtime
            .transcript(thread)
            .await
            .unwrap()
            .turns
            .len(),
        1
    );
}
