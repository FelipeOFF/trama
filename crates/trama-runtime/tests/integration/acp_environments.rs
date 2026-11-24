//! Os ambientes nos turnos dos agentes ACP (R14, J28, J31, J37): o servidor MCP `trama-env` no
//! `session/new` e no `session/resume` de um workspace com ambientes, as tools dele com o
//! `environment`, a redação nas duas camadas, os hooks na instância, o prompt do turno com o
//! bloco de ambientes e o `ssh_config` do turno para quem não fala o MCP stdio.
//!
//! O agente é o falso do `trama-acp`, como o Claude Agent ou como um agente declarado do ACP v1; o
//! `trama-env` é o `trama-runtime-env-server`, que o agente sobe pelo stdio com os argumentos que o
//! runtime manda; o `ssh` falso está no `PATH`, e o `trama-remote` roda como processo local numa
//! pasta home "remota".

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;

use std::collections::HashMap;
use std::ffi::OsString;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use common::agent::{FakeAgent, Script, environment_server, model_option};
use common::fakes::{self, Fakes, HOST_KEY};
use common::{Env, KEY, TestServer, finish};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use trama_core::{CheckoutId, ThreadId, TurnState};
use trama_runtime::environments::{EnvironmentName, EnvironmentSecret, HostKey};
use trama_runtime::secrets::SecretName;
use trama_runtime::{KEY_FILE_VAR, KeyFile, ModelSpec, Prompt, Runtime, TurnHandle};

/// O começo do bloco de ambientes do turno.
const BLOCK: &str = "<execution-environment>";

/// A chave própria do `vps`, que a mestra carrega por um `ssh-agent` temporário.
const PRIVATE_KEY: &str =
    "-----BEGIN OPENSSH PRIVATE KEY-----\nchave-do-vps-acp\n-----END OPENSSH PRIVATE KEY-----\n";

/// Um valor do `.env` do checkout remoto, que a redação remota esconde.
const REMOTE_VALUE: &str = "valor-remoto-secreto-123";

/// Um valor do cofre local que o checkout remoto tem cru, que a redação local esconde na chegada.
const VAULT_VALUE: &str = "valor-do-cofre-local-0123456789";

/// Um valor de `environments.vps.env`, que nunca vai ao prompt nem ao `ssh_config`.
const ENV_VALUE: &str = "valor-do-env-do-vps-456";

fn name(text: &str) -> EnvironmentName {
    text.parse().unwrap()
}

fn claude(text: &str) -> Prompt {
    Prompt::text(text).with_model(ModelSpec::new("claude-agent", "default"))
}

fn agy(text: &str) -> Prompt {
    Prompt::text(text).with_model(ModelSpec::new("agy", "default"))
}

/// O `initialize` de um Claude Agent que anuncia o MCP stdio.
fn stdio_handshake() -> Script {
    Script::handshake_with(json!({"session": {"mcp": {"stdio": {}}}}))
}

/// Um hook `command` que grava o stdin e o cwd num arquivo novo em `dir`, um por disparo.
fn recording(dir: &Path) -> Value {
    json!({ "type": "command", "command": format!(
        "{{ cat; printf '\\n'; pwd; }} > '{}'/$$.txt", dir.display()
    ) })
}

/// O que cada disparo do hook de `dir` recebeu, com o cwd dele.
fn hooked(dir: &Path) -> Vec<(Value, PathBuf)> {
    fs::read_dir(dir)
        .unwrap()
        .filter_map(|entry| {
            let text = fs::read_to_string(entry.unwrap().path()).unwrap();
            let (input, cwd) = text.trim_end().rsplit_once('\n')?;
            Some((serde_json::from_str(input).ok()?, PathBuf::from(cwd)))
        })
        .collect()
}

/// O texto de cada `session/prompt` que o agente recebeu, em ordem.
fn prompts(fake: &FakeAgent) -> Vec<String> {
    fake.params("session/prompt")
        .iter()
        .map(|params| {
            params["prompt"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|block| block["text"].as_str())
                .collect::<Vec<_>>()
                .join("\n")
        })
        .collect()
}

/// Os métodos que o agente recebeu, em ordem, sem as respostas.
fn methods(fake: &FakeAgent) -> Vec<String> {
    fake.received()
        .iter()
        .filter_map(|message| message["method"].as_str().map(str::to_owned))
        .collect()
}

/// O resultado de uma chamada do `trama-env` que o agente gravou: o texto e se é erro.
fn called(record: &Path) -> (String, bool) {
    let recorded: Value = serde_json::from_slice(&fs::read(record).unwrap()).unwrap();
    let result = &recorded["result"]["result"];
    (
        result["content"][0]["text"].as_str().unwrap().to_owned(),
        result["isError"].as_bool().unwrap(),
    )
}

/// Um runtime com o agente falso como Claude Agent, o `trama-env` dos testes, os `ssh` falsos no
/// `PATH`, a chave das credenciais num arquivo que o `trama-env` também lê, e o workspace aberto.
struct Scene {
    env: Env,
    fakes: Fakes,
    fake: FakeAgent,
    checkout: CheckoutId,
    dir: TempDir,
    _server: TestServer,
}

impl Scene {
    /// O workspace com os ambientes `vps` e `outra`, ou sem nenhum, e com `extra` nas settings da
    /// instância.
    async fn new(launches: Vec<Script>, environments: bool, extra: Value) -> Self {
        Self::declaring(launches, environments, extra, None).await
    }

