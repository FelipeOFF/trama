//! O `${NOME}` dos servidores MCP pela API do runtime (I51, I55, I56 do grill do M4b): no `url`,
//! nos `headers`, no `command`, nos `args` e no `env`, ele busca primeiro no ambiente e depois no
//! cofre. Nas settings da instância e nos arquivos pessoais, um segredo do cofre expande sempre;
//! nas fontes do workspace e do projeto, só liberado para o workspace. O ambiente é o das opções
//! do runtime, e o cofre usa a chave na memória do teste.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::Path;

use common::mcp::instance_settings;
use common::{Env, TestServer, without_agent};
use serde_json::{Value, json};
use trama_runtime::secrets::SecretName;
use trama_runtime::{McpEndpoint, McpHeaders, McpList};

fn write(file: &Path, contents: &Value) {
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, contents.to_string()).unwrap();
}

/// Uma instância cujo ambiente tem só estas variáveis.
async fn with_env(server: &TestServer, vars: &[(&str, &str)]) -> Env {
    let vars: HashMap<String, String> = vars
        .iter()
        .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
        .collect();
    Env::with(server, move |options| {
        options.with_env(without_agent(move |name| vars.get(name).cloned()))
    })
    .await
}

/// Abre o projeto como workspace e lista os servidores dele.
async fn listed(env: &Env) -> McpList {
    env.runtime.open_workspace(env.project()).await.unwrap();
    env.runtime.mcp_servers(env.project()).await.unwrap()
}

/// O endpoint do servidor com este nome.
fn endpoint(list: &McpList, name: &str) -> McpEndpoint {
    list.named(name)
        .unwrap_or_else(|| panic!("o servidor `{name}` não está na lista: {list:?}"))
        .endpoint
        .clone()
}

/// Guarda o segredo no cofre da instância.
async fn keep(env: &Env, name: &str, value: &str) {
    env.runtime
        .secrets()
        .set(&name.parse::<SecretName>().unwrap(), value)
        .await
        .unwrap();
}

/// O `~/.claude.json` com os servidores de usuário e os locais do checkout.
fn claude_json(env: &Env, user: &Value, local: &Value) {
    let key = fs::canonicalize(env.project())
        .unwrap()
        .display()
        .to_string();
    write(
        &env.home().join(".claude.json"),
        &json!({"mcpServers": user, "projects": {key: {"mcpServers": local}}}),
    );
}

fn texts(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
        .collect()
}

fn stdio(command: &str, args: &[&str], env: &[(&str, &str)]) -> McpEndpoint {
    McpEndpoint::Stdio {
        command: command.to_owned(),
        args: args.iter().map(|arg| (*arg).to_owned()).collect(),
        env: texts(env),
    }
}

