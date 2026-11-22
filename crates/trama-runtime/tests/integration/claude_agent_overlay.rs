//! O Trama por cima do Claude Agent (I48, I49, I52, I58, I60, ADR 0006): o `session/new` que o
//! agente falso grava leva a trava do MCP, os servidores de arquivo com o nome que o agente usa,
//! os hooks e as escolhas do Trama na camada de flag e o plugin do turno com as skills que o
//! agente não acha sozinho. O HOME e a raiz do sistema são temporários.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;

use std::fs;
use std::path::{Path, PathBuf};

use common::agent::{FakeAgent, Script, model_option};
use common::mcp::instance_settings;
use common::{Env, TestServer, finish};
use serde_json::{Value, json};
use trama_runtime::secrets::SecretName;
use trama_runtime::{ModelSpec, Prompt, TurnEvent};

fn write(file: &Path, contents: &Value) {
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, serde_json::to_string_pretty(contents).unwrap()).unwrap();
}

/// Um Claude Agent que fala os dois transportes MCP do v2 e roda um turno.
fn agent() -> FakeAgent {
    FakeAgent::new([
        Script::handshake_with(json!({"session": {"mcp": {"stdio": {}, "http": {}}}}))
            .new_session("sess-1", &[model_option("default")])
            .accept_prompt()
            .idle("sess-1", "end_turn"),
    ])
}

/// O checkout pelo caminho sem symlinks que o banco guarda.
fn checkout(env: &Env) -> PathBuf {
    fs::canonicalize(env.project()).unwrap()
}

/// O `~/.claude.json` com os servidores de usuário e os locais do checkout.
fn claude_json(env: &Env, user: &Value, local: &Value) {
    let key = checkout(env).display().to_string();
    write(
        &env.home().join(".claude.json"),
        &json!({
            "mcpServers": user,
            "projects": {key: {"mcpServers": local}},
        }),
    );
}

/// Instala o plugin `id` no `~/.claude/plugins` do HOME, com estes arquivos. Devolve a raiz.
fn install(env: &Env, id: &str, files: &[(&str, Value)]) -> PathBuf {
    let plugins = env.home().join(".claude/plugins");
    let (name, marketplace) = id.split_once('@').unwrap();
    let root = plugins
        .join("cache")
        .join(marketplace)
        .join(name)
        .join("1.0.0");
    fs::create_dir_all(&root).unwrap();
    for (path, contents) in files {
        write(&root.join(path), contents);
    }
    let registry = plugins.join("installed_plugins.json");
    let mut installed = fs::read_to_string(&registry).map_or_else(
        |_| json!({ "version": 2, "plugins": {} }),
        |text| serde_json::from_str(&text).unwrap(),
    );
    installed["plugins"][id] =
        json!([{ "scope": "user", "installPath": root, "version": "1.0.0" }]);
    write(&registry, &installed);
    root
}

/// Roda um turno no Claude Agent e devolve os eventos e os `params` do `session/new`.
async fn turn(env: &Env, fake: &FakeAgent) -> (Vec<TurnEvent>, Value) {
    let opened = env.runtime.open_workspace(env.project()).await.unwrap();
    let handle = env
        .runtime
        .start_thread(
            opened.opened.checkout.id,
            Prompt::text("Oi").with_model(ModelSpec::new("claude-agent", "default")),
        )
        .await
        .unwrap();
    let (events, _) = finish(handle).await;
    let params = fake.params("session/new");
    assert_eq!(params.len(), 1, "{params:?}");
    (events, params[0].clone())
}

fn options(params: &Value) -> &Value {
    &params["_meta"]["claudeCode"]["options"]
}

