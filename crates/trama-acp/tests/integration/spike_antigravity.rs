#![cfg(test)]
#![cfg(target_os = "macos")]

//! O spike #78 com o Antigravity CLI real (`agy acp`), sem conta: como ele junta os servidores
//! do `session/new` com os dele (`docs/research/m4b-spike-acp.md`). Desligado por padrão, e só no
//! macOS.
//!
//! ```sh
//! TRAMA_SPIKE_AGY=/caminho/absoluto/agy \
//!     cargo test -p trama-acp --test integration -- --ignored --test-threads 2 spike_antigravity::
//! ```
//!
//! O `agy` lê o login do keychain pelo `/usr/bin/security`, por caminho absoluto, então o PATH não
//! basta: ele roda dentro de um `sandbox-exec` que nega esse executável, o serviço do keychain e
//! a rede fora de `127.0.0.1`. Ele autentica com uma chave falsa, aceita sem conferir; as chamadas
//! ao modelo morrem no proxy local, depois de os servidores MCP conectarem.

use crate::spike;

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::{Value, json};
use spike::{AGY_ENV, Lab, Peer, Proxy, executable};

const SANDBOX: &str = r#"(version 1)
(allow default)
(deny process-exec (literal "/usr/bin/security"))
(deny mach-lookup (global-name "com.apple.SecurityServer") (global-name "com.apple.securityd") (global-name "com.apple.securityd.xpc"))
(deny network-outbound (remote ip))
(allow network-outbound (remote ip "localhost:*"))
"#;

fn spawn(lab: &Lab, proxy: &Proxy, agent: &Path, extra: &[&str]) -> Peer {
    let profile = lab.text("bin/agy.sb", SANDBOX);
    let mut args = vec![
        "-f".to_owned(),
        profile.display().to_string(),
        agent.display().to_string(),
        "acp".to_owned(),
        "--disable-telemetry".to_owned(),
        "--log-file".to_owned(),
        lab.path("logs/agy.log").display().to_string(),
    ];
    args.extend(extra.iter().map(|arg| (*arg).to_owned()));
    Peer::spawn(
        Path::new("/usr/bin/sandbox-exec"),
        &args,
        &lab.environment(proxy),
        &lab.checkout(),
    )
}

async fn initialize(peer: &mut Peer) -> Value {
    peer.ok(
        "initialize",
        json!({
            "protocolVersion": 1,
            "clientInfo": {"name": "trama", "version": "0.0.0-spike"},
            "clientCapabilities": {"fs": {"readTextFile": false, "writeTextFile": false}, "terminal": false},
        }),
    )
    .await
}

fn stdio(lab: &Lab, label: &str) -> Value {
    let (command, args) = lab.server(label);
    json!({"command": command, "args": args})
}

fn session_stdio(lab: &Lab, name: &str, label: &str) -> Value {
    let (command, args) = lab.server(label);
    json!({"name": name, "command": command, "args": args, "env": []})
}

/// Os servidores do próprio agente: `globalB` e `shared` no `~/.gemini/config/mcp_config.json`,
/// `wsA` no `.agents/mcp_config.json` do checkout. Depois, um turno com estes servidores no
/// `session/new`. Devolve quantas vezes cada servidor subiu.
async fn turn(agent: &Path, servers: &[(&str, &str)]) -> BTreeMap<String, usize> {
    let lab = Lab::new();
    let proxy = Proxy::start().await;
    lab.json(
        "home/.gemini/config/mcp_config.json",
        &json!({"mcpServers": {"globalB": stdio(&lab, "globalB"), "shared": stdio(&lab, "shared_file")}}),
    );
    lab.json(
        "checkout/.agents/mcp_config.json",
        &json!({"mcpServers": {"wsA": stdio(&lab, "wsA")}}),
    );
    let mut peer = spawn(&lab, &proxy, agent, &[]);
    initialize(&mut peer).await;
    peer.ok(
        "authenticate",
        json!({"methodId": "gemini-api-key", "_meta": {"api-key": "spike-not-a-key"}}),
    )
    .await;
    let servers: Vec<Value> = servers
        .iter()
        .map(|(name, label)| session_stdio(&lab, name, label))
        .collect();
    let session = peer
        .ok(
            "session/new",
            json!({"cwd": lab.checkout(), "mcpServers": servers}),
        )
        .await;
    peer.ok(
        "session/prompt",
        json!({"sessionId": session["sessionId"], "prompt": [{"type": "text", "text": "say hi"}]}),
    )
    .await;
    peer.close().await;
    lab.assert_isolated();
    lab.server_starts()
}

fn pairs(entries: &[(&str, usize)]) -> BTreeMap<String, usize> {
    entries
        .iter()
        .map(|(label, count)| ((*label).to_owned(), *count))
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "sobe o agy real sem conta, num sandbox-exec; rode com TRAMA_SPIKE_AGY e --ignored"]
async fn a_session_server_named_like_a_global_server_is_dropped() {
    let Some(agent) = executable(AGY_ENV) else {
        return;
    };
    let starts = turn(&agent, &[("shared", "shared_session"), ("dynC", "dynC")]).await;
    assert_eq!(
        starts,
        pairs(&[("dynC", 1), ("globalB", 1), ("shared_file", 1), ("wsA", 1)])
    );
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "sobe o agy real sem conta, num sandbox-exec; rode com TRAMA_SPIKE_AGY e --ignored"]
async fn a_session_server_named_like_a_workspace_server_replaces_it() {
    let Some(agent) = executable(AGY_ENV) else {
        return;
    };
    let starts = turn(&agent, &[("wsA", "wsA_session")]).await;
    assert_eq!(
        starts,
        pairs(&[("globalB", 1), ("shared_file", 1), ("wsA_session", 1)])
    );
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "sobe o agy real sem conta, num sandbox-exec; rode com TRAMA_SPIKE_AGY e --ignored"]
async fn a_session_server_with_the_command_of_a_global_server_connects_again() {
    let Some(agent) = executable(AGY_ENV) else {
        return;
    };
    let starts = turn(&agent, &[("alias", "shared_file")]).await;
    assert_eq!(
        starts,
        pairs(&[("globalB", 1), ("shared_file", 2), ("wsA", 1)])
    );
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "sobe o agy real sem conta, num sandbox-exec; rode com TRAMA_SPIKE_AGY e --ignored"]
async fn http_servers_are_offered_only_with_a_process_per_session() {
    let Some(agent) = executable(AGY_ENV) else {
        return;
    };
    let mut capabilities = Vec::new();
    for extra in [&[][..], &["--process-per-session"][..]] {
        let lab = Lab::new();
        let proxy = Proxy::start().await;
        let mut peer = spawn(&lab, &proxy, &agent, extra);
        let initialize = initialize(&mut peer).await;
        peer.close().await;
        capabilities.push(initialize["agentCapabilities"]["mcpCapabilities"].clone());
    }
    assert_eq!(capabilities, vec![Value::Null, json!({"http": true})]);
}
