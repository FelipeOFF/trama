#![cfg(test)]

//! O spike #78 com o Claude Agent real (`claude-agent-acp`), sem conta: o mecanismo da I49 e da
//! I60 (`docs/research/m4b-spike-acp.md`). Desligado por padrão.
//!
//! ```sh
//! TRAMA_SPIKE_CLAUDE_ACP=/caminho/absoluto/claude-agent-acp \
//! TRAMA_SPIKE_NODE=/caminho/absoluto/node \
//!     cargo test -p trama-acp --test integration -- --ignored --test-threads 2 spike_claude::
//! ```
//!
//! Sem `TRAMA_SPIKE_CLAUDE_ACP`, cada teste avisa e passa sem subir o agente. O agente sobe com o
//! HOME do laboratório, sem chave de provider, com o keychain falso e com o proxy que só deixa
//! passar `127.0.0.1`. Sem login, o turno termina em "Authentication required", mas os hooks de
//! início e de prompt e as conexões MCP acontecem antes disso.

use crate::spike;

use std::fmt::Write as _;
use std::path::Path;
use std::time::Duration;

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use spike::{CLAUDE_ENV, Lab, McpHttp, Peer, Proxy, executable, launch};

/// Sobe o agente, abre a sessão com estes servidores e opções e manda um prompt.
async fn turn(lab: &Lab, proxy: &Proxy, agent: &Path, servers: Value, options: Value) -> Peer {
    let mut env = lab.environment(proxy);
    for (key, value) in [
        (
            "CLAUDE_SECURESTORAGE_CONFIG_DIR",
            lab.home().join(".claude").display().to_string(),
        ),
        ("DISABLE_AUTOUPDATER", "1".to_owned()),
        ("DISABLE_TELEMETRY", "1".to_owned()),
        ("DISABLE_ERROR_REPORTING", "1".to_owned()),
        ("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1".to_owned()),
    ] {
        env.insert(key.to_owned(), value);
    }
    let (program, args) = launch(agent, &[]);
    let mut peer = Peer::spawn(&program, &args, &env, &lab.checkout());
    peer.ok(
        "initialize",
        json!({
            "protocolVersion": 2,
            "info": {"name": "trama", "version": "0.0.0-spike", "title": "Trama"},
            "capabilities": {"auth": {"terminal": {}}, "elicitation": {"form": {}, "url": {}}},
        }),
    )
    .await;
    let session = peer
        .ok(
            "session/new",
            json!({
                "cwd": lab.checkout(),
                "mcpServers": servers,
                "_meta": {"claudeCode": {"options": options}},
            }),
        )
        .await;
    peer.ok(
        "session/prompt",
        json!({"sessionId": session["sessionId"], "prompt": [{"type": "text", "text": "say hi"}]}),
    )
    .await;
    assert!(
        peer.wait_idle(Duration::from_secs(90)).await,
        "a sessão não voltou a idle"
    );
    peer
}

fn command_hook(lab: &Lab, label: &str) -> Value {
    json!({"type": "command", "command": lab.hook(label)})
}

fn group(hooks: Vec<Value>) -> Value {
    json!([{"hooks": hooks}])
}

/// Os hooks de `~/.claude/settings.json`: `same` e `file_only` nos dois eventos, e as cópias
/// `same_timeout` e `same_matcher`, que a camada de flag repete com outro `timeout` e outro
/// `matcher`.
fn user_hooks(lab: &Lab) {
    let hooks = vec![
        command_hook(lab, "same"),
        command_hook(lab, "file_only"),
        command_hook(lab, "same_timeout"),
        command_hook(lab, "same_matcher"),
    ];
    lab.json(
        "home/.claude/settings.json",
        &json!({"hooks": {
            "SessionStart": [{"matcher": "startup", "hooks": hooks}],
            "UserPromptSubmit": group(hooks),
        }}),
    );
}

/// Os hooks da camada de flag (`_meta.claudeCode.options.settings.hooks`).
fn flag_hooks(lab: &Lab) -> Value {
    let mut timeout = command_hook(lab, "same_timeout");
    timeout["timeout"] = json!(30);
    let groups = json!([
        {"hooks": [command_hook(lab, "same"), command_hook(lab, "flag_only"), timeout]},
        {"matcher": "*", "hooks": [command_hook(lab, "same_matcher")]},
    ]);
    json!({"SessionStart": groups, "UserPromptSubmit": groups})
}