#[tokio::test(flavor = "multi_thread")]
async fn the_agent_gets_the_lock_and_the_file_servers_with_its_names_and_keeps_the_plugin_ones() {
    let server = TestServer::start().await;
    let fake = agent();
    let env = Env::with_agent(&server, &fake).await;
    instance_settings(
        &env.instance(),
        &json!({"mcp": {"servers": {"trama": {
            "type": "http",
            "url": "https://trama.example/mcp",
            "headers": {"X-Zeta": "1", "X-Alpha": "2"},
        }}}}),
    );
    write(
        &env.project().join(".mcp.json"),
        &json!({"mcpServers": {"projeto": {"command": "/bin/projeto"}}}),
    );
    claude_json(
        &env,
        &json!({"usuario": {"type": "streamable-http", "url": "https://u.example/mcp/"}}),
        &json!({"local": {"command": "/bin/local", "args": ["-v"], "env": {"K": "v"}}}),
    );
    install(
        &env,
        "kit@loja",
        &[(
            ".mcp.json",
            json!({"mcpServers": {"srv": {"command": "/bin/plugin"}}}),
        )],
    );

    let (_, params) = turn(&env, &fake).await;

    assert_eq!(
        options(&params)["managedSettings"],
        json!({"strictPluginOnlyCustomization": ["mcp"]})
    );
    assert_eq!(
        params["mcpServers"],
        json!([
            {"type": "http", "name": "trama", "url": "https://trama.example/mcp", "headers": [
                {"name": "X-Zeta", "value": "1"},
                {"name": "X-Alpha", "value": "2"},
            ]},
            {"type": "stdio", "name": "local", "command": "/bin/local", "args": ["-v"],
             "env": [{"name": "K", "value": "v"}]},
            {"type": "stdio", "name": "projeto", "command": "/bin/projeto"},
            {"type": "http", "name": "usuario", "url": "https://u.example/mcp/"},
        ])
    );
}

/// Os servidores de arquivo de todos os testes de nome: um do Trama com a URL de um do usuário,
/// um local e um do usuário com o mesmo comando, e um do `.mcp.json` que o Trama desliga.
fn named_servers(env: &Env) {
    instance_settings(
        &env.instance(),
        &json!({
            "mcp": {"servers": {"perto": {"type": "http", "url": "https://x.example/mcp"}}},
            "disabledMcpjsonServers": ["projeto"],
        }),
    );
    write(
        &env.project().join(".mcp.json"),
        &json!({"mcpServers": {"projeto": {"command": "/bin/projeto"}}}),
    );
    claude_json(
        env,
        &json!({
            "gh": {"type": "http", "url": "https://x.example/mcp"},
            "velho": {"command": "/bin/mesmo"},
            "usuario": {"command": "/bin/usuario"},
        }),
        &json!({"local": {"command": "/bin/mesmo"}}),
    );
}

