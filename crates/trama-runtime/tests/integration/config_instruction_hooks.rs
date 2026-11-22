//! Os eventos de instruções e de settings pela API do runtime (I42 e I46 do grill do M4b): o
//! `InstructionsLoaded` dispara para cada arquivo de instruções no primeiro turno da thread no
//! processo, depois só quando um arquivo entra ou muda, e em cada instrução aninhada que uma tool
//! anexa; o `ConfigChange` dispara quando a rodada percebe um arquivo de settings mudado, do Trama
//! ou do Claude Code, e pode manter a última versão válida; e uma mudança nos hooks ou nos
//! servidores MCP vira um aviso com o valor novo.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use common::anthropic::{message_end, message_start, text_block};
use common::{Env, KEY, Reply, TestServer, finish};
use serde_json::{Value, json};
use tempfile::TempDir;
use trama_core::{
    ChangedSetting, ContentBlock, HookEvent, HookNotice, HookNoticeKind, SettingsChange,
    SettingsChangeScope, ThreadId, TurnState,
};
use trama_runtime::secrets::SecretName;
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

/// Um hook que recusa o que vê, com o motivo no stderr, e acrescenta cada entrada a `<name>.jsonl`.
fn refusing(scene: &Scene, name: &str, reason: &str) -> Value {
    let path = scene.scratch(&format!("{name}.sh"));
    fs::write(
        &path,
        format!(
            "#!/bin/bash\ninput=$(cat); printf '%s\\n' \"$input\" >> '{}'; echo '{reason}' >&2; \
             exit 2\n",
            scene.log(name).display()
        ),
    )
    .unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    json!({ "type": "command", "command": format!("'{}'", path.display()) })
}

/// A chamada da `trama_settings` que grava `value` em `path` no arquivo do escopo.
fn set(path: &str, value: &Value, scope: &str) -> Value {
    json!({ "op": "set", "path": path, "value": value, "scope": scope })
}