fn http(url: &str, headers: &[(&str, &str)]) -> McpEndpoint {
    McpEndpoint::Http {
        url: url.to_owned(),
        headers: headers
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect::<McpHeaders>(),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_variable_of_the_environment_expands_in_every_field_of_a_server() {
    let server = TestServer::start().await;
    let env = with_env(
        &server,
        &[
            ("BIN", "/opt/mcp"),
            ("TOKEN", "abc-123"),
            ("HOST", "mcp.example"),
        ],
    )
    .await;
    instance_settings(
        &env.instance(),
        &json!({"mcp": {"servers": {
            "local": {
                "command": "${BIN}/server",
                "args": ["--token=${TOKEN}", "--modo=${MODO:-rapido}", "$TOKEN"],
                "env": {"API_TOKEN": "${TOKEN}", "VAZIO": "${VAZIO:-}"},
            },
            "remoto": {
                "type": "http",
                "url": "https://${HOST}/mcp",
                "headers": {"Authorization": "Bearer ${TOKEN}"},
            },
        }}}),
    );

    let list = listed(&env).await;

    assert_eq!(list.problems, Vec::<String>::new());
    assert_eq!(
        endpoint(&list, "local"),
        stdio(
            "/opt/mcp/server",
            &["--token=abc-123", "--modo=rapido", "$TOKEN"],
            &[("API_TOKEN", "abc-123"), ("VAZIO", "")],
        )
    );
    assert_eq!(
        endpoint(&list, "remoto"),
        http(
            "https://mcp.example/mcp",
            &[("Authorization", "Bearer abc-123")]
        )
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_name_without_a_value_stays_as_it_is_and_a_provider_key_never_comes_from_the_environment()
{
    let server = TestServer::start().await;
    let env = with_env(&server, &[("ANTHROPIC_API_KEY", "sk-ant-do-ambiente")]).await;
    instance_settings(
        &env.instance(),
        &json!({"mcp": {"servers": {"remoto": {
            "url": "https://mcp.example/mcp",
            "headers": {"X-Key": "${ANTHROPIC_API_KEY}", "X-Falta": "a${FALTA}b"},
        }}}}),
    );

    let list = listed(&env).await;

    assert_eq!(
        endpoint(&list, "remoto"),
        http(
            "https://mcp.example/mcp",
            &[("X-Key", "${ANTHROPIC_API_KEY}"), ("X-Falta", "a${FALTA}b")]
        )
    );
    let settings = env.instance().join("settings.json");
    assert_eq!(
        list.problems,
        [
            format!(
                "o `${{ANTHROPIC_API_KEY}}` do servidor MCP `remoto` em {} fica como está: \
                 `ANTHROPIC_API_KEY` guarda a credencial de um provider, que um servidor MCP só \
                 recebe do cofre",
                settings.display()
            ),
            format!(
                "o `${{FALTA}}` do servidor MCP `remoto` em {} fica como está: `FALTA` não está \
                 no ambiente nem no cofre",
                settings.display()
            ),
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_vault_secret_expands_in_the_personal_sources_and_the_environment_passes_ahead() {
    let server = TestServer::start().await;
    let env = with_env(&server, &[("SOBRE", "do-ambiente")]).await;
    keep(&env, "GITHUB_TOKEN", "ghp_do_cofre").await;
    keep(&env, "SOBRE", "do-cofre").await;
    instance_settings(
        &env.instance(),
        &json!({"mcp": {"servers": {"instancia": {
            "url": "https://i.example/mcp",
            "headers": {"Authorization": "Bearer ${GITHUB_TOKEN}", "X-Sobre": "${SOBRE}"},
        }}}}),
    );
    claude_json(
        &env,
        &json!({"usuario": {"command": "srv", "env": {"TOKEN": "${GITHUB_TOKEN}"}}}),
        &json!({"local": {"command": "srv-local", "args": ["${GITHUB_TOKEN}"]}}),
    );

    let list = listed(&env).await;

    assert_eq!(list.problems, Vec::<String>::new());
    assert_eq!(
        endpoint(&list, "instancia"),
        http(
            "https://i.example/mcp",
            &[
                ("Authorization", "Bearer ghp_do_cofre"),
                ("X-Sobre", "do-ambiente")
            ]
        )
    );
    assert_eq!(
        endpoint(&list, "usuario"),
        stdio("srv", &[], &[("TOKEN", "ghp_do_cofre")])
    );
    assert_eq!(
        endpoint(&list, "local"),
        stdio("srv-local", &["ghp_do_cofre"], &[])
    );
}

/// As settings da instância com o segredo liberado para estes workspaces.
fn release(env: &Env, name: &str, workspaces: &[&str]) {
    instance_settings(
        &env.instance(),
        &json!({"secrets": {name: {"workspaces": workspaces}}}),
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_vault_secret_in_the_sources_of_the_checkout_expands_only_released_for_the_workspace() {
    let server = TestServer::start().await;
    let env = with_env(&server, &[]).await;
    keep(&env, "GITHUB_TOKEN", "ghp_do_cofre").await;
    write(
        &env.project().join(".trama/settings.json"),
        &json!({"mcp": {"servers": {"workspace": {
            "url": "https://w.example/mcp",
            "headers": {"Authorization": "Bearer ${GITHUB_TOKEN}"},
        }}}}),
    );
    write(
        &env.project().join(".mcp.json"),
        &json!({"mcpServers": {"projeto": {
            "command": "srv",
            "env": {"TOKEN": "${GITHUB_TOKEN:-padrao}"},
        }}}),
    );
    let root = fs::canonicalize(env.project()).unwrap();
    release(&env, "GITHUB_TOKEN", &["/outro/workspace"]);

    let withheld = listed(&env).await;

    assert_eq!(
        endpoint(&withheld, "workspace"),
        http("https://w.example/mcp", &[("Authorization", "Bearer ")])
    );
    assert_eq!(
        endpoint(&withheld, "projeto"),
        stdio("srv", &[], &[("TOKEN", "")])
    );
    let warning = |server: &str, file: &Path| {
        format!(
            "o segredo `GITHUB_TOKEN` do cofre não está liberado para o workspace em {}, e o \
             `${{GITHUB_TOKEN}}` do servidor MCP `{server}` em {} ficou vazio; para liberar, rode \
             `trama secret allow GITHUB_TOKEN` no workspace",
            root.display(),
            file.display()
        )
    };
    assert_eq!(
        withheld.problems,
        [
            warning("workspace", &root.join(".trama/settings.json")),
            warning("projeto", &root.join(".mcp.json")),
        ]
    );

    release(&env, "GITHUB_TOKEN", &[&root.display().to_string()]);

    let released = listed(&env).await;

    assert_eq!(released.problems, Vec::<String>::new());
    assert_eq!(
        endpoint(&released, "workspace"),
        http(
            "https://w.example/mcp",
            &[("Authorization", "Bearer ghp_do_cofre")]
        )
    );
    assert_eq!(
        endpoint(&released, "projeto"),
        stdio("srv", &[], &[("TOKEN", "ghp_do_cofre")])
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_secret_released_by_the_id_of_the_workspace_expands_and_the_environment_needs_no_release()
{
    let server = TestServer::start().await;
    let env = with_env(&server, &[("DO_AMBIENTE", "valor-do-ambiente")]).await;
    keep(&env, "NPM_TOKEN", "npm_do_cofre").await;
    write(
        &env.project().join(".mcp.json"),
        &json!({"mcpServers": {"projeto": {
            "command": "srv",
            "args": ["${NPM_TOKEN}", "${DO_AMBIENTE}"],
        }}}),
    );
    let opened = env.runtime.open_workspace(env.project()).await.unwrap();
    release(
        &env,
        "NPM_TOKEN",
        &[&opened.opened.workspace.id.to_string()],
    );

    let list = listed(&env).await;

    assert_eq!(list.problems, Vec::<String>::new());
    assert_eq!(
        endpoint(&list, "projeto"),
        stdio("srv", &["npm_do_cofre", "valor-do-ambiente"], &[])
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn allowing_a_secret_releases_it_for_the_workspace_of_the_directory_once() {
    let server = TestServer::start().await;
    let env = with_env(&server, &[]).await;
    keep(&env, "GITHUB_TOKEN", "ghp_do_cofre").await;
    write(
        &env.project().join(".mcp.json"),
        &json!({"mcpServers": {"projeto": {"command": "srv", "args": ["${GITHUB_TOKEN}"]}}}),
    );
    instance_settings(
        &env.instance(),
        &json!({"secrets": {"GITHUB_TOKEN": {"description": "O token do GitHub."}}}),
    );
    env.runtime.open_workspace(env.project()).await.unwrap();
    fs::create_dir(env.project().join("sub")).unwrap();
    let name: SecretName = "GITHUB_TOKEN".parse().unwrap();

    let root = env
        .runtime
        .allow_secret(env.project().join("sub"), &name)
        .await
        .unwrap();
    env.runtime
        .allow_secret(env.project(), &name)
        .await
        .unwrap();

    assert_eq!(root, fs::canonicalize(env.project()).unwrap());
    let settings: Value =
        serde_json::from_slice(&fs::read(env.instance().join("settings.json")).unwrap()).unwrap();
    assert_eq!(
        settings["secrets"]["GITHUB_TOKEN"],
        json!({
            "description": "O token do GitHub.",
            "workspaces": [root.display().to_string()],
        })
    );
    let list = listed(&env).await;
    assert_eq!(list.problems, Vec::<String>::new());
    assert_eq!(
        endpoint(&list, "projeto"),
        stdio("srv", &["ghp_do_cofre"], &[])
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn allowing_a_secret_outside_a_workspace_is_refused() {
    let server = TestServer::start().await;
    let env = with_env(&server, &[]).await;
    let name: SecretName = "GITHUB_TOKEN".parse().unwrap();

    let refused = env
        .runtime
        .allow_secret(env.project(), &name)
        .await
        .unwrap_err();

    assert!(refused.is_usage());
    assert_eq!(
        refused.to_string(),
        format!(
            "{} não está num workspace; libere o segredo GITHUB_TOKEN de dentro do workspace em \
             que ele vale",
            env.project().display()
        )
    );
    assert!(!env.instance().join("settings.json").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_1password_reference_is_read_once_until_the_vault_refreshes_its_values() {
    let server = TestServer::start().await;
    let bin = tempfile::tempdir().unwrap();
    let script = bin.path().join("op");
    fs::write(
        &script,
        "#!/bin/sh\necho \"$3\" >> \"$(dirname \"$0\")/calls\"\nprintf 'do-1password-123'\n",
    )
    .unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let path = bin.path().display().to_string();
    let env = with_env(&server, &[("PATH", &path)]).await;
    keep(&env, "OP_TOKEN", "op://Dev/Servidor/token").await;
    instance_settings(
        &env.instance(),
        &json!({"mcp": {"servers": {"remoto": {
            "url": "https://mcp.example/mcp",
            "headers": {"Authorization": "Bearer ${OP_TOKEN}", "X-De-Novo": "${OP_TOKEN}"},
        }}}}),
    );
    let calls = || fs::read_to_string(bin.path().join("calls")).unwrap();

    let first = listed(&env).await;
    let second = listed(&env).await;

    for list in [&first, &second] {
        assert_eq!(
            endpoint(list, "remoto"),
            http(
                "https://mcp.example/mcp",
                &[
                    ("Authorization", "Bearer do-1password-123"),
                    ("X-De-Novo", "do-1password-123"),
                ]
            )
        );
    }
    assert_eq!(calls(), "op://Dev/Servidor/token\n");

    env.runtime.secrets().refresh().await.unwrap();
    listed(&env).await;

    assert_eq!(
        calls(),
        "op://Dev/Servidor/token\nop://Dev/Servidor/token\n"
    );
}

/// Uma pasta de `PATH` com um `op` que falha com este stderr, ou sem `op` nenhum.
fn op_bin(failure: Option<&str>) -> tempfile::TempDir {
    use std::os::unix::fs::PermissionsExt;
    let bin = tempfile::tempdir().unwrap();
    if let Some(stderr) = failure {
        let script = bin.path().join("op");
        fs::write(&script, format!("#!/bin/sh\necho '{stderr}' >&2\nexit 1\n")).unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    }
    bin
}

#[tokio::test(flavor = "multi_thread")]
async fn a_secret_the_vault_cannot_read_leaves_the_name_empty_with_the_reason_even_with_a_default()
{
    for (failure, reason) in [
        (
            None,
            "o segredo OP_TOKEN aponta para o 1Password, mas o `op` não está no PATH: instale o \
             1Password CLI ou guarde o valor com `trama secret set OP_TOKEN`",
        ),
        (
            Some("conta bloqueada"),
            "o `op read` do segredo OP_TOKEN falhou: saiu com 1: conta bloqueada",
        ),
    ] {
        let server = TestServer::start().await;
        let bin = op_bin(failure);
        let path = bin.path().display().to_string();
        let env = with_env(&server, &[("PATH", &path)]).await;
        keep(&env, "OP_TOKEN", "op://Dev/Servidor/token").await;
        instance_settings(
            &env.instance(),
            &json!({"mcp": {"servers": {
                "remoto": {
                    "url": "https://mcp.example/mcp",
                    "headers": {
                        "Authorization": "Bearer ${OP_TOKEN}",
                        "X-Padrao": "${OP_TOKEN:-anonimo}",
                    },
                },
                "local": {"command": "mcp", "env": {"TOKEN": "${OP_TOKEN:-anonimo}"}},
            }}}),
        );

        let list = listed(&env).await;

        assert_eq!(
            endpoint(&list, "remoto"),
            http(
                "https://mcp.example/mcp",
                &[("Authorization", "Bearer "), ("X-Padrao", "")]
            )
        );
        assert_eq!(
            endpoint(&list, "local"),
            stdio("mcp", &[], &[("TOKEN", "")])
        );
        let settings = env.instance().join("settings.json");
        let problems: Vec<String> = ["local", "remoto"]
            .iter()
            .map(|server| {
                format!(
                    "o `${{OP_TOKEN}}` do servidor MCP `{server}` em {} ficou vazio: {reason}",
                    settings.display()
                )
            })
            .collect();
        let mut listed_problems = list.problems.clone();
        listed_problems.sort();
        assert_eq!(listed_problems, problems);
    }
}