fn counts(lab: &Lab, event: &str) -> Vec<(String, usize)> {
    lab.hook_counts()
        .into_iter()
        .filter(|((name, _), _)| name == event)
        .map(|((_, label), count)| (label, count))
        .collect()
}

fn pairs(entries: &[(&str, usize)]) -> Vec<(String, usize)> {
    entries
        .iter()
        .map(|(label, count)| ((*label).to_owned(), *count))
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "sobe o claude-agent-acp real sem conta; rode com TRAMA_SPIKE_CLAUDE_ACP e --ignored"]
async fn a_hook_in_the_flag_layer_and_in_the_user_file_runs_once() {
    let Some(agent) = executable(CLAUDE_ENV) else {
        return;
    };
    let lab = Lab::new();
    let proxy = Proxy::start().await;
    user_hooks(&lab);
    let options = json!({"settings": {"hooks": flag_hooks(&lab)}});

    turn(&lab, &proxy, &agent, json!([]), options)
        .await
        .close()
        .await;

    lab.assert_isolated();
    let once = pairs(&[
        ("file_only", 1),
        ("flag_only", 1),
        ("same", 1),
        ("same_matcher", 1),
        ("same_timeout", 1),
    ]);
    assert_eq!(counts(&lab, "SessionStart"), once);
    assert_eq!(counts(&lab, "UserPromptSubmit"), once);
    assert_eq!(proxy.refused(), Vec::<String>::new());
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "sobe o claude-agent-acp real sem conta; rode com TRAMA_SPIKE_CLAUDE_ACP e --ignored"]
async fn the_copy_of_a_hook_in_a_plugin_runs_apart_from_the_flag_one() {
    let Some(agent) = executable(CLAUDE_ENV) else {
        return;
    };
    let lab = Lab::new();
    let proxy = Proxy::start().await;
    lab.json(
        "plugin/.claude-plugin/plugin.json",
        &json!({"name": "spikeplug", "version": "0.0.1"}),
    );
    lab.json(
        "plugin/hooks/hooks.json",
        &json!({"hooks": {"UserPromptSubmit": group(vec![command_hook(&lab, "same"), command_hook(&lab, "plugin_only")])}}),
    );
    let options = json!({
        "settings": {"hooks": {"UserPromptSubmit": group(vec![command_hook(&lab, "same")])}},
        "plugins": [{"type": "local", "path": lab.path("plugin")}],
    });

    turn(&lab, &proxy, &agent, json!([]), options)
        .await
        .close()
        .await;

    lab.assert_isolated();
    assert_eq!(
        counts(&lab, "UserPromptSubmit"),
        pairs(&[("plugin_only", 1), ("same", 2)])
    );
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "sobe o claude-agent-acp real sem conta; rode com TRAMA_SPIKE_CLAUDE_ACP e --ignored"]
async fn disable_all_hooks_in_the_flag_layer_also_stops_the_flag_hooks() {
    let Some(agent) = executable(CLAUDE_ENV) else {
        return;
    };
    let lab = Lab::new();
    let proxy = Proxy::start().await;
    user_hooks(&lab);
    let options = json!({"settings": {"hooks": flag_hooks(&lab), "disableAllHooks": true}});
    let witness = stdio(&lab, "witness", "witness");

    turn(&lab, &proxy, &agent, json!([witness]), options)
        .await
        .close()
        .await;

    lab.assert_isolated();
    assert_eq!(lab.hooks(), Vec::new());
}

/// Um servidor stdio no formato do ACP v2, com o nome `name`, que se registra como `label`.
fn stdio(lab: &Lab, name: &str, label: &str) -> Value {
    let (command, args) = lab.server(label);
    json!({"type": "stdio", "name": name, "command": command, "args": args, "env": []})
}

/// Um servidor stdio no formato dos arquivos do Claude Code.
fn file_stdio(lab: &Lab, label: &str) -> Value {
    let (command, args) = lab.server(label);
    json!({"type": "stdio", "command": command, "args": args})
}

