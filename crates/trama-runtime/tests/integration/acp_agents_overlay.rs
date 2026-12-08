//! O Gemini CLI e os outros agentes ACP declarados sob o Trama (I48, I49, I52, I61 a I63, I66,
//! ADR 0006): o arquivo de settings de sistema que o Gemini CLI recebe, com os hooks do Trama
//! traduzidos, e os servidores MCP que vão no `session/new` de cada agente. O agente é o falso do
//! `trama-acp`, chamado pelo nome do comando de cada agente; o HOME e a raiz do sistema são
//! temporários.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;

use std::fs;
use std::path::{Path, PathBuf};

use common::agent::{FakeAgent, Script};
use common::mcp::instance_settings;
use common::{Env, TestServer, finish};
use serde_json::{Value, json};
use trama_acp::GEMINI_SETTINGS_ENV;
use trama_runtime::secrets::SecretName;
use trama_runtime::{ModelSpec, Prompt, TurnEvent};

fn write(file: &Path, contents: &Value) {
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, serde_json::to_string_pretty(contents).unwrap()).unwrap();
}

fn read(file: &Path) -> Value {
    serde_json::from_slice(&fs::read(file).unwrap()).unwrap()
}

/// O agente falso com outro nome de comando, como o `gemini` ou o `agy`.
fn named(fake: &FakeAgent, name: &str) -> PathBuf {
    let link = fake.executable().with_file_name(name);
    std::os::unix::fs::symlink(fake.executable(), &link).unwrap();
    link
}

/// O checkout pelo caminho sem symlinks que o banco guarda.
fn checkout(env: &Env) -> PathBuf {
    fs::canonicalize(env.project()).unwrap()
}

/// O arquivo de settings de sistema que o Gemini CLI leria sem o Trama, na raiz do sistema.
fn system_settings(env: &Env) -> PathBuf {
    let file = if cfg!(target_os = "macos") {
        "Library/Application Support/GeminiCli/settings.json"
    } else {
        "etc/gemini-cli/settings.json"
    };
    env.system().join(file)
}

/// O Gemini CLI, que fala o ACP v1 com os dois transportes MCP: o processo que recebe o
/// `initialize` do v2 responde com o v1, e o seguinte roda o turno, copiando o arquivo de settings
/// de sistema para `started` quando sobe e para `opened` no `session/new`.
fn gemini(started: &Path, opened: &Path) -> FakeAgent {
    FakeAgent::new([
        Script::handshake_v1(),
        Script::default()
            .copy_env_file(GEMINI_SETTINGS_ENV, started)
            .expect("initialize")
            .reply(json!({
                "protocolVersion": 1,
                "agentInfo": {"name": "gemini-cli", "version": "0.41.2"},
                "agentCapabilities": {"mcpCapabilities": {"http": true, "sse": true}},
            }))
            .expect("session/new")
            .copy_env_file(GEMINI_SETTINGS_ENV, opened)
            .reply(json!({"sessionId": "g1"}))
            .expect("session/prompt")
            .stop("end_turn"),
    ])
}

/// O argumento com que o Antigravity sobe um processo por sessão.
const PROCESS_PER_SESSION: &str = "--process-per-session";

/// O Antigravity, que só fala o ACP v1 e, como o `agy` 1.5.13, só anuncia o transporte http
/// quando sobe com o `--process-per-session` (spike #78 §5), e roda um turno.
fn antigravity() -> FakeAgent {
    let initialized = |capabilities: Value| {
        Script::default().reply(json!({
            "protocolVersion": 1,
            "agentInfo": {"name": "agy", "version": "1.5.13"},
            "agentCapabilities": capabilities,
        }))
    };
    FakeAgent::new([
        Script::handshake_v1(),
        Script::default()
            .expect("initialize")
            .if_arg(
                PROCESS_PER_SESSION,
                initialized(json!({"mcpCapabilities": {"http": true}})),
                initialized(json!({})),
            )
            .expect("session/new")
            .reply(json!({"sessionId": "a1"}))
            .expect("session/prompt")
            .stop("end_turn"),
    ])
}

/// Os argumentos com que o processo `n` do agente falso subiu, sem a pasta do roteiro.
fn launch_args(fake: &FakeAgent, n: usize) -> Vec<String> {
    let launch = fake.launch(n);
    launch["args"].as_array().unwrap()[1..]
        .iter()
        .map(|arg| arg.as_str().unwrap().to_owned())
        .collect()
}