fn names(params: &Value) -> Vec<&str> {
    params["mcpServers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|server| server["name"].as_str().unwrap())
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_goes_with_the_name_the_agent_gives_its_endpoint_and_the_other_names_are_denied() {
    let server = TestServer::start().await;
    let fake = agent();
    let env = Env::with_agent(&server, &fake).await;
    named_servers(&env);

    let (_, params) = turn(&env, &fake).await;

    assert_eq!(names(&params), ["gh", "local", "usuario"]);
    assert_eq!(params["mcpServers"][0]["url"], "https://x.example/mcp");
    let settings = &options(&params)["settings"];
    assert_eq!(
        settings["deniedMcpServers"],
        json!([{"serverName": "velho"}])
    );
    assert_eq!(settings["disabledMcpjsonServers"], json!(["projeto"]));
}

#[tokio::test(flavor = "multi_thread")]
async fn when_an_administrator_drops_the_lock_only_the_servers_the_agent_lacks_are_sent() {
    let server = TestServer::start().await;
    let fake = agent();
    let env = Env::with_agent(&server, &fake).await;
    named_servers(&env);
    write(
        &env.system()
            .join("Library/Application Support/ClaudeCode/managed-settings.json"),
        &json!({"permissions": {"deny": ["WebFetch"]}}),
    );

    let (_, params) = turn(&env, &fake).await;

    assert_eq!(names(&params), ["gh"]);
    let settings = &options(&params)["settings"];
    assert_eq!(
        settings["deniedMcpServers"],
        json!([{"serverName": "velho"}])
    );
    assert_eq!(settings["disabledMcpjsonServers"], json!(["projeto"]));
}

#[tokio::test(flavor = "multi_thread")]
async fn an_administrator_that_merges_the_parent_settings_keeps_the_lock_in_force() {
    let server = TestServer::start().await;
    let fake = agent();
    let env = Env::with_agent(&server, &fake).await;
    named_servers(&env);
    let dir = env.system().join("etc/claude-code/managed-settings.d");
    write(
        &dir.join("10-base.json"),
        &json!({"permissions": {"deny": ["WebFetch"]}}),
    );
    write(
        &dir.join("20-trama.json"),
        &json!({"parentSettingsBehavior": "merge"}),
    );

    let (_, params) = turn(&env, &fake).await;

    assert_eq!(names(&params), ["gh", "local", "usuario"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_managed_cache_or_a_profile_also_drops_the_lock() {
    for file in [
        "home/.claude/remote-settings.json",
        "sistema/Library/Managed Preferences/pessoa/com.anthropic.claudecode.plist",
    ] {
        let server = TestServer::start().await;
        let fake = agent();
        let env = Env::with_agent(&server, &fake).await;
        named_servers(&env);
        write(&env.dir.path().join(file), &json!({"env": {"A": "1"}}));

        let (_, params) = turn(&env, &fake).await;

        assert_eq!(names(&params), ["gh"], "{file}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn with_a_managed_mcp_config_no_server_is_sent_and_the_turn_says_why() {
    let server = TestServer::start().await;
    let fake = agent();
    let env = Env::with_agent(&server, &fake).await;
    named_servers(&env);
    let managed = env
        .system()
        .join("Library/Application Support/ClaudeCode/managed-mcp.json");
    write(&managed, &json!({"mcpServers": {}}));

    let (events, params) = turn(&env, &fake).await;

    assert_eq!(params.get("mcpServers"), None, "{params}");
    let warned: Vec<&Vec<String>> = events
        .iter()
        .filter_map(|event| match event {
            TurnEvent::McpServersLeftOut { problems } => Some(problems),
            _ => None,
        })
        .collect();
    assert_eq!(
        warned,
        [&vec![format!(
            "os servidores MCP do Trama ficaram fora do Claude Agent: o {} de administrador faz o \
             Claude Code recusar servidores de quem o embute",
            managed.display()
        )]]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_the_agent_cannot_take_is_left_out_with_a_notice() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([
        Script::handshake_with(json!({"session": {"mcp": {"stdio": {}}}}))
            .new_session("sess-1", &[model_option("default")])
            .accept_prompt()
            .idle("sess-1", "end_turn"),
    ]);
    let env = Env::with_agent(&server, &fake).await;
    instance_settings(
        &env.instance(),
        &json!({"mcp": {"servers": {"remoto": {"type": "http", "url": "https://r.example/mcp"}}}}),
    );

    let (events, params) = turn(&env, &fake).await;

    assert_eq!(params.get("mcpServers"), None, "{params}");
    assert!(
        events.contains(&TurnEvent::McpServersLeftOut {
            problems: vec![
                "o servidor MCP `remoto` ficou fora da sessão: o agente não anuncia o transporte \
                 http"
                    .to_owned()
            ],
        }),
        "{events:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_trama_hooks_and_its_choices_go_in_the_flag_layer_without_the_plugin_hooks() {
    let server = TestServer::start().await;
    let fake = agent();
    let env = Env::with_agent(&server, &fake).await;
    let guard = json!({"matcher": "Bash", "hooks": [{"type": "command", "command": "guard"}]});
    let start = json!({"hooks": [{"type": "command", "command": "start"}]});
    instance_settings(
        &env.instance(),
        &json!({
            "hooks": {"PreToolUse": [guard]},
            "allowedHttpHookUrls": ["https://a.example/*"],
            "httpHookAllowedEnvVars": ["TOKEN"],
        }),
    );
    write(
        &env.project().join(".trama/settings.json"),
        &json!({
            "hooks": {"SessionStart": [start]},
            "allowedHttpHookUrls": ["https://b.example/*", "https://a.example/*"],
            "enabledPlugins": {"desligado@loja": false},
        }),
    );
    let plugin_hooks = json!({"hooks": {"Stop": [{"hooks": [
        {"type": "command", "command": "do-plugin"},
    ]}]}});
    install(&env, "ligado@loja", &[("hooks/hooks.json", plugin_hooks)]);
    install(&env, "desligado@loja", &[]);

    let (_, params) = turn(&env, &fake).await;

    let settings = &options(&params)["settings"];
    assert_eq!(
        settings["hooks"],
        json!({"SessionStart": [start], "PreToolUse": [guard]})
    );
    assert_eq!(settings.get("disableAllHooks"), None);
    assert_eq!(
        settings["allowedHttpHookUrls"],
        json!(["https://a.example/*", "https://b.example/*"])
    );
    assert_eq!(settings["httpHookAllowedEnvVars"], json!(["TOKEN"]));
    assert_eq!(
        settings["enabledPlugins"],
        json!({"desligado@loja": false, "ligado@loja": true})
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn disable_all_hooks_of_the_trama_goes_alone_and_without_the_claude_sources_no_plugin_runs() {
    let server = TestServer::start().await;
    let fake = agent();
    let env = Env::with_agent(&server, &fake).await;
    instance_settings(
        &env.instance(),
        &json!({
            "disableAllHooks": true,
            "claude_code": {"enabled": false},
            "hooks": {"Stop": [{"hooks": [{"type": "command", "command": "fim"}]}]},
        }),
    );
    install(&env, "ligado@loja", &[]);

    let (_, params) = turn(&env, &fake).await;

    let settings = &options(&params)["settings"];
    assert_eq!(settings.get("hooks"), None);
    assert_eq!(settings["disableAllHooks"], json!(true));
    assert_eq!(settings["enabledPlugins"], json!({"ligado@loja": false}));
}

/// Uma skill em `dir`, com o `SKILL.md` mínimo.
fn skill(dir: &Path) {
    fs::create_dir_all(dir).unwrap();
    let name = dir.file_name().unwrap().to_string_lossy();
    fs::write(
        dir.join("SKILL.md"),
        format!("---\nname: {name}\ndescription: A skill {name}.\n---\nFaça {name}.\n"),
    )
    .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn the_turn_plugin_links_the_skills_the_agent_does_not_find_by_their_real_folder() {
    let server = TestServer::start().await;
    let fake = agent();
    let env = Env::with_agent(&server, &fake).await;
    let home = env.home();
    skill(&home.join(".agents/skills/pessoal"));
    skill(&home.join(".agents/skills/ligada"));
    fs::create_dir_all(home.join(".claude/skills")).unwrap();
    std::os::unix::fs::symlink(
        home.join(".agents/skills/ligada"),
        home.join(".claude/skills/ligada"),
    )
    .unwrap();
    skill(&home.join(".claude/skills/do-claude"));
    skill(&env.project().join(".trama/skills/do-projeto"));
    skill(&env.project().join(".claude/skills/do-checkout"));
    install(
        &env,
        "kit@loja",
        &[(".claude-plugin/plugin.json", json!({"name": "kit"}))],
    );
    skill(
        &env.home()
            .join(".claude/plugins/cache/loja/kit/1.0.0/skills/do-plugin"),
    );

    let (_, params) = turn(&env, &fake).await;

    let plugins = options(&params)["plugins"].as_array().unwrap();
    assert_eq!(plugins.len(), 1, "{plugins:?}");
    assert_eq!(plugins[0]["type"], "local");
    let dir = PathBuf::from(plugins[0]["path"].as_str().unwrap());
    assert!(dir.starts_with(env.instance()), "{}", dir.display());
    let manifest: Value =
        serde_json::from_slice(&fs::read(dir.join(".claude-plugin/plugin.json")).unwrap()).unwrap();
    assert_eq!(manifest["name"], "trama");
    let mut linked: Vec<(String, PathBuf)> = fs::read_dir(dir.join("skills"))
        .unwrap()
        .map(|entry| {
            let entry = entry.unwrap();
            let name = entry.file_name().to_string_lossy().into_owned();
            (name, fs::read_link(entry.path()).unwrap())
        })
        .collect();
    linked.sort();
    assert_eq!(
        linked,
        [
            (
                "do-projeto".to_owned(),
                fs::canonicalize(env.project().join(".trama/skills/do-projeto")).unwrap()
            ),
            (
                "pessoal".to_owned(),
                fs::canonicalize(home.join(".agents/skills/pessoal")).unwrap()
            ),
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn without_a_skill_the_agent_does_not_find_there_is_no_turn_plugin() {
    let server = TestServer::start().await;
    let fake = agent();
    let env = Env::with_agent(&server, &fake).await;
    skill(&env.home().join(".claude/skills/do-claude"));

    let (_, params) = turn(&env, &fake).await;

    assert_eq!(options(&params).get("plugins"), None, "{params}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_the_trama_refuses_leaves_the_agent_mcp_untouched_and_the_turn_says_why() {
    let server = TestServer::start().await;
    let fake = agent();
    let env = Env::with_agent(&server, &fake).await;
    instance_settings(
        &env.instance(),
        &json!({"mcp": {"servers": {"---": {"command": "/bin/srv"}}}}),
    );

    let (events, params) = turn(&env, &fake).await;

    assert_eq!(options(&params).get("managedSettings"), None, "{params}");
    assert_eq!(params.get("mcpServers"), None, "{params}");
    let rejected: Vec<&Vec<String>> = events
        .iter()
        .filter_map(|event| match event {
            TurnEvent::SettingsRejected { problems } => Some(problems),
            _ => None,
        })
        .collect();
    assert_eq!(rejected.len(), 1, "{events:?}");
    assert!(rejected[0][0].contains("mcp.servers.---"), "{rejected:?}");
}

/// Guarda o segredo no cofre da instância.
async fn keep(env: &Env, name: &str, value: &str) {
    env.runtime
        .secrets()
        .set(&name.parse::<SecretName>().unwrap(), value)
        .await
        .unwrap();
}

/// O aviso de um segredo sem liberação para o workspace do checkout.
fn withheld(env: &Env, name: &str, place: &str) -> String {
    format!(
        "o segredo `{name}` do cofre não está liberado para o workspace em {}, e o `${{{name}}}` \
         {place} ficou vazio; para liberar, rode `trama secret allow {name}` no workspace",
        checkout(env).display()
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn the_servers_sent_to_the_agent_carry_the_vault_secrets_released_for_their_source() {
    let server = TestServer::start().await;
    let fake = agent();
    let env = Env::with_agent(&server, &fake).await;
    keep(&env, "TRAMA_TESTE_TOKEN", "token-do-cofre").await;
    instance_settings(
        &env.instance(),
        &json!({"mcp": {"servers": {"trama": {
            "type": "http",
            "url": "https://trama.example/mcp",
            "headers": {"Authorization": "Bearer ${TRAMA_TESTE_TOKEN}"},
        }}}}),
    );
    write(
        &env.project().join(".mcp.json"),
        &json!({"mcpServers": {"projeto": {
            "command": "/bin/projeto",
            "env": {"TOKEN": "${TRAMA_TESTE_TOKEN}"},
        }}}),
    );

    let (events, params) = turn(&env, &fake).await;

    assert_eq!(
        params["mcpServers"],
        json!([
            {"type": "http", "name": "trama", "url": "https://trama.example/mcp", "headers": [
                {"name": "Authorization", "value": "Bearer token-do-cofre"},
            ]},
            {"type": "stdio", "name": "projeto", "command": "/bin/projeto",
             "env": [{"name": "TOKEN", "value": ""}]},
        ])
    );
    let file = checkout(&env).join(".mcp.json");
    let place = format!("do servidor MCP `projeto` em {}", file.display());
    assert!(
        events.contains(&TurnEvent::McpServersLeftOut {
            problems: vec![withheld(&env, "TRAMA_TESTE_TOKEN", &place)],
        }),
        "{events:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_trama_http_hook_goes_in_the_flag_layer_with_the_vault_secrets_of_its_headers() {
    let server = TestServer::start().await;
    let fake = agent();
    let env = Env::with_agent(&server, &fake).await;
    keep(&env, "TRAMA_TESTE_TOKEN", "token-do-cofre").await;
    keep(&env, "TRAMA_TESTE_FORA", "fora-do-cofre").await;
    let hook = |url: &str| {
        json!({"matcher": "Bash", "hooks": [{
            "type": "http",
            "url": url,
            "headers": {
                "Authorization": "Bearer ${TRAMA_TESTE_TOKEN}",
                "X-Fora": "$TRAMA_TESTE_FORA",
                "X-Ambiente": "$TRAMA_TESTE_AUSENTE",
            },
            "allowedEnvVars": ["TRAMA_TESTE_TOKEN", "TRAMA_TESTE_AUSENTE"],
        }]})
    };
    instance_settings(
        &env.instance(),
        &json!({"hooks": {"PreToolUse": [hook("https://instancia.example/hook")]}}),
    );
    write(
        &env.project().join(".trama/settings.json"),
        &json!({"hooks": {"PreToolUse": [hook("https://workspace.example/hook")]}}),
    );

    let (events, params) = turn(&env, &fake).await;

    let headers = |index: usize| {
        options(&params)["settings"]["hooks"]["PreToolUse"][index]["hooks"][0]["headers"].clone()
    };
    assert_eq!(
        headers(0),
        json!({
            "Authorization": "Bearer ",
            "X-Fora": "$TRAMA_TESTE_FORA",
            "X-Ambiente": "$TRAMA_TESTE_AUSENTE",
        })
    );
    assert_eq!(
        headers(1),
        json!({
            "Authorization": "Bearer token-do-cofre",
            "X-Fora": "$TRAMA_TESTE_FORA",
            "X-Ambiente": "$TRAMA_TESTE_AUSENTE",
        })
    );
    let place = "dos headers do hook `https://workspace.example/hook`";
    assert!(
        events.contains(&TurnEvent::SecretWithheld {
            warning: withheld(&env, "TRAMA_TESTE_TOKEN", place),
        }),
        "{events:?}"
    );
}