    /// Como [`Scene::new`], com o agente `agy` declarado no agente falso, quando `declared`.
    async fn declaring(
        launches: Vec<Script>,
        environments: bool,
        extra: Value,
        declared: Option<()>,
    ) -> Self {
        let server = TestServer::start().await;
        let dir = tempfile::tempdir().unwrap();
        let fakes = Fakes::install(&dir.path().join("fakes"));
        let fake = FakeAgent::new(launches);
        fs::create_dir_all(dir.path().join("agent-home")).unwrap();
        let key_file = dir.path().join("chave");
        let lookup = {
            let base_url = server.base_url();
            let executable = fake.executable().display().to_string();
            let path = fakes.path().into_string().unwrap();
            let key_file = key_file.display().to_string();
            move |variable: &str| match variable {
                "ANTHROPIC_API_KEY" => Some(KEY.to_owned()),
                "ANTHROPIC_BASE_URL" => Some(base_url.clone()),
                "TRAMA_CLAUDE_ACP_EXECUTABLE" => Some(executable.clone()),
                "PATH" => Some(path.clone()),
                KEY_FILE_VAR => Some(key_file.clone()),
                _ => None,
            }
        };
        let mut agent_environment = vec![
            ("PATH", OsString::from("/usr/bin:/bin")),
            ("HOME", dir.path().join("agent-home").into_os_string()),
        ];
        // O `trama-env` roda no processo que o agente sobe: a cobertura dele também conta.
        if let Some(profile) = std::env::var_os("LLVM_PROFILE_FILE") {
            agent_environment.push(("LLVM_PROFILE_FILE", profile));
        }
        let agent = fake.executable().display().to_string();
        let env = Env::with(&server, move |options| {
            let options = options
                .with_env(lookup)
                .with_key_source(KeyFile::new(key_file))
                .with_remote_binaries(fakes::remote_binaries())
                .with_environment_server(environment_server())
                .with_agent_environment(agent_environment);
            match declared {
                Some(()) => options.with_setting("agents.agy", json!({"command": agent})),
                None => options,
            }
        })
        .await;
        let opened = env.runtime.open_workspace(env.project()).await.unwrap();
        let scene = Self {
            env,
            fakes,
            fake,
            checkout: opened.opened.checkout.id,
            dir,
            _server: server,
        };
        fs::create_dir_all(scene.remote()).unwrap();
        fs::write(
            scene.remote().join(".env"),
            format!("API_KEY={REMOTE_VALUE}\n"),
        )
        .unwrap();
        fs::write(
            scene.remote().join("segredo.txt"),
            format!("token={VAULT_VALUE}\n"),
        )
        .unwrap();
        scene.write_settings(environments, &extra);
        if environments {
            scene.accept().await;
        }
        scene
    }

    /// Grava as settings da instância, com os ambientes ou sem eles.
    fn write_settings(&self, environments: bool, extra: &Value) {
        let mut settings = if environments {
            json!({ "environments": {
                "vps": {
                    "kind": "ssh",
                    "destination": "ana@vps",
                    "env": { "DEPLOY_TOKEN": ENV_VALUE },
                },
                "outra": { "kind": "ssh", "destination": "ana@outra" },
                "app": { "kind": "docker", "container": "app-1" },
            } })
        } else {
            json!({})
        };
        settings
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        fs::write(self.env.runtime.instance().settings(), settings.to_string()).unwrap();
    }

    /// Aceita a chave de cada ambiente SSH, grava o caminho do checkout remoto, guarda a chave
    /// própria do `vps` e o segredo do cofre.
    async fn accept(&self) {
        let runtime = &self.env.runtime;
        let key = HostKey::from_line(&format!("x {HOST_KEY}")).unwrap();
        for environment in ["vps", "outra", "app"] {
            if environment != "app" {
                runtime
                    .accept_host_key(self.env.project(), &name(environment), &key)
                    .await
                    .unwrap();
            }
            runtime
                .set_environment_path(
                    self.env.project(),
                    &name(environment),
                    &self.remote().display().to_string(),
                )
                .await
                .unwrap();
        }
        self.fakes.expect_private_key(PRIVATE_KEY);
        runtime
            .store_environment_credential(
                self.env.project(),
                &name("vps"),
                EnvironmentSecret::PrivateKey {
                    key: PRIVATE_KEY.to_owned(),
                },
            )
            .await
            .unwrap();
        runtime
            .secrets()
            .set(&"API_TOKEN".parse::<SecretName>().unwrap(), VAULT_VALUE)
            .await
            .unwrap();
    }

    /// O checkout remoto do workspace, no home do lado de lá.
    fn remote(&self) -> PathBuf {
        self.fakes.remote_home().join("app")
    }

    /// Onde o agente grava o resultado da chamada `n`.
    fn record(&self, n: usize) -> PathBuf {
        self.dir.path().join(format!("chamada-{n}.json"))
    }

    async fn start(&self, prompt: Prompt) -> TurnHandle {
        self.env
            .runtime
            .start_thread(self.checkout, prompt)
            .await
            .unwrap()
    }

    async fn again(&self, thread: ThreadId, prompt: Prompt) -> TurnHandle {
        self.env
            .runtime
            .prompt_thread(thread, prompt)
            .await
            .unwrap()
            .started()
            .unwrap()
    }