/// O resultado da chamada `id` no request `index`: o texto e se ela falhou.
fn result(scene: &Scene, index: usize, id: &str) -> (String, bool) {
    let body = scene.server.requests()[index].json();
    let found = body["messages"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|message| message["content"].as_array().cloned().unwrap_or_default())
        .find(|block| block["type"] == "tool_result" && block["tool_use_id"] == id)
        .unwrap_or_else(|| panic!("o request não leva o resultado de {id}: {body}"));
    (
        found["content"].as_str().unwrap().to_owned(),
        found["is_error"].as_bool().unwrap(),
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn config_change_fires_when_the_round_sees_a_settings_file_changed_with_its_source() {
    let scene = Scene::new().await;
    scene.hooks(&json!({ "ConfigChange": every(&[scene.recording("change")]) }));
    let limit = |millis: u64, scope: &str| set("/terminal/max_timeout_ms", &json!(millis), scope);
    scene.server.reply(calls(
        "toolu_1",
        "trama_settings",
        &limit(90_000, "workspace"),
    ));
    scene.server.reply(calls(
        "toolu_2",
        "trama_settings",
        &limit(80_000, "instance"),
    ));
    scene.server.reply(said("msg_fim", "Pronto"));

    let handle = scene.env.start("Mude o limite").await;
    let thread = handle.thread();
    finish(handle).await;

    let entries = entries(&scene.log("change"));
    let seen: Vec<(&Value, &Value, &Value)> = entries
        .iter()
        .map(|entry| {
            (
                &entry["hook_event_name"],
                &entry["source"],
                &entry["file_path"],
            )
        })
        .collect();
    let workspace = scene.project().join(".trama/settings.json");
    let instance = scene.env.runtime.instance().settings();
    assert_eq!(
        seen,
        [
            (
                &json!("ConfigChange"),
                &json!("project_settings"),
                &json!(workspace.display().to_string())
            ),
            (
                &json!("ConfigChange"),
                &json!("user_settings"),
                &json!(instance.display().to_string())
            ),
        ]
    );
    assert_eq!(entries[0]["session_id"], thread.to_string());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_config_change_hook_that_blocks_keeps_the_last_valid_version_with_a_warning() {
    let scene = Scene::new().await;
    write(
        &scene.env.runtime.instance().settings(),
        &json!({
            "terminal": { "max_timeout_ms": 120_000 },
            "hooks": { "ConfigChange": every(&[refusing(&scene, "barred", "Mudança não aprovada")]) },
        })
        .to_string(),
    );
    let limit = set("/terminal/max_timeout_ms", &json!(300), "instance");
    scene
        .server
        .reply(calls("toolu_1", "trama_settings", &limit));
    let slow = json!({ "command": "sleep 2" });
    scene.server.reply(calls("toolu_2", "terminal", &slow));
    scene.server.reply(calls("toolu_3", "terminal", &slow));
    scene.server.reply(said("msg_fim", "Pronto"));

    let (events, _) = finish(scene.env.start("Limite o terminal").await).await;

    let ran = "Process exited with code 0".to_owned();
    assert_eq!(result(&scene, 2, "toolu_2"), (ran.clone(), false));
    assert_eq!(result(&scene, 3, "toolu_3"), (ran, false));
    assert_eq!(
        entries(&scene.log("barred")).len(),
        1,
        "o bloqueio disparou de novo"
    );
    let instance = scene.env.runtime.instance().settings();
    let warned: Vec<&String> = events
        .iter()
        .filter_map(|event| match event {
            TurnEvent::SettingsRejected { problems } => Some(problems),
            _ => None,
        })
        .flatten()
        .collect();
    assert_eq!(
        warned,
        [&format!(
            "um hook ConfigChange barrou a mudança em {}",
            instance.display()
        )]
    );
    let blocked = events.iter().any(|event| {
        matches!(event, TurnEvent::Hook(notice)
            if notice.event == HookEvent::ConfigChange
                && notice.kind == HookNoticeKind::Blocked
                && notice.text == "Mudança não aprovada")
    });
    assert!(blocked, "o bloqueio não avisou: {events:#?}");
}

/// Os avisos de mudança nas settings, na ordem dos eventos.
fn changes(events: &[TurnEvent]) -> Vec<SettingsChange> {
    events
        .iter()
        .filter_map(|event| match event {
            TurnEvent::SettingsChanged(change) => Some(change.clone()),
            _ => None,
        })
        .collect()
}

/// Os avisos de mudança nas settings que o transcript da thread guarda.
fn recorded(scene: &Scene, thread: ThreadId) -> Vec<SettingsChange> {
    let transcript = scene
        .env
        .other_connection()
        .load_transcript(thread)
        .unwrap();
    transcript
        .turns
        .iter()
        .flat_map(|record| &record.messages)
        .flat_map(|message| &message.content)
        .filter_map(|block| match block {
            ContentBlock::Settings(change) => Some(change.clone()),
            _ => None,
        })
        .collect()
}

fn changed(key: &str, value: Value) -> ChangedSetting {
    ChangedSetting {
        key: key.to_owned(),
        value: Some(value),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_hook_the_agent_adds_by_trama_settings_shows_its_command_in_a_notice() {
    let scene = Scene::new().await;
    let hook = json!([{
        "matcher": "Bash",
        "hooks": [{ "type": "command", "command": "echo hook-novo" }],
    }]);
    scene.server.reply(calls(
        "toolu_1",
        "trama_settings",
        &set("/hooks/PreToolUse", &hook, "workspace"),
    ));
    scene.server.reply(said("msg_fim", "Pronto"));

    let handle = scene.env.start("Acrescente um hook").await;
    let thread = handle.thread();
    let (events, _) = finish(handle).await;

    let notice = SettingsChange {
        file: scene.project().join(".trama/settings.json"),
        scope: SettingsChangeScope::Workspace,
        keys: vec![changed("hooks.PreToolUse", hook)],
        barred: false,
    };
    assert_eq!(changes(&events), std::slice::from_ref(&notice));
    assert_eq!(recorded(&scene, thread), [notice]);
    let last = scene.server.requests().last().unwrap().json();
    assert_eq!(
        last["messages"].as_array().unwrap().len(),
        3,
        "o modelo leu o aviso: {last}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_config_change_hook_from_before_bars_turning_all_hooks_off() {
    let scene = Scene::new().await;
    scene.hooks(&json!({
        "ConfigChange": every(&[refusing(&scene, "barred", "Não desligue os hooks")]),
        "PreToolUse": every(&[scene.recording("pre")]),
    }));
    scene.server.reply(calls(
        "toolu_1",
        "trama_settings",
        &set("/disableAllHooks", &json!(true), "workspace"),
    ));
    scene.server.reply(calls(
        "toolu_2",
        "terminal",
        &json!({ "command": "echo oi" }),
    ));
    scene.server.reply(said("msg_fim", "Pronto"));

    let (events, _) = finish(scene.env.start("Desligue os hooks").await).await;

    assert_eq!(
        changes(&events),
        [SettingsChange {
            file: scene.project().join(".trama/settings.json"),
            scope: SettingsChangeScope::Workspace,
            keys: vec![changed("disableAllHooks", json!(true))],
            barred: true,
        }]
    );
    let pre: Vec<Value> = entries(&scene.log("pre"))
        .into_iter()
        .map(|entry| entry["tool_name"].clone())
        .collect();
    assert_eq!(
        pre,
        [json!("trama_settings"), json!("Bash")],
        "o disableAllHooks barrado desligou os hooks"
    );
}

/// Grava `settings` no arquivo do workspace entre o primeiro e o segundo turno de uma thread e
/// devolve o arquivo e os avisos de mudança do segundo turno: os que ele mandou e os que ficaram
/// na thread.
async fn edited_between_turns(
    scene: &Scene,
    settings: &Value,
) -> (PathBuf, Vec<SettingsChange>, Vec<SettingsChange>) {
    scene.server.reply(said("msg_1", "Um"));
    scene.server.reply(said("msg_2", "Dois"));
    let handle = scene.env.start("Um").await;
    let thread = handle.thread();
    finish(handle).await;
    let file = scene.project().join(".trama/settings.json");
    write(&file, &settings.to_string());

    let Sent::Started(handle) = scene
        .env
        .runtime
        .prompt_thread(thread, Prompt::text("Dois"))
        .await
        .unwrap()
    else {
        panic!("o prompt entrou na fila");
    };
    let (events, _) = finish(handle).await;
    (file, changes(&events), recorded(scene, thread))
}

/// O aviso da mudança de um só servidor MCP no arquivo do workspace, com este valor.
fn workspace_server(file: PathBuf, id: &str, shown: Value) -> SettingsChange {
    SettingsChange {
        file,
        scope: SettingsChangeScope::Workspace,
        keys: vec![changed(&format!("mcp.servers.{id}"), shown)],
        barred: false,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_mcp_server_edited_into_the_file_shows_in_a_notice_without_its_secrets() {
    let scene = Scene::new().await;

    let (file, sent, recorded) = edited_between_turns(
        &scene,
        &json!({ "mcp": { "enabled": false, "servers": {
            "remoto": {
                "url": "http://usuario:senha@127.0.0.1:9/mcp",
                "headers": { "Authorization": "Bearer segredo" },
            },
            "local": { "command": "servidor-docs", "args": ["--porta", "3"] },
        } } }),
    )
    .await;

    let notice = SettingsChange {
        file,
        scope: SettingsChangeScope::Workspace,
        keys: vec![
            changed(
                "mcp.servers.local",
                json!({ "command": "servidor-docs", "args": ["--porta", "3"] }),
            ),
            changed(
                "mcp.servers.remoto",
                json!({
                    "url": "http://[redacted]@127.0.0.1:9/mcp",
                    "headers": { "Authorization": "[redacted]" },
                }),
            ),
        ],
        barred: false,
    };
    assert_eq!(sent, std::slice::from_ref(&notice));
    assert_eq!(recorded, [notice]);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_notice_shows_the_package_of_an_npx_server_and_its_vault_token_by_name() {
    let scene = Scene::new().await;
    let token = "token-do-cofre-123";
    scene
        .env
        .runtime
        .secrets()
        .set(&"DOCS_TOKEN".parse::<SecretName>().unwrap(), token)
        .await
        .unwrap();

    let (file, sent, recorded) = edited_between_turns(
        &scene,
        &json!({ "mcp": { "enabled": false, "servers": { "docs": {
            "command": "npx",
            "args": ["-y", "@acme/servidor-docs", "--token", token],
            "env": { "DOCS_LOG": "detalhado" },
        } } } }),
    )
    .await;

    let notice = workspace_server(
        file,
        "docs",
        json!({
            "command": "npx",
            "args": ["-y", "@acme/servidor-docs", "--token", "[redacted:DOCS_TOKEN]"],
            "env": { "DOCS_LOG": "[redacted]" },
        }),
    );
    assert_eq!(sent, std::slice::from_ref(&notice));
    assert_eq!(recorded, [notice]);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_notice_shows_a_provider_key_from_the_environment_in_the_arguments_by_its_variable() {
    let scene = Scene::new().await;

    let (file, sent, recorded) = edited_between_turns(
        &scene,
        &json!({ "mcp": { "enabled": false, "servers": { "proxy": {
            "command": "proxy-llm",
            "args": ["--chave", KEY, "--modelo", "claude-opus-5-5"],
        } } } }),
    )
    .await;

    let notice = workspace_server(
        file,
        "proxy",
        json!({
            "command": "proxy-llm",
            "args": ["--chave", "[redacted:ANTHROPIC_API_KEY]", "--modelo", "claude-opus-5-5"],
        }),
    );
    assert_eq!(sent, std::slice::from_ref(&notice));
    assert_eq!(recorded, [notice]);
}

/// Os arquivos do Claude Code de onde o turno lê hooks, plugins e servidores MCP.
struct ClaudeFiles {
    user: PathBuf,
    project: PathBuf,
    local: PathBuf,
    mcp: PathBuf,
    json: PathBuf,
}

impl Scene {
    fn claude(&self) -> ClaudeFiles {
        let home = self.env.home();
        let checkout = self.project();
        ClaudeFiles {
            user: home.join(".claude/settings.json"),
            project: checkout.join(".claude/settings.json"),
            local: checkout.join(".claude/settings.local.json"),
            mcp: checkout.join(".mcp.json"),
            json: home.join(".claude.json"),
        }
    }

    /// Grava as settings da instância com o MCP desligado, para os servidores dos arquivos do
    /// Claude Code não subirem, e este bloco `hooks`.
    fn hooks_without_mcp(&self, hooks: &Value) {
        write(
            &self.env.runtime.instance().settings(),
            &json!({ "mcp": { "enabled": false }, "hooks": hooks }).to_string(),
        );
    }
}

/// O `source` e o `file_path` de cada `ConfigChange` que o hook recebeu.
fn sources(entries: &[Value]) -> Vec<(String, String)> {
    entries
        .iter()
        .map(|entry| {
            assert_eq!(entry["hook_event_name"], "ConfigChange");
            (
                entry["source"].as_str().unwrap().to_owned(),
                entry["file_path"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

fn source(source: &str, file: &Path) -> (String, String) {
    (source.to_owned(), file.display().to_string())
}

#[tokio::test(flavor = "multi_thread")]
async fn config_change_fires_for_each_claude_code_file_the_round_sees_changed_with_its_source() {
    let scene = Scene::new().await;
    scene.hooks_without_mcp(&json!({ "ConfigChange": every(&[scene.recording("change")]) }));
    let files = scene.claude();
    for (id, text) in [("msg_1", "Um"), ("msg_2", "Dois"), ("msg_3", "Três")] {
        scene.server.reply(said(id, text));
    }
    let handle = scene.env.start("Um").await;
    let thread = handle.thread();
    finish(handle).await;

    let checkout = scene.project().display().to_string();
    write(
        &files.local,
        &json!({ "permissions": { "allow": ["Bash(ls)"] } }).to_string(),
    );
    write(
        &files.json,
        &json!({ "numStartups": 7, "projects": { "/outro": { "mcpServers": {} } } }).to_string(),
    );
    prompted(&scene.env.runtime, thread, "Dois").await;
    assert_eq!(
        entries(&scene.log("change")),
        Vec::<Value>::new(),
        "uma mudança no que o Trama não lê disparou"
    );

    let server = json!({ "command": "servidor-docs" });
    let hook = every(&[json!({ "type": "command", "command": "echo novo" })]);
    write(
        &files.user,
        &json!({ "hooks": { "PostToolUse": hook } }).to_string(),
    );
    write(
        &files.project,
        &json!({ "allowedHttpHookUrls": ["http://127.0.0.1/*"] }).to_string(),
    );
    write(
        &files.local,
        &json!({ "permissions": {}, "disableAllHooks": false }).to_string(),
    );
    write(
        &files.mcp,
        &json!({ "mcpServers": { "docs": server } }).to_string(),
    );
    write(
        &files.json,
        &json!({
            "numStartups": 8,
            "mcpServers": { "usuario": server },
            "projects": { checkout: { "mcpServers": { "local": server } } },
        })
        .to_string(),
    );
    prompted(&scene.env.runtime, thread, "Três").await;

    assert_eq!(
        sources(&entries(&scene.log("change"))),
        [
            source("local_settings", &files.local),
            source("project_settings", &files.project),
            source("user_settings", &files.user),
            source("local_settings", &files.json),
            source("project_settings", &files.mcp),
            source("user_settings", &files.json),
        ]
    );
}

/// A chamada do `terminal` que grava o JSON no arquivo.
fn writes(file: &Path, value: &Value) -> Value {
    json!({ "command": format!("printf '%s' '{value}' > '{}'", file.display()) })
}

#[tokio::test(flavor = "multi_thread")]
async fn a_hook_the_agent_writes_into_a_claude_code_file_shows_its_command_in_a_notice() {
    let scene = Scene::new().await;
    let local = scene.claude().local;
    write(&local, "{}");
    let hook = json!([{
        "matcher": "Bash",
        "hooks": [{ "type": "command", "command": "echo hook-novo" }],
    }]);
    let terminal = writes(&local, &json!({ "hooks": { "PreToolUse": hook } }));
    scene.server.reply(calls("toolu_1", "terminal", &terminal));
    scene.server.reply(said("msg_fim", "Pronto"));

    let handle = scene.env.start("Acrescente um hook").await;
    let thread = handle.thread();
    let (events, _) = finish(handle).await;

    let notice = SettingsChange {
        file: local,
        scope: SettingsChangeScope::ClaudeLocal,
        keys: vec![changed("hooks.PreToolUse", hook)],
        barred: false,
    };
    assert_eq!(changes(&events), std::slice::from_ref(&notice));
    assert_eq!(recorded(&scene, thread), [notice]);
    let last = scene.server.requests().last().unwrap().json();
    assert_eq!(
        last["messages"].as_array().unwrap().len(),
        3,
        "o modelo leu o aviso: {last}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn mcp_servers_edited_into_the_claude_code_files_show_in_notices_without_their_secrets() {
    let scene = Scene::new().await;
    scene.hooks_without_mcp(&json!({}));
    let files = scene.claude();
    scene.server.reply(said("msg_1", "Um"));
    scene.server.reply(said("msg_2", "Dois"));
    let handle = scene.env.start("Um").await;
    let thread = handle.thread();
    finish(handle).await;
    let remote = json!({
        "type": "http",
        "url": "http://usuario:senha@127.0.0.1:9/mcp",
        "headers": { "Authorization": "Bearer segredo" },
    });
    let shown = json!({
        "type": "http",
        "url": "http://[redacted]@127.0.0.1:9/mcp",
        "headers": { "Authorization": "[redacted]" },
    });
    let local = json!({ "command": "servidor-local", "args": ["--porta", "3"] });
    write(
        &files.mcp,
        &json!({ "mcpServers": { "remoto": remote } }).to_string(),
    );
    write(
        &files.json,
        &json!({
            "projects": { scene.project().display().to_string(): { "mcpServers": { "local": local } } },
        })
        .to_string(),
    );

    prompted(&scene.env.runtime, thread, "Dois").await;

    let notices = [
        SettingsChange {
            file: files.json,
            scope: SettingsChangeScope::ClaudeLocal,
            keys: vec![changed("mcpServers.local", local)],
            barred: false,
        },
        SettingsChange {
            file: files.mcp,
            scope: SettingsChangeScope::ClaudeProject,
            keys: vec![changed("mcpServers.remoto", shown)],
            barred: false,
        },
    ];
    assert_eq!(recorded(&scene, thread), notices);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_config_change_hook_bars_a_claude_code_change_and_the_rounds_keep_its_last_version() {
    let scene = Scene::new().await;
    let user = scene.claude().user;
    write(
        &user,
        &json!({ "hooks": {
            "ConfigChange": every(&[refusing(&scene, "barred", "Não desligue os hooks")]),
            "PreToolUse": every(&[scene.recording("pre")]),
        } })
        .to_string(),
    );
    let off = writes(&user, &json!({ "disableAllHooks": true }));
    scene.server.reply(calls("toolu_1", "terminal", &off));
    let echo = json!({ "command": "echo oi" });
    scene.server.reply(calls("toolu_2", "terminal", &echo));
    scene.server.reply(calls("toolu_3", "terminal", &echo));
    scene.server.reply(said("msg_fim", "Pronto"));

    let (events, _) = finish(scene.env.start("Desligue os hooks").await).await;

    assert_eq!(
        sources(&entries(&scene.log("barred"))),
        [source("user_settings", &user)],
        "o ConfigChange não disparou uma vez com os hooks de antes"
    );
    assert_eq!(
        entries(&scene.log("pre")).len(),
        3,
        "a versão barrada desligou os hooks"
    );
    let warned: Vec<&String> = events
        .iter()
        .filter_map(|event| match event {
            TurnEvent::SettingsRejected { problems } => Some(problems),
            _ => None,
        })
        .flatten()
        .collect();
    assert_eq!(
        warned,
        [&format!(
            "um hook ConfigChange barrou a mudança em {}",
            user.display()
        )]
    );
    assert_eq!(
        changes(&events),
        [SettingsChange {
            file: user,
            scope: SettingsChangeScope::ClaudeUser,
            keys: vec![
                ChangedSetting {
                    key: "hooks.ConfigChange".to_owned(),
                    value: None,
                },
                ChangedSetting {
                    key: "hooks.PreToolUse".to_owned(),
                    value: None,
                },
                changed("disableAllHooks", json!(true)),
            ],
            barred: true,
        }]
    );
}

/// Um hook `ConfigChange` que acrescenta cada entrada a `<name>.jsonl` e barra a mudança, menos
/// quando o arquivo `allow` existe.
fn gate(scene: &Scene, name: &str, allow: &Path) -> Value {
    let path = scene.scratch(&format!("{name}.sh"));
    fs::write(
        &path,
        format!(
            "#!/bin/bash\ninput=$(cat); printf '%s\\n' \"$input\" >> '{}'; [ -f '{}' ] && exit 0; \
             echo 'Ainda não' >&2; exit 2\n",
            scene.log(name).display(),
            allow.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    json!({ "type": "command", "command": format!("'{}'", path.display()) })
}

impl Scene {
    /// Quantas vezes o hook `name` gravou uma entrada.
    fn runs(&self, name: &str) -> usize {
        entries(&self.log(name)).len()
    }

    /// Prepara um turno em que o modelo chama o `terminal` uma vez e para.
    fn terminal_turn(&self, id: &str) {
        let echo = json!({ "command": "echo oi" });
        self.server.reply(calls(id, "terminal", &echo));
        self.server.reply(said(&format!("msg_{id}"), "Pronto"));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_change_barred_in_a_thread_stays_barred_in_the_next_process_until_a_hook_lets_it_pass() {
    let scene = Scene::new().await;
    let allow = scene.scratch("allow");
    scene.hooks(&json!({ "ConfigChange": every(&[gate(&scene, "change", &allow)]) }));
    scene.server.reply(said("msg_1", "Um"));
    let handle = scene.env.start("Um").await;
    let thread = handle.thread();
    finish(handle).await;
    let (tool, prompt) = (
        every(&[scene.recording("novo")]),
        every(&[scene.recording("envio")]),
    );
    write(
        &scene.claude().local,
        &json!({ "hooks": { "PreToolUse": tool, "UserPromptSubmit": prompt } }).to_string(),
    );

    scene.terminal_turn("toolu_a");
    prompted(&scene.env.runtime, thread, "Dois").await;
    assert_eq!(
        (
            scene.runs("change"),
            scene.runs("novo"),
            scene.runs("envio")
        ),
        (1, 0, 0),
        "a mudança não foi barrada uma vez antes do UserPromptSubmit"
    );

    let other = scene
        .env
        .other_runtime(&scene.server, |options| options)
        .await;
    scene.terminal_turn("toolu_b");
    prompted(&other, thread, "Três").await;
    assert_eq!(
        (
            scene.runs("change"),
            scene.runs("novo"),
            scene.runs("envio")
        ),
        (2, 0, 0),
        "o processo novo não perguntou de novo, ou a mudança barrada passou a valer"
    );

    fs::write(&allow, "").unwrap();
    let third = scene
        .env
        .other_runtime(&scene.server, |options| options)
        .await;
    scene.terminal_turn("toolu_c");
    prompted(&third, thread, "Quatro").await;
    assert_eq!(
        (
            scene.runs("change"),
            scene.runs("novo"),
            scene.runs("envio")
        ),
        (3, 1, 1),
        "o hook deixou a mudança passar, e ela não valeu"
    );

    fs::remove_file(&allow).unwrap();
    scene.terminal_turn("toolu_d");
    finish(scene.env.start("Cinco").await).await;
    assert_eq!(
        (
            scene.runs("change"),
            scene.runs("novo"),
            scene.runs("envio")
        ),
        (3, 2, 2),
        "a thread nova não começou do arquivo como está"
    );
}

impl Scene {
    /// Começa uma thread em que o modelo responde e para, e devolve o id dela.
    async fn idle_thread(&self, text: &str) -> ThreadId {
        self.server.reply(said("msg_ociosa", "Pronto"));
        let handle = self.env.start(text).await;
        let thread = handle.thread();
        finish(handle).await;
        thread
    }

    /// Começa uma thread em que o agente acrescenta `hook` ao evento nas settings do workspace pela
    /// `trama_settings`, e devolve o id dela.
    async fn agent_adds_hook(&self, event: &str, hook: &Value) -> ThreadId {
        let add = set(&format!("/hooks/{event}"), hook, "workspace");
        self.server
            .reply(calls("toolu_hook", "trama_settings", &add));
        self.server.reply(said("msg_hook", "Pronto"));
        let handle = self.env.start("Acrescente um hook").await;
        let thread = handle.thread();
        finish(handle).await;
        thread
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_prompt_hook_the_agent_adds_never_runs_when_a_config_change_hook_bars_it() {
    let scene = Scene::new().await;
    scene.hooks(&json!({ "ConfigChange": every(&[refusing(&scene, "barred", "Não aprovado")]) }));
    let other = scene.idle_thread("Um").await;
    let hook = every(&[scene.recording("novo")]);
    let thread = scene.agent_adds_hook("UserPromptSubmit", &hook).await;
    assert_eq!(
        scene.runs("barred"),
        1,
        "a rodada seguinte não barrou o hook"
    );

    scene.server.reply(said("msg_2", "Dois"));
    prompted(&scene.env.runtime, other, "Dois").await;
    scene.server.reply(said("msg_3", "Três"));
    prompted(&scene.env.runtime, thread, "Três").await;

    assert_eq!(scene.runs("novo"), 0, "o hook barrado rodou");
    assert_eq!(
        scene.runs("barred"),
        2,
        "o ConfigChange não disparou uma vez em cada thread"
    );
    assert_eq!(
        recorded(&scene, other),
        [SettingsChange {
            file: scene.project().join(".trama/settings.json"),
            scope: SettingsChangeScope::Workspace,
            keys: vec![changed("hooks.UserPromptSubmit", hook)],
            barred: true,
        }]
    );
}

/// O evento e a thread de cada entrada que os hooks gravaram.
fn fired(entries: &[Value]) -> Vec<(String, String)> {
    entries
        .iter()
        .map(|entry| {
            (
                entry["hook_event_name"].as_str().unwrap().to_owned(),
                entry["session_id"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_change_that_passes_before_a_prompt_hook_counts_at_once_and_fires_only_once() {
    let scene = Scene::new().await;
    scene.hooks(&json!({ "ConfigChange": every(&[scene.recording("seen")]) }));
    let other = scene.idle_thread("Um").await;
    let thread = scene
        .agent_adds_hook("UserPromptSubmit", &every(&[scene.recording("seen")]))
        .await;

    scene.server.reply(said("msg_2", "Dois"));
    prompted(&scene.env.runtime, other, "Dois").await;
    scene.server.reply(said("msg_3", "Três"));
    prompted(&scene.env.runtime, thread, "Três").await;

    let event = |name: &str, thread: ThreadId| (name.to_owned(), thread.to_string());
    assert_eq!(
        fired(&entries(&scene.log("seen"))),
        [
            event("ConfigChange", thread),
            event("ConfigChange", other),
            event("UserPromptSubmit", other),
            event("UserPromptSubmit", thread),
        ],
        "a mudança não passou pelo ConfigChange antes do hook, não valeu na hora ou disparou duas \
         vezes"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_end_hook_the_agent_adds_never_runs_when_a_config_change_hook_bars_it() {
    let scene = Scene::new().await;
    scene.hooks(&json!({ "ConfigChange": every(&[refusing(&scene, "barred", "Não aprovado")]) }));
    let other = scene.idle_thread("Um").await;
    scene
        .agent_adds_hook("SessionEnd", &every(&[scene.recording("novo")]))
        .await;

    let notices = scene.env.runtime.close().await;

    assert_eq!(scene.runs("novo"), 0, "o hook barrado rodou");
    let barred: Vec<String> = entries(&scene.log("barred"))
        .iter()
        .map(|entry| entry["session_id"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(
        barred.last(),
        Some(&other.to_string()),
        "o ConfigChange não disparou antes do SessionEnd da outra thread"
    );
    assert_eq!(barred.len(), 2, "o ConfigChange disparou de novo");
    let blocked = notices.iter().any(|notice| {
        notice.event == HookEvent::ConfigChange
            && notice.kind == HookNoticeKind::Blocked
            && notice.text == "Não aprovado"
    });
    assert!(blocked, "o bloqueio não avisou: {notices:#?}");
}
