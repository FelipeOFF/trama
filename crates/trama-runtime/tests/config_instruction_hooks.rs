//! O `InstructionsLoaded` pela API do runtime (I42 do grill do M4b): o evento dispara para cada
//! arquivo de instruções no primeiro turno da thread no processo, depois só quando um arquivo entra
//! ou muda, e em cada instrução aninhada que uma tool anexa.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

mod common;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use common::anthropic::{message_end, message_start, text_block};
use common::{Env, Reply, TestServer, finish};
use serde_json::{Value, json};
use tempfile::TempDir;
use trama_core::{ContentBlock, HookEvent, HookNotice, HookNoticeKind, ThreadId, TurnState};
use trama_runtime::{Prompt, Runtime, Sent, TurnEvent};

/// Um turno de provider com hooks nas settings da instância.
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

    fn scratch(&self, name: &str) -> PathBuf {
        self.scratch.path().join(name)
    }

    /// Grava as settings da instância com este bloco `hooks`.
    fn hooks(&self, hooks: &Value) {
        write(
            &self.env.runtime.instance().settings(),
            &json!({ "hooks": hooks }).to_string(),
        );
    }

    /// Um hook que acrescenta cada entrada que recebe como uma linha de `<name>.jsonl`.
    fn recording(&self, name: &str) -> Value {
        let path = self.scratch(&format!("{name}.sh"));
        let log = self.log(name);
        fs::write(
            &path,
            format!(
                "#!/bin/bash\ninput=$(cat); printf '%s\\n' \"$input\" >> '{}'\n",
                log.display()
            ),
        )
        .unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        json!({ "type": "command", "command": format!("'{}'", path.display()) })
    }

    /// O arquivo do hook [`Scene::recording`] `name`.
    fn log(&self, name: &str) -> PathBuf {
        self.scratch(&format!("{name}.jsonl"))
    }

    /// O projeto, pelo caminho real, como o turno o vê.
    fn project(&self) -> PathBuf {
        fs::canonicalize(self.env.project()).unwrap()
    }
}

fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

/// Um grupo de hooks de um evento sem matcher.
fn every(hooks: &[Value]) -> Value {
    json!([{ "hooks": hooks }])
}