    /// Roda o turno até o fim e confere que ele terminou bem.
    async fn completed(&self, handle: TurnHandle) -> ThreadId {
        let (_, outcome) = finish(handle).await;
        assert!(
            matches!(outcome.turn.state, TurnState::Completed { .. }),
            "{:?}",
            outcome.turn.state
        );
        outcome.turn.thread_id
    }

    fn transcript(&self, thread: ThreadId) -> String {
        format!(
            "{:?}",
            self.env.other_connection().load_transcript(thread).unwrap()
        )
    }

    /// O `trama-env` que a sessão `n` recebeu.
    fn sent_server(&self, method: &str, n: usize) -> Option<Value> {
        self.fake.params(method)[n]["mcpServers"]
            .as_array()?
            .iter()
            .find(|server| server["name"] == "trama-env")
            .cloned()
    }

    /// Os pedidos que as sessões com o `trama-remote` receberam, deste método.
    fn remote_calls(&self, method: &str) -> usize {
        self.fakes.received(method)
    }
}

/// O turno do Claude Agent que chama a tool `tool` do `trama-env` com `arguments` e grava o
/// resultado em `record`.
fn calling(script: Script, tool: &str, arguments: Value, record: &Path) -> Script {
    finishing(script.accept_prompt(), tool, arguments, record)
}

/// Como [`calling`], no turno que o roteiro já aceitou.
fn finishing(script: Script, tool: &str, arguments: Value, record: &Path) -> Script {
    script
        .call_mcp_tool("trama-env", tool, arguments, record, true, Some("sess-1"))
        .chunk("sess-1", "msg-1", "Feito")
        .idle("sess-1", "end_turn")
}

#[tokio::test(flavor = "multi_thread")]
async fn a_workspace_with_environments_sends_trama_env_in_the_new_session_and_one_without_does_not()
{
    let with = Scene::new(
        vec![
            stdio_handshake()
                .new_session("sess-1", &[model_option("default")])
                .accept_prompt()
                .idle("sess-1", "end_turn"),
        ],
        true,
        json!({}),
    )
    .await;
    let thread = with.completed(with.start(claude("Oi")).await).await;

    let server = with.sent_server("session/new", 0).unwrap();
    assert_eq!(server["type"], "stdio");
    let command = PathBuf::from(server["command"].as_str().unwrap());
    assert!(command.is_absolute(), "{command:?}");
    assert_eq!(command, environment_server());
    assert_eq!(server["args"], json!(["env-mcp", thread.to_string()]));
    let env = server["env"].as_array().unwrap();
    assert!(
        env.iter().any(|variable| variable["name"] == "TRAMA_HOME"
            && variable["value"] == json!(with.env.instance())),
        "{env:?}"
    );

    let without = Scene::new(
        vec![
            stdio_handshake()
                .new_session("sess-1", &[model_option("default")])
                .accept_prompt()
                .idle("sess-1", "end_turn"),
        ],
        false,
        json!({}),
    )
    .await;
    without.completed(without.start(claude("Oi")).await).await;
    assert!(without.sent_server("session/new", 0).is_none());
}