/// As settings da instância com o agente `id` declarado com este comando e estes argumentos, e
/// as outras chaves de `extra`.
fn declare(env: &Env, id: &str, command: &Path, args: &[&str], extra: &Value) {
    let mut settings = json!({"agents": {id: {"command": command, "args": args}}});
    for (key, value) in extra.as_object().unwrap() {
        settings[key] = value.clone();
    }
    instance_settings(&env.instance(), &settings);
}

/// Roda um turno no agente `id` e devolve os eventos e os `params` do `session/new`.
async fn turn(env: &Env, fake: &FakeAgent, id: &str) -> (Vec<TurnEvent>, Value) {
    let opened = env.runtime.open_workspace(env.project()).await.unwrap();
    let handle = env
        .runtime
        .start_thread(
            opened.opened.checkout.id,
            Prompt::text("Oi").with_model(ModelSpec::new(id, "default")),
        )
        .await
        .unwrap();
    let (events, _) = finish(handle).await;
    let params = fake.params("session/new");
    (events, params.last().cloned().unwrap())
}

fn hooks_left_out(events: &[TurnEvent]) -> Vec<String> {
    events
        .iter()
        .filter_map(|event| match event {
            TurnEvent::HooksLeftOut { problems } => Some(problems.clone()),
            _ => None,
        })
        .flatten()
        .collect()
}

fn servers_left_out(events: &[TurnEvent]) -> Vec<String> {
    events
        .iter()
        .filter_map(|event| match event {
            TurnEvent::McpServersLeftOut { problems } => Some(problems.clone()),
            _ => None,
        })
        .flatten()
        .collect()
}

/// Instala o plugin `kit@loja` no `~/.claude/plugins` do HOME, com estes hooks. Devolve a raiz.
fn install_plugin(env: &Env, hooks: &Value) -> PathBuf {
    let plugins = env.home().join(".claude/plugins");
    let root = plugins.join("cache/loja/kit/1.0.0");
    write(
        &root.join(".claude-plugin/plugin.json"),
        &json!({"name": "kit"}),
    );
    write(&root.join("hooks/hooks.json"), &json!({"hooks": hooks}));
    write(
        &plugins.join("installed_plugins.json"),
        &json!({"version": 2, "plugins": {"kit@loja": [
            {"scope": "user", "installPath": root, "version": "1.0.0"},
        ]}}),
    );
    root
}

