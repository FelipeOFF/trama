//! As fontes dos servidores MCP pela API do runtime (I27, I28, I47 do grill do M4b): os
//! servidores de `mcp.servers` se somam aos do `.mcp.json` do checkout, aos do `mcpServers` do
//! `~/.claude.json`, de usuário e local, e aos dos plugins habilitados. Num nome repetido vale a
//! entrada inteira da fonte mais próxima, e um endpoint repetido conecta uma vez. O HOME do
//! runtime é temporário, com o `~/.claude.json` e o `~/.claude/plugins` montados pelo teste.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;

use std::fs;
use std::path::{Path, PathBuf};

use common::anthropic::{message_end, message_start, text_block};
use common::mcp::{FakeServer, instance_settings};
use common::{Env, Reply, TestServer, finish, tool_use_block};
use serde_json::{Value, json};
use trama_runtime::{McpEndpoint, McpServer};

fn write(file: &Path, contents: &Value) {
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, contents.to_string()).unwrap();
}

fn done() -> Reply {
    Reply::sse(
        message_start("msg_2", 10) + &text_block(0, &["Pronto."]) + &message_end("end_turn", 1),
    )
}

/// O modelo chama a tool `name` com `input` e depois termina.
fn calls(server: &TestServer, name: &str, input: &Value) {
    server.reply(Reply::sse(
        message_start("msg_1", 10)
            + &tool_use_block(0, "toolu_1", name, input)
            + &message_end("tool_use", 5),
    ));
    server.reply(done());
}

/// O resultado de tool que o request de número `index` levou ao modelo.
fn result(server: &TestServer, index: usize) -> String {
    let request = server.requests()[index].json();
    let block = &request["messages"].as_array().unwrap().last().unwrap()["content"][0];
    block["content"].as_str().unwrap().to_owned()
}

/// Um servidor stdio com este comando.
fn stdio(command: &str) -> Value {
    json!({"command": command})
}

/// O checkout pelo caminho sem symlinks que o banco guarda, como o Claude Code o chaveia no
/// `~/.claude.json`.
fn checkout(env: &Env) -> PathBuf {
    fs::canonicalize(env.project()).unwrap()
}

/// O `~/.claude.json` com os servidores de usuário e os locais do checkout.
fn claude_json(env: &Env, user: &Value, local: &Value) {
    let key = checkout(env).display().to_string();
    write(
        &env.home().join(".claude.json"),
        &json!({
            "numStartups": 3,
            "mcpServers": user,
            "projects": {key: {"mcpServers": local, "allowedTools": []}},
        }),
    );
}

/// Abre o projeto como workspace e lista os servidores dele.
async fn listed(env: &Env) -> trama_runtime::McpList {
    env.runtime.open_workspace(env.project()).await.unwrap();
    env.runtime.mcp_servers(env.project()).await.unwrap()
}