/// O hook amplo do Trama rodou uma vez no `trama-env` para o `terminal`, na instância, com o
/// ambiente na entrada e a saída redigida, e uma vez no agente, pela camada de flag.
fn hooks_ran_once_in_trama(dir: &Path, project: &Path) {
    let fired = hooked(dir);
    let trama: Vec<&(Value, PathBuf)> = fired
        .iter()
        .filter(|(input, _)| {
            input["hook_event_name"] == "PreToolUse" && input["tool_name"] == "Bash"
        })
        .collect();
    assert_eq!(trama.len(), 1, "{fired:?}");
    assert_eq!(trama[0].0["trama_environment"], "vps");
    assert_eq!(
        trama[0].1.canonicalize().unwrap(),
        project.canonicalize().unwrap()
    );
    let flag = fired
        .iter()
        .filter(|(input, _)| input["tool_name"] == "mcp__trama-env__terminal")
        .count();
    assert_eq!(flag, 1, "{fired:?}");
    let after = fired
        .iter()
        .find(|(input, _)| {
            input["hook_event_name"] == "PostToolUse" && input["tool_name"] == "Bash"
        })
        .unwrap();
    let response = after.0["tool_response"].as_str().unwrap();
    assert!(response.contains("[redacted:API_TOKEN]"), "{response}");
    assert!(!after.0.to_string().contains(VAULT_VALUE));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_trama_env_call_runs_in_the_cited_environment_redacted_twice_with_the_hooks_once() {
    let dir = tempfile::tempdir().unwrap();
    let hook = recording(dir.path());
    let hooks = json!({ "hooks": {
        "PreToolUse": [{ "matcher": "*", "hooks": [hook.clone()] }],
        "PostToolUse": [{ "matcher": "*", "hooks": [hook] }],
    } });
    let records = tempfile::tempdir().unwrap();
    let first = records.path().join("1.json");
    let second = records.path().join("2.json");
    let script = stdio_handshake()
        .new_session("sess-1", &[model_option("default")])
        .accept_prompt()
        .call_mcp_tool(
            "trama-env",
            "terminal",
            json!({"command": "cat .env segredo.txt"}),
            &first,
            true,
            Some("sess-1"),
        );
    let script = finishing(
        script,
        "read_file",
        json!({"path": "segredo.txt", "environment": "@vps"}),
        &second,
    );
    let scene = Scene::new(vec![script], true, hooks).await;

    let thread = scene
        .completed(scene.start(claude("Deploya em @vps")).await)
        .await;

    let (text, error) = called(&first);
    assert!(!error, "{text}");
    assert!(text.contains("API_KEY=[redacted:API_KEY]"), "{text}");
    assert!(text.contains("token=[redacted:API_TOKEN]"), "{text}");
    assert!(!text.contains(REMOTE_VALUE) && !text.contains(VAULT_VALUE));
    let kept = scene.transcript(thread);
    assert!(kept.contains("[redacted:API_TOKEN]"), "{kept}");
    assert!(
        !kept.contains(REMOTE_VALUE) && !kept.contains(VAULT_VALUE),
        "{kept}"
    );
    let recorded: Value = serde_json::from_slice(&fs::read(&first).unwrap()).unwrap();
    let tools: Vec<&str> = recorded["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| {
            assert!(
                tool["inputSchema"]["properties"]["environment"].is_object(),
                "{tool}"
            );
            tool["name"].as_str().unwrap()
        })
        .collect();
    assert_eq!(
        tools,
        [
            "read_file",
            "list_directory",
            "grep",
            "edit_file",
            "terminal"
        ]
    );
    assert!(scene.remote_calls("terminal/run") >= 1);
    assert_eq!(scene.fakes.calls("ssh-add").len(), 1);
    assert!(
        scene
            .fakes
            .calls("ssh")
            .iter()
            .all(|call| call.var("SSH_ASKPASS").is_none())
    );

    hooks_ran_once_in_trama(dir.path(), &scene.env.project());
    let (read, error) = called(&second);
    assert!(!error, "{read}");
    assert!(read.contains("[redacted:API_TOKEN]"), "{read}");
    let prompt = &prompts(&scene.fake)[0];
    assert!(prompt.contains("Deploya em"), "{prompt}");
    assert!(prompt.contains("This turn cites `@vps`"), "{prompt}");
    assert!(prompt.contains("`trama-env` MCP server"), "{prompt}");
    assert!(prompt.contains(BLOCK), "{prompt}");
    assert!(prompt.contains("- `@vps` (main):"), "{prompt}");
    assert!(prompt.contains("without a sandbox"), "{prompt}");
    assert!(!prompt.contains(ENV_VALUE), "{prompt}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_live_session_with_trama_env_serves_the_next_cited_turn_and_the_block_comes_once() {
    let scene = Scene::new(vec![], true, json!({})).await;
    let script = calling(
        stdio_handshake().new_session("sess-1", &[model_option("default")]),
        "terminal",
        json!({"command": "echo um"}),
        &scene.record(1),
    );
    let script = calling(
        script,
        "terminal",
        json!({"command": "echo dois"}),
        &scene.record(2),
    );
    scene.fake.script([script]);
    let thread = scene
        .completed(scene.start(claude("Rode em @vps")).await)
        .await;

    scene
        .completed(scene.again(thread, claude("De novo em @vps")).await)
        .await;

    assert_eq!(scene.fake.params("session/new").len(), 1);
    assert!(scene.fake.params("session/resume").is_empty());
    let (first, error) = called(&scene.record(1));
    assert!(!error && first.starts_with("um\n"), "{first}");
    let (second, error) = called(&scene.record(2));
    assert!(!error && second.starts_with("dois"), "{second}");
    let prompts = prompts(&scene.fake);
    assert!(prompts[0].contains(BLOCK), "{}", prompts[0]);
    assert!(
        prompts[1].contains("`trama-env` MCP server"),
        "{}",
        prompts[1]
    );
    assert!(!prompts[1].contains(BLOCK), "{}", prompts[1]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_turn_without_a_citation_after_one_with_it_sends_the_local_block_once() {
    let scene = Scene::new(vec![], true, json!({})).await;
    let mut script = stdio_handshake().new_session("sess-1", &[model_option("default")]);
    for _ in 0..3 {
        script = script
            .accept_prompt()
            .chunk("sess-1", "msg-1", "Feito")
            .idle("sess-1", "end_turn");
    }
    scene.fake.script([script]);
    let thread = scene
        .completed(scene.start(claude("Rode em @vps")).await)
        .await;

    scene
        .completed(scene.again(thread, claude("Agora rode os testes")).await)
        .await;
    scene
        .completed(scene.again(thread, claude("De novo")).await)
        .await;

    let prompts = prompts(&scene.fake);
    assert!(prompts[0].contains("- `@vps` (main):"), "{}", prompts[0]);
    assert!(prompts[1].contains(BLOCK), "{}", prompts[1]);
    assert!(
        prompts[1].contains("- `@localmachine` (main):"),
        "{}",
        prompts[1]
    );
    assert!(!prompts[1].contains("`@vps`"), "{}", prompts[1]);
    assert!(!prompts[2].contains(BLOCK), "{}", prompts[2]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_live_session_opened_before_the_environments_is_resumed_with_trama_env_before_the_prompt()
{
    let scene = Scene::new(vec![], false, json!({})).await;
    let first = stdio_handshake()
        .new_session("sess-1", &[model_option("default")])
        .accept_prompt()
        .idle("sess-1", "end_turn");
    let resumed = first
        .expect("session/resume")
        .reply(json!({"configOptions": [model_option("default")]}));
    scene.fake.script([calling(
        resumed,
        "terminal",
        json!({"command": "echo retomada"}),
        &scene.record(1),
    )]);
    let thread = scene.completed(scene.start(claude("Oi")).await).await;
    assert!(scene.sent_server("session/new", 0).is_none());
    scene.write_settings(true, &json!({}));
    scene.accept().await;

    scene
        .completed(scene.again(thread, claude("Agora em @vps")).await)
        .await;

    let order: Vec<String> = methods(&scene.fake)
        .into_iter()
        .filter(|method| method.starts_with("session/"))
        .collect();
    assert_eq!(
        order,
        [
            "session/new",
            "session/prompt",
            "session/resume",
            "session/prompt"
        ]
    );
    assert!(scene.sent_server("session/resume", 0).is_some());
    assert_eq!(
        scene.fake.params("session/resume")[0]["sessionId"],
        "sess-1"
    );
    let (resumed, error) = called(&scene.record(1));
    assert!(!error && resumed.starts_with("retomada\n"), "{resumed}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_resume_that_fails_refuses_the_turn_and_keeps_the_live_session_for_the_next() {
    let scene = Scene::new(vec![], false, json!({})).await;
    let first = stdio_handshake()
        .new_session("sess-1", &[model_option("default")])
        .accept_prompt()
        .idle("sess-1", "end_turn");
    let failed = first
        .expect("session/resume")
        .fail(-32603, "agente ocupado");
    scene
        .fake
        .script([failed.accept_prompt().idle("sess-1", "end_turn")]);
    let thread = scene.completed(scene.start(claude("Oi")).await).await;
    scene.write_settings(true, &json!({}));
    scene.accept().await;

    let (_, refused) = finish(scene.again(thread, claude("Agora em @vps")).await).await;
    assert!(
        matches!(refused.turn.state, TurnState::Failed { .. }),
        "{:?}",
        refused.turn.state
    );
    scene
        .completed(scene.again(thread, claude("Só aqui")).await)
        .await;

    let order: Vec<String> = methods(&scene.fake)
        .into_iter()
        .filter(|method| method.starts_with("session/"))
        .collect();
    assert_eq!(
        order,
        [
            "session/new",
            "session/prompt",
            "session/resume",
            "session/prompt"
        ]
    );
}

/// Um valor do `.env` de um repositório do workspace no checkout remoto.
const REPOSITORY_VALUE: &str = "valor-do-repositorio-api-789";

#[tokio::test(flavor = "multi_thread")]
async fn trama_env_redacts_the_remote_env_of_each_repository_and_follows_a_new_path() {
    let scene = Scene::new(vec![], true, json!({})).await;
    let api = scene.env.project().join("api");
    fs::create_dir_all(&api).unwrap();
    let initialized = std::process::Command::new("git")
        .args(["init", "-q"])
        .current_dir(&api)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .status()
        .unwrap();
    assert!(initialized.success());
    scene
        .env
        .runtime
        .open_workspace(scene.env.project())
        .await
        .unwrap();
    fs::create_dir_all(scene.remote().join("api")).unwrap();
    fs::write(
        scene.remote().join("api").join(".env"),
        format!("STRIPE_KEY={REPOSITORY_VALUE}\n"),
    )
    .unwrap();
    let moved = scene.fakes.remote_home().join("novo");
    fs::create_dir_all(&moved).unwrap();
    fs::write(moved.join("onde.txt"), "no caminho novo\n").unwrap();
    let script = calling(
        stdio_handshake().new_session("sess-1", &[model_option("default")]),
        "terminal",
        json!({"command": "cat api/.env"}),
        &scene.record(1),
    );
    scene.fake.script([calling(
        script,
        "terminal",
        json!({"command": "cat onde.txt"}),
        &scene.record(2),
    )]);
    let thread = scene
        .completed(scene.start(claude("Rode em @vps")).await)
        .await;
    scene
        .env
        .runtime
        .set_environment_path(
            scene.env.project(),
            &name("vps"),
            &moved.display().to_string(),
        )
        .await
        .unwrap();

    scene
        .completed(scene.again(thread, claude("De novo em @vps")).await)
        .await;

    let (first, error) = called(&scene.record(1));
    assert!(!error, "{first}");
    assert!(
        first.contains("STRIPE_KEY=[redacted:STRIPE_KEY]"),
        "{first}"
    );
    assert!(!first.contains(REPOSITORY_VALUE), "{first}");
    assert!(!scene.transcript(thread).contains(REPOSITORY_VALUE));
    let (second, error) = called(&scene.record(2));
    assert!(!error && second.starts_with("no caminho novo"), "{second}");
}

#[tokio::test(flavor = "multi_thread")]
async fn outside_a_cited_turn_a_call_fails_and_an_uncited_environment_lists_the_accepted_ones() {
    let scene = Scene::new(vec![], true, json!({})).await;
    let script = calling(
        stdio_handshake().new_session("sess-1", &[model_option("default")]),
        "terminal",
        json!({"command": "echo nada"}),
        &scene.record(1),
    );
    let script = calling(
        script,
        "terminal",
        json!({"command": "echo outra", "environment": "@outra"}),
        &scene.record(2),
    );
    scene.fake.script([calling(
        script,
        "list_directory",
        json!({"path": ".", "environment": "@localmachine"}),
        &scene.record(3),
    )]);
    fs::write(scene.env.project().join("local.txt"), "").unwrap();
    let thread = scene.completed(scene.start(claude("Oi")).await).await;

    scene
        .completed(scene.again(thread, claude("Rode em @vps")).await)
        .await;
    scene
        .completed(scene.again(thread, claude("Liste em @vps")).await)
        .await;

    let (uncited, error) = called(&scene.record(1));
    assert!(error, "{uncited}");
    assert!(uncited.contains("No environment was cited"), "{uncited}");
    let (other, error) = called(&scene.record(2));
    assert!(error, "{other}");
    assert!(
        other.contains("`@outra` is not an environment of this turn"),
        "{other}"
    );
    assert!(other.contains("`@vps`, `@localmachine`"), "{other}");
    let (local, error) = called(&scene.record(3));
    assert!(!error, "{local}");
    assert!(local.contains("local.txt"), "{local}");
    assert!(
        common::without_path_block(&prompts(&scene.fake)[0]).ends_with("Oi"),
        "{:?}",
        prompts(&scene.fake)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_check_before_an_acp_turn_refuses_it_without_sending_the_prompt() {
    let scene = Scene::new(
        vec![
            stdio_handshake()
                .new_session("sess-1", &[model_option("default")])
                .accept_prompt()
                .idle("sess-1", "end_turn"),
        ],
        true,
        json!({}),
    )
    .await;
    scene.fakes.unreachable();

    let error = scene
        .env
        .runtime
        .start_thread(scene.checkout, claude("Deploya em @vps"))
        .await
        .unwrap_err();

    assert!(!error.is_usage(), "{error}");
    assert!(error.to_string().contains("vps"), "{error}");
    assert!(scene.fake.params("session/prompt").is_empty());
}

/// O caminho do `ssh_config` que o prompt manda usar.
fn ssh_config_of(prompt: &str) -> PathBuf {
    let start = prompt.find("ssh -F ").unwrap() + "ssh -F ".len();
    let rest = &prompt[start..];
    let path = rest.split(" trama-").next().unwrap();
    PathBuf::from(path.trim_matches('\''))
}

/// Espera o agente receber o `n`-ésimo prompt e devolve o texto dele.
async fn prompted(fake: &FakeAgent, n: usize) -> String {
    tokio::time::timeout(common::PATIENCE, async {
        loop {
            if let Some(prompt) = prompts(fake).get(n) {
                return prompt.clone();
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("o agente não recebeu o prompt")
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_without_mcp_stdio_reaches_the_environments_by_the_turn_ssh_config_that_goes_away()
{
    let scene = Scene::new(vec![], true, json!({})).await;
    let release = scene.dir.path().join("libera");
    scene.fake.script([Script::handshake()
        .new_session("sess-1", &[model_option("default")])
        .accept_prompt()
        .wait_for_file(&release)
        .idle("sess-1", "end_turn")]);
    let handle = scene.start(claude("Deploya em @vps e em @app")).await;

    let prompt = prompted(&scene.fake, 0).await;
    let config = ssh_config_of(&prompt);
    let text = fs::read_to_string(&config).unwrap();
    let out = std::process::Command::new("ssh")
        .arg("-F")
        .arg(&config)
        .args(["trama-vps", "echo oi"])
        .env("PATH", scene.fakes.path())
        .output()
        .unwrap();
    fs::write(&release, "").unwrap();
    scene.completed(handle).await;

    assert_eq!(String::from_utf8_lossy(&out.stdout), "oi\n", "{out:?}");
    assert!(config.starts_with(scene.env.instance()), "{config:?}");
    assert!(text.contains("Host trama-vps\n"), "{text}");
    assert!(!text.contains("trama-app"), "{text}");
    for secret in [
        PRIVATE_KEY.trim(),
        "chave-do-vps-acp",
        ENV_VALUE,
        VAULT_VALUE,
    ] {
        assert!(!text.contains(secret), "{text}");
        assert!(!prompt.contains(secret), "{prompt}");
    }
    assert!(prompt.contains("trama-vps"), "{prompt}");
    assert!(prompt.contains("docker exec -i app-1 sh -c"), "{prompt}");
    assert!(prompt.contains(BLOCK), "{prompt}");
    assert!(
        !prompt.contains("`trama-env` MCP server accepts"),
        "{prompt}"
    );
    assert!(scene.sent_server("session/new", 0).is_none());
    assert!(!config.exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn the_turn_ssh_config_goes_away_when_the_turn_is_cancelled_or_fails() {
    let scene = Scene::new(vec![], true, json!({})).await;
    scene.fake.script([Script::handshake()
        .new_session("sess-1", &[model_option("default")])
        .accept_prompt()
        .expect("session/cancel")
        .idle("sess-1", "cancelled")
        .accept_prompt()
        .exit(1)]);
    let handle = scene.start(claude("Deploya em @vps")).await;
    let config = ssh_config_of(&prompted(&scene.fake, 0).await);
    assert!(config.exists());

    handle.cancel();
    let (_, outcome) = finish(handle).await;

    assert_eq!(outcome.turn.state, TurnState::Cancelled);
    assert!(!config.exists());
    let handle = scene
        .again(outcome.turn.thread_id, claude("De novo em @vps"))
        .await;
    let config = ssh_config_of(&prompted(&scene.fake, 1).await);
    let (_, outcome) = finish(handle).await;
    assert!(
        matches!(outcome.turn.state, TurnState::Failed { .. }),
        "{:?}",
        outcome.turn.state
    );
    assert!(!config.exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_v1_live_session_opened_without_trama_env_gets_the_turn_ssh_config_without_a_new_session()
{
    let launches = vec![
        Script::handshake_v1(),
        Script::handshake_v1()
            .expect("session/new")
            .reply(json!({"sessionId": "s1"}))
            .expect("session/prompt")
            .stop("end_turn")
            .expect("session/prompt")
            .stop("end_turn"),
    ];
    let scene = Scene::declaring(launches, false, json!({}), Some(())).await;
    let thread = scene.completed(scene.start(agy("Oi")).await).await;
    scene.write_settings(true, &json!({}));
    scene.accept().await;

    let handle = scene.again(thread, agy("Agora em @vps")).await;
    let prompt = prompted(&scene.fake, 1).await;
    let config = ssh_config_of(&prompt);
    scene.completed(handle).await;

    assert_eq!(scene.fake.params("session/new").len(), 1);
    assert!(scene.fake.params("session/resume").is_empty());
    assert!(prompt.contains("has no `trama-env` MCP server"), "{prompt}");
    assert!(!config.exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn the_server_answers_the_protocol_and_refuses_a_thread_without_an_open_turn() {
    let scene = Scene::new(
        vec![
            stdio_handshake()
                .new_session("sess-1", &[model_option("default")])
                .accept_prompt()
                .idle("sess-1", "end_turn"),
        ],
        true,
        json!({}),
    )
    .await;
    let thread = scene.completed(scene.start(claude("Oi")).await).await;
    let (client, server) = tokio::io::duplex(64 * 1024);
    let (read, mut write) = tokio::io::split(client);
    let (input, output) = tokio::io::split(server);
    let runtime: Runtime = scene.env.runtime.clone();
    let served =
        tokio::spawn(async move { runtime.serve_environment_tools(thread, input, output).await });
    let messages = [
        json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
               "params": {"protocolVersion": "2025-03-26"}}),
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
        json!({"jsonrpc": "2.0", "id": 2, "method": "ping"}),
        json!({"jsonrpc": "2.0", "id": 3, "method": "resources/list"}),
        json!({"jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": {}}),
        json!({"jsonrpc": "2.0", "id": 5, "method": "tools/call",
               "params": {"name": "fetch"}}),
        json!({"jsonrpc": "2.0", "id": "seis", "method": "tools/call",
               "params": {"name": "terminal", "arguments": {"command": "echo"}}}),
        json!({"jsonrpc": "2.0", "method": "notifications/cancelled",
               "params": {"requestId": "seis"}}),
    ];
    let mut text = String::new();
    for message in messages {
        writeln!(text, "{message}").unwrap();
    }
    text.push_str("isto não é json\n\n");
    write.write_all(text.as_bytes()).await.unwrap();
    write.shutdown().await.unwrap();
    let mut lines = BufReader::new(read).lines();
    let mut answers = std::collections::HashMap::new();
    while let Some(line) = lines.next_line().await.unwrap() {
        let answer: Value = serde_json::from_str(&line).unwrap();
        answers.insert(answer["id"].to_string(), answer);
    }
    served.await.unwrap().unwrap();

    let initialized = &answers["1"]["result"];
    assert_eq!(initialized["protocolVersion"], "2025-03-26");
    assert_eq!(initialized["serverInfo"]["name"], "trama-env");
    assert_eq!(initialized["capabilities"], json!({"tools": {}}));
    assert_eq!(answers["2"]["result"], json!({}));
    assert_eq!(answers["3"]["error"]["code"], -32601);
    assert_eq!(answers["4"]["error"]["code"], -32602);
    assert_eq!(answers["5"]["result"]["isError"], true);
    let missing = answers["5"]["result"]["content"][0]["text"]
        .as_str()
        .unwrap();
    assert!(missing.contains("no tool named `fetch`"), "{missing}");
    let uncited = &answers["\"seis\""]["result"];
    assert_eq!(uncited["isError"], true);
    assert!(
        uncited["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("No environment was cited"),
        "{uncited}"
    );
    assert_eq!(answers["null"]["error"]["code"], -32700);

    let (client, server) = tokio::io::duplex(64 * 1024);
    let (read, mut write) = tokio::io::split(client);
    let (input, output) = tokio::io::split(server);
    let runtime: Runtime = scene.env.runtime.clone();
    let unknown = ThreadId::new();
    let served = tokio::spawn(async move {
        runtime
            .serve_environment_tools(unknown, input, output)
            .await
    });
    let call = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                      "params": {"name": "grep", "arguments": {"pattern": "x"}}});
    write
        .write_all(format!("{call}\n").as_bytes())
        .await
        .unwrap();
    write.shutdown().await.unwrap();
    let line = BufReader::new(read)
        .lines()
        .next_line()
        .await
        .unwrap()
        .unwrap();
    served.await.unwrap().unwrap();
    let answer: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(answer["result"]["isError"], true);
    let text = answer["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.starts_with("Trama could not run the call"), "{text}");
}

#[tokio::test(flavor = "multi_thread")]
async fn without_an_ssh_environment_the_turn_has_no_ssh_config_and_each_container_has_its_exec() {
    let scene = Scene::new(vec![], true, json!({})).await;
    scene.fakes.set_devcontainer_folder("/obra/app");
    let mut settings: Value =
        serde_json::from_slice(&fs::read(scene.env.runtime.instance().settings()).unwrap())
            .unwrap();
    settings["environments"]["dev"] =
        json!({"kind": "devcontainer", "devcontainer_path": "/obra/app"});
    fs::write(
        scene.env.runtime.instance().settings(),
        settings.to_string(),
    )
    .unwrap();
    scene
        .env
        .runtime
        .set_environment_path(
            scene.env.project(),
            &name("dev"),
            &scene.remote().display().to_string(),
        )
        .await
        .unwrap();
    scene.fake.script([Script::handshake()
        .new_session("sess-1", &[model_option("default")])
        .accept_prompt()
        .idle("sess-1", "end_turn")]);

    scene
        .completed(scene.start(claude("Rode em @app e em @dev")).await)
        .await;

    let prompt = &prompts(&scene.fake)[0];
    assert!(!prompt.contains("ssh -F"), "{prompt}");
    assert!(prompt.contains("docker exec -i app-1 sh -c"), "{prompt}");
    assert!(
        prompt.contains("devcontainer exec --workspace-folder"),
        "{prompt}"
    );
    let state = scene.env.instance().join("ssh");
    let configs = fs::read_dir(&state)
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .filter(|entry| entry.file_name().to_string_lossy().starts_with("turn-"))
                .count()
        })
        .unwrap_or(0);
    assert_eq!(configs, 0);
}

/// Serve o `trama-env` da thread no próprio processo, manda os pedidos, espera a resposta de cada
/// um e só então fecha a entrada, como um agente que fica na sessão; devolve as respostas pelo id.
async fn serve(runtime: Runtime, thread: ThreadId, messages: &[Value]) -> HashMap<String, Value> {
    let (client, server) = tokio::io::duplex(64 * 1024);
    let (read, mut write) = tokio::io::split(client);
    let (input, output) = tokio::io::split(server);
    let served =
        tokio::spawn(async move { runtime.serve_environment_tools(thread, input, output).await });
    let mut text = String::new();
    for message in messages {
        writeln!(text, "{message}").unwrap();
    }
    write.write_all(text.as_bytes()).await.unwrap();
    let mut lines = BufReader::new(read).lines();
    let mut answers = HashMap::new();
    while answers.len() < messages.len() {
        let line = tokio::time::timeout(common::PATIENCE, lines.next_line())
            .await
            .expect("o trama-env não respondeu a tempo")
            .unwrap()
            .unwrap();
        let answer: Value = serde_json::from_str(&line).unwrap();
        answers.insert(answer["id"].to_string(), answer);
    }
    write.shutdown().await.unwrap();
    served.await.unwrap().unwrap();
    answers
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_call_during_the_open_turn_runs_remotely_with_the_hooks_and_the_redaction() {
    let dir = tempfile::tempdir().unwrap();
    let hooks = json!({ "hooks": {
        "PreToolUse": [{ "matcher": "Bash", "hooks": [recording(dir.path())] }],
    } });
    let scene = Scene::new(vec![], true, hooks).await;
    let release = scene.dir.path().join("libera");
    scene.fake.script([stdio_handshake()
        .new_session("sess-1", &[model_option("default")])
        .accept_prompt()
        .wait_for_file(&release)
        .idle("sess-1", "end_turn")]);
    let handle = scene.start(claude("Rode em @vps")).await;
    prompted(&scene.fake, 0).await;
    let server = scene.sent_server("session/new", 0).unwrap();
    let thread: ThreadId = server["args"][1].as_str().unwrap().parse().unwrap();
    let call = |id: i64, arguments: Value| {
        json!({"jsonrpc": "2.0", "id": id, "method": "tools/call",
               "params": {"name": "terminal", "arguments": arguments}})
    };

    let answers = serve(
        scene.env.runtime.clone(),
        thread,
        &[
            call(1, json!({"command": "cat segredo.txt"})),
            call(2, json!({"command": "pwd", "environment": "@localmachine"})),
        ],
    )
    .await;
    fs::write(&release, "").unwrap();
    scene.completed(handle).await;

    let remote = answers["1"]["result"]["content"][0]["text"]
        .as_str()
        .unwrap();
    assert_eq!(answers["1"]["result"]["isError"], false, "{remote}");
    assert!(remote.contains("token=[redacted:API_TOKEN]"), "{remote}");
    let local = answers["2"]["result"]["content"][0]["text"]
        .as_str()
        .unwrap();
    let project = scene.env.project().canonicalize().unwrap();
    assert!(local.contains(&project.display().to_string()), "{local}");
    let fired = hooked(dir.path());
    assert_eq!(fired.len(), 2, "{fired:?}");
    let remote_hook = fired
        .iter()
        .find(|(input, _)| input["tool_use_id"] == "trama-env-1")
        .unwrap();
    assert_eq!(remote_hook.0["trama_environment"], "vps");
    assert_eq!(remote_hook.1.canonicalize().unwrap(), project);
    let local_hook = fired
        .iter()
        .find(|(input, _)| input["tool_use_id"] == "trama-env-2")
        .unwrap();
    assert!(
        local_hook.0.get("trama_environment").is_none(),
        "{local_hook:?}"
    );
}