/// Os servidores que o agente carrega sozinho: `userA` no `~/.claude.json`, `localB` no escopo
/// local do checkout, `projC` no `.mcp.json` e `plugD` num plugin local passado pelo SDK.
fn file_servers(lab: &Lab, plugin: &Value) -> Value {
    lab.json(
        "home/.claude.json",
        &json!({
            "mcpServers": {"userA": file_stdio(lab, "userA")},
            "projects": {lab.checkout().display().to_string(): {"mcpServers": {"localB": file_stdio(lab, "localB")}}},
        }),
    );
    lab.json(
        "checkout/.mcp.json",
        &json!({"mcpServers": {"projC": file_stdio(lab, "projC")}}),
    );
    lab.json("home/.claude/settings.json", &json!({}));
    lab.json(
        "plugin/.claude-plugin/plugin.json",
        &json!({"name": "spikeplug", "version": "0.0.1"}),
    );
    lab.json(
        "plugin/.mcp.json",
        &json!({"mcpServers": {"plugD": plugin}}),
    );
    json!([{"type": "local", "path": lab.path("plugin")}])
}

const LOCK: &str = "strictPluginOnlyCustomization";

fn starts(lab: &Lab) -> Vec<(String, usize)> {
    lab.server_starts().into_iter().collect()
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "sobe o claude-agent-acp real sem conta; rode com TRAMA_SPIKE_CLAUDE_ACP e --ignored"]
async fn without_the_lock_the_agent_loads_every_file_server() {
    let Some(agent) = executable(CLAUDE_ENV) else {
        return;
    };
    let lab = Lab::new();
    let proxy = Proxy::start().await;
    let plugins = file_servers(&lab, &file_stdio(&lab, "plugD"));

    let servers = json!([stdio(&lab, "dynE", "dynE")]);
    turn(&lab, &proxy, &agent, servers, json!({"plugins": plugins}))
        .await
        .close()
        .await;

    lab.assert_isolated();
    assert_eq!(
        starts(&lab),
        pairs(&[
            ("dynE", 1),
            ("localB", 1),
            ("plugD", 1),
            ("projC", 1),
            ("userA", 1)
        ])
    );
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "sobe o claude-agent-acp real sem conta; rode com TRAMA_SPIKE_CLAUDE_ACP e --ignored"]
async fn the_mcp_lock_drops_the_file_servers_and_keeps_plugin_and_session_servers() {
    let Some(agent) = executable(CLAUDE_ENV) else {
        return;
    };
    let lab = Lab::new();
    let proxy = Proxy::start().await;
    let plugins = file_servers(&lab, &file_stdio(&lab, "plugD"));
    let options = json!({"plugins": plugins, "managedSettings": {LOCK: ["mcp"]}});

    let servers = json!([stdio(&lab, "dynE", "dynE")]);
    turn(&lab, &proxy, &agent, servers, options)
        .await
        .close()
        .await;

    lab.assert_isolated();
    assert_eq!(starts(&lab), pairs(&[("dynE", 1), ("plugD", 1)]));
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "sobe o claude-agent-acp real sem conta; rode com TRAMA_SPIKE_CLAUDE_ACP e --ignored"]
async fn with_the_lock_the_file_servers_sent_again_with_their_names_connect_once() {
    let Some(agent) = executable(CLAUDE_ENV) else {
        return;
    };
    let lab = Lab::new();
    let proxy = Proxy::start().await;
    let plugins = file_servers(&lab, &file_stdio(&lab, "plugD"));
    let options = json!({"plugins": plugins, "managedSettings": {LOCK: ["mcp"]}});
    let servers: Vec<Value> = ["dynE", "userA", "localB", "projC"]
        .into_iter()
        .map(|name| stdio(&lab, name, name))
        .collect();

    turn(&lab, &proxy, &agent, json!(servers), options)
        .await
        .close()
        .await;

    lab.assert_isolated();
    assert_eq!(
        starts(&lab),
        pairs(&[
            ("dynE", 1),
            ("localB", 1),
            ("plugD", 1),
            ("projC", 1),
            ("userA", 1)
        ])
    );
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "sobe o claude-agent-acp real sem conta; rode com TRAMA_SPIKE_CLAUDE_ACP e --ignored"]
async fn a_session_server_with_the_name_of_a_file_server_replaces_it() {
    let Some(agent) = executable(CLAUDE_ENV) else {
        return;
    };
    let lab = Lab::new();
    let proxy = Proxy::start().await;
    let plugins = file_servers(&lab, &file_stdio(&lab, "plugD"));

    let servers = json!([stdio(&lab, "userA", "userA_session")]);
    turn(&lab, &proxy, &agent, servers, json!({"plugins": plugins}))
        .await
        .close()
        .await;

    lab.assert_isolated();
    assert_eq!(
        starts(&lab),
        pairs(&[
            ("localB", 1),
            ("plugD", 1),
            ("projC", 1),
            ("userA_session", 1)
        ])
    );
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "sobe o claude-agent-acp real sem conta; rode com TRAMA_SPIKE_CLAUDE_ACP e --ignored"]
async fn a_plugin_server_with_the_command_of_a_session_server_is_suppressed() {
    let Some(agent) = executable(CLAUDE_ENV) else {
        return;
    };
    let lab = Lab::new();
    let proxy = Proxy::start().await;
    let plugins = file_servers(&lab, &file_stdio(&lab, "dynE"));
    let options = json!({"plugins": plugins, "managedSettings": {LOCK: ["mcp"]}});

    let servers = json!([stdio(&lab, "dynE", "dynE")]);
    turn(&lab, &proxy, &agent, servers, options)
        .await
        .close()
        .await;

    lab.assert_isolated();
    assert_eq!(starts(&lab), pairs(&[("dynE", 1)]));
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "sobe o claude-agent-acp real sem conta; rode com TRAMA_SPIKE_CLAUDE_ACP e --ignored"]
async fn the_flag_layer_turns_off_file_servers_by_name() {
    let Some(agent) = executable(CLAUDE_ENV) else {
        return;
    };
    let lab = Lab::new();
    let proxy = Proxy::start().await;
    let plugins = file_servers(&lab, &file_stdio(&lab, "plugD"));
    let options = json!({
        "plugins": plugins,
        "settings": {
            "deniedMcpServers": [{"serverName": "userA"}],
            "disabledMcpjsonServers": ["projC"],
        },
    });

    let servers = json!([stdio(&lab, "dynE", "dynE")]);
    turn(&lab, &proxy, &agent, servers, options)
        .await
        .close()
        .await;

    lab.assert_isolated();
    assert_eq!(
        starts(&lab),
        pairs(&[("dynE", 1), ("localB", 1), ("plugD", 1)])
    );
}