/// As entradas que um hook [`Scene::recording`] gravou, nenhuma quando ele não rodou.
fn entries(log: &Path) -> Vec<Value> {
    fs::read_to_string(log)
        .unwrap_or_default()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

/// Uma resposta de texto, com que o modelo para.
fn said(id: &str, text: &str) -> Reply {
    Reply::sse(message_start(id, 10) + &text_block(0, &[text]) + &message_end("end_turn", 1))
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

/// O que o `InstructionsLoaded` recebeu de cada arquivo: o caminho, o tipo e o motivo.
fn loaded(entries: &[Value]) -> Vec<(String, String, String)> {
    entries
        .iter()
        .map(|entry| {
            assert_eq!(entry["hook_event_name"], "InstructionsLoaded");
            (
                entry["file_path"].as_str().unwrap().to_owned(),
                entry["memory_type"].as_str().unwrap().to_owned(),
                entry["load_reason"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

fn file(path: &Path, memory: &str, reason: &str) -> (String, String, String) {
    (
        path.display().to_string(),
        memory.to_owned(),
        reason.to_owned(),
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn instructions_loaded_fires_for_each_file_on_the_first_turn_and_then_for_what_changes() {
    let scene = Scene::new().await;
    scene.hooks(&json!({ "InstructionsLoaded": every(&[scene.recording("loaded")]) }));
    let personal = scene.env.home().join(".claude/CLAUDE.md");
    write(&personal, "Regras pessoais.");
    write(&scene.env.project().join("AGENTS.md"), "Regras do projeto.");
    for (id, text) in [("msg_1", "Um"), ("msg_2", "Dois"), ("msg_3", "Três")] {
        scene.server.reply(said(id, text));
    }
    scene.server.reply(said("msg_4", "Quatro"));

    let handle = scene.env.start("Um").await;
    let thread = handle.thread();
    finish(handle).await;

    let log = scene.log("loaded");
    let project = scene.project().join("AGENTS.md");
    let first = entries(&log);
    assert_eq!(
        loaded(&first),
        [
            file(&personal, "User", "session_start"),
            file(&project, "Project", "session_start"),
        ]
    );
    assert_eq!(first[0]["session_id"], thread.to_string());
    assert!(first[0].get("trigger_file_path").is_none(), "{}", first[0]);

    prompted(&scene.env.runtime, thread, "Dois").await;
    assert_eq!(entries(&log).len(), 2, "um arquivo que não mudou disparou");

    let added = scene.env.home().join("AGENTS.md");
    write(&added, "Mais regras pessoais.");
    write(&scene.env.project().join("AGENTS.md"), "Regras novas.");
    prompted(&scene.env.runtime, thread, "Três").await;
    assert_eq!(
        loaded(&entries(&log)[2..]),
        [
            file(&added, "User", "session_start"),
            file(&project, "Project", "session_start"),
        ]
    );

    let other = scene
        .env
        .other_runtime(&scene.server, |options| options)
        .await;
    prompted(&other, thread, "Quatro").await;
    assert_eq!(
        loaded(&entries(&log)[4..]),
        [
            file(&added, "User", "session_start"),
            file(&personal, "User", "session_start"),
            file(&project, "Project", "session_start"),
        ],
        "o primeiro turno da thread em outro processo não disparou para cada arquivo"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_instructions_loaded_hook_that_fails_leaves_a_notice_and_the_turn_goes_on() {
    let scene = Scene::new().await;
    let broken = json!({ "type": "command", "command": "echo quebrou >&2; exit 1" });
    scene.hooks(&json!({ "InstructionsLoaded": every(&[broken]) }));
    write(&scene.env.project().join("AGENTS.md"), "Regras do projeto.");
    scene.server.reply(said("msg_1", "Oi"));

    let handle = scene.env.start("Olá").await;
    let thread = handle.thread();
    let (events, outcome) = finish(handle).await;

    assert!(
        matches!(outcome.turn.state, TurnState::Completed { .. }),
        "{:?}",
        outcome.turn.state
    );
    let failed = |notice: &HookNotice| {
        notice.event == HookEvent::InstructionsLoaded && notice.kind == HookNoticeKind::Failed
    };
    let warned = events
        .iter()
        .any(|event| matches!(event, TurnEvent::Hook(notice) if failed(notice)));
    assert!(warned, "a falha não avisou: {events:#?}");
    let transcript = scene
        .env
        .other_connection()
        .load_transcript(thread)
        .unwrap();
    let kept = transcript
        .turns
        .iter()
        .flat_map(|record| &record.messages)
        .flat_map(|message| &message.content)
        .any(|block| matches!(block, ContentBlock::Hook(notice) if failed(notice)));
    assert!(kept, "a falha não ficou no transcript");
}

/// A resposta do modelo que pede a tool `name` com `input`, na chamada `id`.
fn calls(id: &str, name: &str, input: &Value) -> Reply {
    Reply::sse(
        message_start(&format!("msg_{id}"), 10)
            + &common::tool_use_block(0, id, name, input)
            + &message_end("tool_use", 5),
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn instructions_loaded_fires_for_each_nested_file_a_tool_attaches_with_the_touched_file() {
    let scene = Scene::new().await;
    scene.hooks(&json!({ "InstructionsLoaded": [{
        "matcher": "nested_traversal",
        "hooks": [scene.recording("nested")],
    }] }));
    write(&scene.env.project().join("AGENTS.md"), "Regras da raiz.");
    write(&scene.env.project().join("src/AGENTS.md"), "Regras do src.");
    write(&scene.env.project().join("src/main.rs"), "fn main() {}\n");
    write(&scene.env.project().join("src/lib.rs"), "pub fn f() {}\n");
    let read = |path: &str| json!({ "path": path });
    scene
        .server
        .reply(calls("toolu_1", "read_file", &read("src/main.rs")));
    scene
        .server
        .reply(calls("toolu_2", "read_file", &read("src/lib.rs")));
    scene.server.reply(said("msg_fim", "Pronto"));

    finish(scene.env.start("Leia").await).await;

    let entries = entries(&scene.log("nested"));
    let project = scene.project();
    assert_eq!(
        loaded(&entries),
        [file(
            &project.join("src/AGENTS.md"),
            "Project",
            "nested_traversal"
        )],
        "o arquivo aninhado não disparou uma vez, ou o da raiz passou pelo matcher"
    );
    assert_eq!(
        entries[0]["trigger_file_path"],
        project.join("src/main.rs").display().to_string()
    );
}