/// O nome, a fonte e o comando de cada servidor.
fn summary(servers: &[McpServer]) -> Vec<(String, &'static str, String)> {
    servers
        .iter()
        .map(|server| {
            let endpoint = match &server.endpoint {
                McpEndpoint::Stdio { command, .. } => command.clone(),
                McpEndpoint::Http { url, .. } => url.clone(),
            };
            (server.name.clone(), server.origin.as_str(), endpoint)
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_servers_of_every_source_join_from_the_closest_to_the_farthest() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    instance_settings(
        &env.instance(),
        &json!({"mcp": {"servers": {"instancia": stdio("i")}}}),
    );
    write(
        &env.project().join(".trama/settings.json"),
        &json!({"mcp": {"servers": {"workspace": stdio("w")}}}),
    );
    write(
        &env.project().join(".mcp.json"),
        &json!({"mcpServers": {"projeto": stdio("p")}}),
    );
    claude_json(
        &env,
        &json!({"usuario": {"type": "http", "url": "https://u.example/mcp"}}),
        &json!({"local": stdio("l")}),
    );

    let list = listed(&env).await;

    assert_eq!(list.problems, Vec::<String>::new());
    assert_eq!(
        summary(&list.servers),
        [
            ("workspace".to_owned(), "workspace", "w".to_owned()),
            ("instancia".to_owned(), "instance", "i".to_owned()),
            ("local".to_owned(), "claude_local", "l".to_owned()),
            ("projeto".to_owned(), "claude_project", "p".to_owned()),
            (
                "usuario".to_owned(),
                "claude_user",
                "https://u.example/mcp".to_owned()
            ),
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_repeated_name_keeps_the_whole_entry_of_the_closest_source() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    write(
        &env.project().join(".mcp.json"),
        &json!({"mcpServers": {
            "x": {"command": "projeto", "env": {"DO_PROJETO": "1"}},
            "y": stdio("y-projeto"),
        }}),
    );
    claude_json(
        &env,
        &json!({"x": stdio("usuario"), "y": stdio("y-usuario"), "z": stdio("z-usuario")}),
        &json!({"x": {"type": "http", "url": "https://local.example/mcp"}}),
    );
    instance_settings(
        &env.instance(),
        &json!({"mcp": {"servers": {"z": stdio("z-trama")}}}),
    );

    let list = listed(&env).await;

    assert_eq!(
        summary(&list.servers),
        [
            ("z".to_owned(), "instance", "z-trama".to_owned()),
            (
                "x".to_owned(),
                "claude_local",
                "https://local.example/mcp".to_owned()
            ),
            ("y".to_owned(), "claude_project", "y-projeto".to_owned()),
        ]
    );
    assert_eq!(
        list.servers[1].endpoint,
        McpEndpoint::Http {
            url: "https://local.example/mcp".to_owned(),
            headers: trama_runtime::McpHeaders::new(),
        }
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn two_names_for_the_same_endpoint_are_one_server_with_the_name_of_the_closest_source() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    instance_settings(
        &env.instance(),
        &json!({"mcp": {"servers": {
            "perto": {"type": "http", "url": "https://Exemplo.com:443/mcp/"},
            "comando": {"command": "srv", "args": ["--a"]},
        }}}),
    );
    write(
        &env.project().join(".mcp.json"),
        &json!({"mcpServers": {
            "longe": {"url": "https://exemplo.com/mcp"},
            "outro": {"command": "srv", "args": ["--a"], "env": {"X": "1"}},
            "diferente": {"command": "srv", "args": ["--b"]},
        }}),
    );

    let list = listed(&env).await;

    let named: Vec<(&str, Vec<&str>)> = list
        .servers
        .iter()
        .map(|server| {
            let aliases = server.aliases.iter().map(String::as_str).collect();
            (server.name.as_str(), aliases)
        })
        .collect();
    assert_eq!(
        named,
        [
            ("comando", vec!["outro"]),
            ("perto", vec!["longe"]),
            ("diferente", vec![]),
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_repeated_endpoint_starts_one_process_with_the_closest_name() {
    let server = TestServer::start().await;
    calls(&server, "search_mcp_tools", &json!({"query": ""}));
    let env = Env::new(&server).await;
    let fake = FakeServer::new().tool("echo", "Echoes.", json!({"type": "object"}));
    instance_settings(
        &env.instance(),
        &json!({"mcp": {"servers": {"fake": fake.entry()}}}),
    );
    write(
        &env.project().join(".mcp.json"),
        &json!({"mcpServers": {"copia": fake.entry()}}),
    );

    finish(env.start("Busque").await).await;

    let content = result(&server, 1);
    assert!(content.contains("### `fake__echo`"), "{content}");
    assert!(!content.contains("copia"), "{content}");
    assert_eq!(fake.launches().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_disabled_mcpjson_servers_leave_out_only_the_servers_of_the_project_file() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    write(
        &env.project().join(".mcp.json"),
        &json!({"mcpServers": {"a": stdio("a"), "b": stdio("b"), "c": stdio("c")}}),
    );
    write(
        &env.project().join(".claude/settings.local.json"),
        &json!({"disabledMcpjsonServers": ["a"], "enabledMcpjsonServers": ["a", "b"]}),
    );
    write(
        &env.project().join(".trama/settings.json"),
        &json!({"disabledMcpjsonServers": ["b"]}),
    );
    claude_json(&env, &json!({"a": stdio("a-usuario")}), &json!({}));

    let list = listed(&env).await;

    assert_eq!(
        summary(&list.servers),
        [
            ("c".to_owned(), "claude_project", "c".to_owned()),
            ("a".to_owned(), "claude_user", "a-usuario".to_owned()),
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn with_the_claude_code_sources_off_only_the_servers_of_trama_count() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    instance_settings(
        &env.instance(),
        &json!({
            "claude_code": {"enabled": false},
            "mcp": {"servers": {"trama": stdio("t")}},
        }),
    );
    write(
        &env.project().join(".mcp.json"),
        &json!({"mcpServers": {"projeto": stdio("p")}}),
    );
    claude_json(&env, &json!({"usuario": stdio("u")}), &json!({}));

    let list = listed(&env).await;

    assert_eq!(
        summary(&list.servers),
        [("trama".to_owned(), "instance", "t".to_owned())]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn what_is_wrong_in_the_claude_code_files_is_left_out_with_a_problem() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    fs::write(env.project().join(".mcp.json"), "{ não é json").unwrap();
    claude_json(
        &env,
        &json!({
            "velho": {"type": "sse", "url": "https://velho.example/sse"},
            "vazio": {},
            "bom": stdio("bom"),
            "a_b": stdio("2"),
        }),
        &json!({}),
    );
    instance_settings(
        &env.instance(),
        &json!({"mcp": {"servers": {"a.b": stdio("1")}}}),
    );

    let list = listed(&env).await;

    let user = env.home().join(".claude.json");
    let project = checkout(&env).join(".mcp.json");
    assert_eq!(
        summary(&list.servers),
        [
            ("a.b".to_owned(), "instance", "1".to_owned()),
            ("bom".to_owned(), "claude_user", "bom".to_owned()),
        ]
    );
    let problems = list.problems.join("\n");
    assert!(
        problems.contains(&format!(
            "o arquivo do Claude Code {} não vale e fica de fora: não é um JSON válido",
            project.display()
        )),
        "{problems}"
    );
    for expected in [
        format!(
            "o servidor MCP `velho` em {} fica de fora: o transporte SSE, que o MCP deixou de \
             usar, não é falado pelo Trama; use `http`",
            user.display()
        ),
        format!(
            "o servidor MCP `vazio` em {} fica de fora: falta o `command` de um servidor stdio \
             ou o `url` de um servidor http",
            user.display()
        ),
        format!(
            "o servidor MCP `a_b` em {} fica de fora: o id das tools dele é o mesmo de outro \
             servidor, cujo nome só difere em caracteres fora de letras, números, `-` e `_`",
            user.display()
        ),
    ] {
        assert!(list.problems.contains(&expected), "{problems}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_entry_of_the_closest_source_keeps_its_name_from_the_farther_ones() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    instance_settings(
        &env.instance(),
        &json!({"mcp": {"servers": {"docs": {"type": "sse", "url": "https://docs.example/sse"}}}}),
    );
    write(
        &env.project().join(".mcp.json"),
        &json!({"mcpServers": {"docs": stdio("docs-projeto"), "vazio": {}}}),
    );
    claude_json(
        &env,
        &json!({
            "docs": stdio("docs-usuario"),
            "ws": stdio("ws-usuario"),
            "vazio": stdio("vazio-usuario"),
            "bom": stdio("bom"),
        }),
        &json!({"ws": {"type": "ws", "url": "wss://ws.example/mcp"}}),
    );

    let list = listed(&env).await;

    assert_eq!(
        summary(&list.servers),
        [("bom".to_owned(), "claude_user", "bom".to_owned())]
    );
    for (name, file, reason) in [
        (
            "docs",
            env.instance().join("settings.json"),
            "o transporte SSE, que o MCP deixou de usar, não é falado pelo Trama; use `http`",
        ),
        (
            "ws",
            env.home().join(".claude.json"),
            "o transporte WebSocket não é falado pelo Trama",
        ),
        (
            "vazio",
            checkout(&env).join(".mcp.json"),
            "falta o `command` de um servidor stdio ou o `url` de um servidor http",
        ),
    ] {
        let expected = format!(
            "o servidor MCP `{name}` em {} fica de fora: {reason}",
            file.display()
        );
        assert!(list.problems.contains(&expected), "{:?}", list.problems);
    }
}

/// Instala o plugin `id` (`nome@marketplace`) no cache, com os arquivos dados, e o registra no
/// escopo do usuário. Devolve a raiz.
fn install(env: &Env, id: &str, files: &[(&str, Value)]) -> PathBuf {
    let plugins = env.home().join(".claude/plugins");
    let (name, marketplace) = id.split_once('@').unwrap();
    let root = plugins
        .join("cache")
        .join(marketplace)
        .join(name)
        .join("1.0.0");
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

#[tokio::test(flavor = "multi_thread")]
async fn a_server_of_an_enabled_plugin_connects_with_the_plugin_folders() {
    let server = TestServer::start().await;
    calls(&server, "search_mcp_tools", &json!({"query": ""}));
    let env = Env::new(&server).await;
    let fake = FakeServer::new().tool("echo", "Echoes.", json!({"type": "object"}));
    let mut entry = fake.entry();
    entry["env"]["PASTA"] = json!("${CLAUDE_PLUGIN_ROOT}/dados");
    let root = install(
        &env,
        "kit@loja",
        &[
            (".claude-plugin/plugin.json", json!({"name": "kit"})),
            (".mcp.json", json!({"mcpServers": {"extra": entry}})),
        ],
    );
    install(
        &env,
        "desligado@loja",
        &[(".mcp.json", json!({"outro": stdio("outro")}))],
    );
    write(
        &env.home().join(".claude/settings.json"),
        &json!({"enabledPlugins": {"desligado@loja": false}}),
    );

    finish(env.start("Busque").await).await;

    let content = result(&server, 1);
    assert!(
        content.contains("## Server `plugin:kit:extra`\n\n### `plugin_kit_extra__echo`"),
        "{content}"
    );
    let launched = &fake.launches()[0];
    assert_eq!(
        launched["env"]["CLAUDE_PLUGIN_ROOT"],
        root.display().to_string()
    );
    assert_eq!(
        launched["env"]["PASTA"],
        format!("{}/dados", root.display())
    );
    let list = env.runtime.mcp_servers(env.project()).await.unwrap();
    assert_eq!(
        list.servers
            .iter()
            .map(|server| server.name.as_str())
            .collect::<Vec<_>>(),
        ["plugin:kit:extra"]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reference_to_a_plugin_server_matches_the_longest_known_name() {
    let server = TestServer::start().await;
    server.reply(done());
    let env = Env::new(&server).await;
    let fake = FakeServer::new().resource("file:///notas.md", "text/markdown", "Comprar pão.");
    install(
        &env,
        "kit@loja",
        &[
            (".claude-plugin/plugin.json", json!({"name": "kit"})),
            (".mcp.json", json!({"mcpServers": {"extra": fake.entry()}})),
        ],
    );

    finish(env.start("Resuma @plugin:kit:extra:file:///notas.md").await).await;

    assert_eq!(fake.reads(), [json!({"uri": "file:///notas.md"})]);
    let request = server.requests()[0].json();
    let prompt = request["messages"][0]["content"].to_string();
    assert!(prompt.contains("Comprar pão."), "{prompt}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reference_by_the_other_name_of_an_endpoint_reads_the_resource() {
    let server = TestServer::start().await;
    server.reply(done());
    let env = Env::new(&server).await;
    let fake = FakeServer::new().resource("file:///notas.md", "text/markdown", "Comprar pão.");
    instance_settings(
        &env.instance(),
        &json!({"mcp": {"servers": {"fake": fake.entry()}}}),
    );
    write(
        &env.project().join(".mcp.json"),
        &json!({"mcpServers": {"copia": fake.entry()}}),
    );

    finish(env.start("Resuma @copia:file:///notas.md").await).await;

    let request = server.requests()[0].json();
    let attached = request["messages"][0]["content"][1]["text"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(attached.contains("Comprar pão."), "{attached}");
    assert_eq!(fake.reads(), [json!({"uri": "file:///notas.md"})]);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_plugin_folders_go_into_every_text_of_the_declaration_of_its_servers() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let root = install(
        &env,
        "kit@loja",
        &[(
            ".mcp.json",
            json!({
                "local": {"command": "${CLAUDE_PLUGIN_ROOT}/bin/srv", "timeout": 5000},
                "remoto": {"url": "http://127.0.0.1:9/${CLAUDE_PLUGIN_DATA}"},
            }),
        )],
    );

    let list = listed(&env).await;

    let local = &list.servers[0];
    assert_eq!(local.name, "plugin:kit:local");
    assert_eq!(local.origin.as_str(), "plugin");
    assert_eq!(local.origin.file(), &root);
    let McpEndpoint::Stdio {
        command, env: vars, ..
    } = &local.endpoint
    else {
        panic!("{local:?}");
    };
    assert_eq!(command, &format!("{}/bin/srv", root.display()));
    assert_eq!(vars["CLAUDE_PLUGIN_ROOT"], root.display().to_string());
    let data = env.home().join(".claude/plugins/data/kit-loja");
    assert_eq!(
        list.servers[1].endpoint,
        McpEndpoint::Http {
            url: format!("http://127.0.0.1:9/{}", data.display()),
            headers: trama_runtime::McpHeaders::new(),
        }
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_mcp_servers_key_that_is_not_an_object_is_left_out_with_a_problem() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    write(
        &env.project().join(".mcp.json"),
        &json!({"mcpServers": [1]}),
    );

    let list = listed(&env).await;

    assert!(list.servers.is_empty());
    assert_eq!(
        list.problems,
        [format!(
            "o `mcpServers` em {} não vale e fica de fora: precisa ser um objeto",
            checkout(&env).join(".mcp.json").display()
        )]
    );
}