/// Um servidor HTTP como o Claude Code o guarda e o Trama o manda.
#[derive(Debug, Clone, Copy)]
struct Http<'a> {
    name: &'a str,
    suffix: &'a str,
    headers: &'a [(&'a str, &'a str)],
}

const SRV: Http<'static> = Http {
    name: "srv",
    suffix: "",
    headers: &[],
};

/// A chave do OAuth guardado pelo Claude Code: o nome e os 16 primeiros hex do SHA-256 do
/// `JSON.stringify({type, url, headers})`, com os headers na ordem do arquivo.
fn oauth_key(name: &str, kind: &str, url: &str, headers: &[(&str, &str)]) -> String {
    let headers: Vec<String> = headers
        .iter()
        .map(|(key, value)| format!("{}:{}", json!(key), json!(value)))
        .collect();
    let text = format!(
        "{{\"type\":{},\"url\":{},\"headers\":{{{}}}}}",
        json!(kind),
        json!(url),
        headers.join(",")
    );
    let digest = Sha256::digest(text.as_bytes());
    let mut hex = String::new();
    for byte in digest {
        let _ = write!(hex, "{byte:02x}");
    }
    format!("{name}|{}", &hex[..16])
}

/// Um caso de OAuth: o servidor do arquivo, o token guardado para ele e o que o `session/new`
/// manda. Devolve o `Authorization` de cada POST que o servidor recebeu.
async fn oauth_case(
    agent: &Path,
    file: (Http<'_>, &str),
    sent: Option<Http<'_>>,
    lock: bool,
) -> Vec<Option<String>> {
    let lab = Lab::new();
    let proxy = Proxy::start().await;
    let server = McpHttp::start().await;
    let (file, kind) = file;
    let url = server.url();
    let mut entry = json!({"type": kind, "url": format!("{url}{}", file.suffix)});
    if !file.headers.is_empty() {
        entry["headers"] = file
            .headers
            .iter()
            .map(|(key, value)| ((*key).to_owned(), json!(value)))
            .collect();
    }
    lab.json(
        "home/.claude.json",
        &json!({"mcpServers": {file.name: entry}}),
    );
    lab.json("home/.claude/settings.json", &json!({}));
    let key = oauth_key(
        file.name,
        "http",
        &format!("{url}{}", file.suffix),
        file.headers,
    );
    let expires = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis()
        + 3_600_000;
    let credentials = lab.json(
        "home/.claude/.credentials.json",
        &json!({"mcpOAuth": {key: {
            "serverName": file.name,
            "serverUrl": format!("{url}{}", file.suffix),
            "accessToken": "TOKEN-stored",
            "expiresAt": expires,
            "scope": "",
        }}}),
    );
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(credentials, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    let mut servers = vec![stdio(&lab, "witness", "witness")];
    if let Some(sent) = sent {
        let headers: Vec<Value> = sent
            .headers
            .iter()
            .map(|(key, value)| json!({"name": key, "value": value}))
            .collect();
        servers.push(json!({
            "type": "http", "name": sent.name, "url": format!("{url}{}", sent.suffix), "headers": headers,
        }));
    }
    let options = if lock {
        json!({"managedSettings": {LOCK: ["mcp"]}})
    } else {
        json!({})
    };

    turn(&lab, &proxy, agent, json!(servers), options)
        .await
        .close()
        .await;

    lab.assert_isolated();
    assert_eq!(proxy.refused(), Vec::<String>::new());
    server.bearers()
}

fn all_stored(bearers: &[Option<String>]) -> bool {
    !bearers.is_empty()
        && bearers
            .iter()
            .all(|bearer| bearer.as_deref() == Some("Bearer TOKEN-stored"))
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "sobe o claude-agent-acp real sem conta; rode com TRAMA_SPIKE_CLAUDE_ACP e --ignored"]
async fn a_session_server_like_a_logged_in_one_reuses_the_stored_token() {
    let Some(agent) = executable(CLAUDE_ENV) else {
        return;
    };
    let bearers = oauth_case(&agent, (SRV, "http"), Some(SRV), true).await;
    assert!(all_stored(&bearers), "{bearers:?}");

    let headers = Http {
        headers: &[("X-A", "1"), ("X-Extra", "1")],
        ..SRV
    };
    let bearers = oauth_case(&agent, (headers, "http"), Some(headers), true).await;
    assert!(all_stored(&bearers), "{bearers:?}");
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "sobe o claude-agent-acp real sem conta; rode com TRAMA_SPIKE_CLAUDE_ACP e --ignored"]
async fn another_name_url_or_header_list_does_not_reuse_the_token() {
    let Some(agent) = executable(CLAUDE_ENV) else {
        return;
    };
    let ordered = Http {
        headers: &[("X-A", "1"), ("X-Extra", "1")],
        ..SRV
    };
    let cases = [
        (
            SRV,
            Http {
                name: "srv2",
                ..SRV
            },
        ),
        (SRV, Http { suffix: "/", ..SRV }),
        (
            SRV,
            Http {
                headers: &[("X-Extra", "1")],
                ..SRV
            },
        ),
        (
            ordered,
            Http {
                headers: &[("X-Extra", "1"), ("X-A", "1")],
                ..SRV
            },
        ),
    ];
    for (file, sent) in cases {
        let bearers = oauth_case(&agent, (file, "http"), Some(sent), true).await;
        assert!(!bearers.is_empty(), "o servidor não recebeu nada: {sent:?}");
        assert!(bearers.iter().all(Option::is_none), "{sent:?}: {bearers:?}");
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "sobe o claude-agent-acp real sem conta; rode com TRAMA_SPIKE_CLAUDE_ACP e --ignored"]
async fn the_token_key_reads_streamable_http_as_http() {
    let Some(agent) = executable(CLAUDE_ENV) else {
        return;
    };
    let bearers = oauth_case(&agent, (SRV, "streamable-http"), None, false).await;
    assert!(all_stored(&bearers), "{bearers:?}");
}