#[tokio::test(flavor = "multi_thread")]
async fn a_gemini_turn_gets_the_session_end_hooks_of_the_trama_and_a_notice_for_the_others() {
    let server = TestServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (started, opened) = (
        dir.path().join("started.json"),
        dir.path().join("opened.json"),
    );
    let fake = gemini(&started, &opened);
    let env = Env::new(&server).await;
    let command = named(&fake, "gemini");
    declare(
        &env,
        "gemini-cli",
        &command,
        &["--acp"],
        &json!({"hooks": {
            "SessionEnd": [{"hooks": [
                {"type": "command", "command": "echo fim", "timeout": 5},
                {"type": "command", "command": "nunca", "if": "Bash(git *)"},
            ]}],
            "PreToolUse": [{"matcher": "Bash", "hooks": [{"type": "command", "command": "guarda"}]}],
            "PreModelSwitch": [{"hooks": [{"type": "command", "command": "custo"}]}],
        }}),
    );
    write(
        &env.project().join(".claude/settings.json"),
        &json!({"hooks": {"SessionEnd": [{"matcher": "other|clear", "hooks": [
            {"type": "command", "command": "limpa-projeto"},
        ]}]}}),
    );
    write(
        &env.home().join(".claude/settings.json"),
        &json!({"hooks": {"SessionEnd": [{"hooks": [
            {"type": "command", "command": "echo fim"},
        ]}]}}),
    );

    let (events, params) = turn(&env, &fake, "gemini-cli").await;

    let expected = json!({"hooks": {"SessionEnd": [
        {"hooks": [{"type": "command", "command": "echo fim", "timeout": 5000}]},
        {"matcher": "other|clear", "hooks": [{"type": "command", "command": "limpa-projeto"}]},
    ]}});
    assert_eq!(read(&opened), expected);
    assert_eq!(read(&started), expected);
    assert_eq!(
        hooks_left_out(&events),
        [
            "os hooks do PreToolUse ficam fora do Gemini CLI: o BeforeTool dele não dispara no \
             modo ACP",
            "os hooks do PreModelSwitch ficam fora do Gemini CLI, que não tem um evento \
             equivalente",
        ]
    );
    let launch = fake.launch(1);
    let args: Vec<&str> = launch["args"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert_eq!(args[1..], ["--acp", "--skip-trust"]);
    assert_eq!(params, json!({"cwd": checkout(&env), "mcpServers": []}));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_gemini_file_keeps_the_system_settings_and_names_a_hook_the_gemini_cli_already_has() {
    let server = TestServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (started, opened) = (
        dir.path().join("started.json"),
        dir.path().join("opened.json"),
    );
    let fake = gemini(&started, &opened);
    let env = Env::new(&server).await;
    let command = named(&fake, "gemini");
    declare(
        &env,
        "gemini-cli",
        &command,
        &["--acp"],
        &json!({"hooks": {"SessionEnd": [{"hooks": [
            {"type": "command", "command": "limpa"},
            {"type": "http", "url": "http://localhost:9/fim"},
            {"type": "command", "command": "/bin/fim", "args": ["-q"]},
        ]}]}}),
    );
    write(
        &system_settings(&env),
        &json!({"security": {"blockGitExtensions": true}, "hooks": {"SessionEnd": [
            {"hooks": [{"type": "command", "command": "auditoria"}]},
        ]}}),
    );
    write(
        &env.home().join(".gemini/settings.json"),
        &json!({"hooks": {"SessionEnd": [{"hooks": [
            {"name": "limpeza", "type": "command", "command": "limpa"},
        ]}]}}),
    );
    let root = install_plugin(
        &env,
        &json!({"SessionEnd": [{"hooks": [
            {"type": "command", "command": "${CLAUDE_PLUGIN_ROOT}/fim.sh"},
        ]}]}),
    );

    let (events, _) = turn(&env, &fake, "gemini-cli").await;

    let data = env.home().join(".claude/plugins/data/kit-loja");
    let plugin = format!(
        "export CLAUDE_PLUGIN_ROOT='{root}' CLAUDE_PLUGIN_DATA='{data}' TRAMA_PLUGIN_ROOT='{root}' \
         TRAMA_PLUGIN_DATA='{data}'; {root}/fim.sh",
        root = root.display(),
        data = data.display(),
    );
    assert_eq!(
        read(&opened),
        json!({"security": {"blockGitExtensions": true}, "hooks": {"SessionEnd": [
            {"hooks": [{"type": "command", "command": "auditoria"}]},
            {"hooks": [{"type": "command", "command": "limpa", "name": "limpeza"}]},
            {"hooks": [{"type": "command", "command": plugin}]},
        ]}})
    );
    assert!(data.is_dir());
    assert_eq!(
        hooks_left_out(&events),
        [
            "o hook `http` do SessionEnd fica fora do Gemini CLI, que só roda hooks `command`",
            "o hook `/bin/fim -q` do SessionEnd fica fora do Gemini CLI, que só roda o `command` \
             na forma shell, pelo bash",
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_gemini_cli_gets_only_the_servers_it_does_not_load_by_name_or_endpoint() {
    let server = TestServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (started, opened) = (
        dir.path().join("started.json"),
        dir.path().join("opened.json"),
    );
    let fake = gemini(&started, &opened);
    let env = Env::new(&server).await;
    let command = named(&fake, "gemini");
    declare(
        &env,
        "gemini-cli",
        &command,
        &["--acp"],
        &json!({"mcp": {"servers": {
            "docs": {"type": "http", "url": "https://docs.example/mcp", "headers": {"X-A": "1"}},
            "mesmo-nome": {"command": "/bin/trama-a"},
            "mesmo-comando": {"command": "/bin/b", "args": ["-x"]},
            "do-sistema": {"command": "/bin/sistema"},
            "remoto": {"type": "http", "url": "https://remoto.example/mcp"},
        }}}),
    );
    write(
        &env.project().join(".mcp.json"),
        &json!({"mcpServers": {"projeto": {"command": "/bin/projeto", "env": {"K": "v"}}}}),
    );
    write(
        &system_settings(&env),
        &json!({"mcpServers": {"sys": {"command": "/bin/sistema"}}}),
    );
    write(
        &env.home().join(".gemini/settings.json"),
        &json!({"mcpServers": {
            "mesmo-nome": {"command": "/bin/gemini-a"},
            "gem": {"command": "/bin/b", "args": ["-x"]},
        }}),
    );
    write(
        &env.project().join(".gemini/settings.json"),
        &json!({"mcpServers": {"ws": {"httpUrl": "https://DOCS.example/mcp/"}}}),
    );

    let (_, params) = turn(&env, &fake, "gemini-cli").await;

    assert_eq!(
        params["mcpServers"],
        json!([
            {"type": "http", "name": "remoto", "url": "https://remoto.example/mcp", "headers": []},
            {"name": "projeto", "command": "/bin/projeto", "args": [],
             "env": [{"name": "K", "value": "v"}]},
        ])
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_antigravity_runs_per_session_and_gets_the_stdio_and_http_servers_it_does_not_load() {
    let server = TestServer::start().await;
    let fake = antigravity();
    let env = Env::new(&server).await;
    let command = named(&fake, "agy");
    declare(
        &env,
        "antigravity",
        &command,
        &["acp"],
        &json!({
            "hooks": {"SessionEnd": [{"hooks": [{"type": "command", "command": "limpa"}]}]},
            "mcp": {"servers": {
                "global": {"command": "/bin/trama-global"},
                "do-workspace": {"command": "/bin/w", "args": ["-v"]},
                "documentos": {"type": "http", "url": "https://docs.example/mcp"},
                "wiki": {"type": "http", "url": "https://wiki.example/mcp"},
                "remoto": {"type": "http", "url": "https://remoto.example/mcp",
                           "headers": {"X-A": "1"}},
                "novo": {"command": "/bin/novo"},
            }},
        }),
    );
    write(
        &env.home().join(".gemini/config/mcp_config.json"),
        &json!({"mcpServers": {
            "global": {"command": "/bin/agy-global"},
            "docs": {"serverUrl": "https://docs.example/mcp"},
        }}),
    );
    write(
        &env.project().join(".agents/mcp_config.json"),
        &json!({"mcpServers": {
            "wsA": {"command": "/bin/w", "args": ["-v"]},
            "wiki": {"url": "https://outra-wiki.example/mcp"},
        }}),
    );

    let (events, params) = turn(&env, &fake, "antigravity").await;

    assert_eq!(
        params,
        json!({"cwd": checkout(&env), "mcpServers": [
            {"name": "novo", "command": "/bin/novo", "args": [], "env": []},
            {"type": "http", "name": "remoto", "url": "https://remoto.example/mcp",
             "headers": [{"name": "X-A", "value": "1"}]},
        ]})
    );
    assert!(servers_left_out(&events).is_empty(), "{events:?}");
    assert!(hooks_left_out(&events).is_empty());
    assert_eq!(fake.launch(1)["env"].get(GEMINI_SETTINGS_ENV), None);
    for n in 0..2 {
        assert_eq!(launch_args(&fake, n), ["acp", PROCESS_PER_SESSION]);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_process_per_session_already_in_the_antigravity_args_is_not_repeated() {
    let server = TestServer::start().await;
    let fake = antigravity();
    let env = Env::new(&server).await;
    let command = named(&fake, "agy");
    declare(
        &env,
        "antigravity",
        &command,
        &["acp", PROCESS_PER_SESSION],
        &json!({}),
    );

    turn(&env, &fake, "antigravity").await;

    assert_eq!(launch_args(&fake, 1), ["acp", PROCESS_PER_SESSION]);
}

#[tokio::test(flavor = "multi_thread")]
async fn another_agent_gets_every_server_of_the_trama_with_the_plugin_ones_and_the_secrets() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([Script::handshake_with(
        json!({"session": {"mcp": {"stdio": {}, "http": {}}}}),
    )
    .new_session("o1", &[])
    .accept_prompt()
    .idle("o1", "end_turn")]);
    let env = Env::new(&server).await;
    env.runtime
        .secrets()
        .set(&"DOCS_TOKEN".parse::<SecretName>().unwrap(), "tok-do-cofre")
        .await
        .unwrap();
    declare(
        &env,
        "outro",
        &fake.executable(),
        &[],
        &json!({"mcp": {"servers": {
            "docs": {"type": "http", "url": "https://docs.example/mcp", "headers": {
                "Authorization": "Bearer ${DOCS_TOKEN}",
            }},
        }}}),
    );
    let root = install_plugin(&env, &json!({}));
    write(
        &root.join(".mcp.json"),
        &json!({"mcpServers": {"srv": {"command": "/bin/plugin"}}}),
    );

    let (_, params) = turn(&env, &fake, "outro").await;

    let servers = params["mcpServers"].as_array().unwrap();
    assert_eq!(
        servers[0],
        json!({"type": "http", "name": "docs", "url": "https://docs.example/mcp", "headers": [
            {"name": "Authorization", "value": "Bearer tok-do-cofre"},
        ]})
    );
    assert_eq!(servers[1]["name"], "plugin:kit:srv");
    assert_eq!(servers[1]["command"], "/bin/plugin");
    assert_eq!(servers.len(), 2);
    assert_eq!(params.get("_meta"), None);
}
