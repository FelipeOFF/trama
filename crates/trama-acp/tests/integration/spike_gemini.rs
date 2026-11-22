#![cfg(test)]

//! O spike #78 com o Gemini CLI real (`gemini --acp`), sem conta: hooks num arquivo de settings
//! de sistema gerado pelo Trama e a troca por nome dos servidores do `session/new`
//! (`docs/research/m4b-spike-acp.md`). Desligado por padrão.
//!
//! ```sh
//! TRAMA_SPIKE_GEMINI=/caminho/absoluto/gemini-cli/bundle/gemini.js \
//! TRAMA_SPIKE_NODE=/caminho/absoluto/node \
//!     cargo test -p trama-acp --test integration -- --ignored --test-threads 2 spike_gemini::
//! ```
//!
//! O agente autentica pelo método `gateway` com uma chave falsa e a URL de um Gemini API falso
//! em `127.0.0.1`, então o turno roda sem conta e sem rede. Os resultados valem para a versão que
//! o `initialize` informa (o spike observou a 0.41.2).

use crate::spike;

use std::collections::BTreeSet;
use std::io::Write as _;
use std::path::Path;
use std::time::Duration;

use serde_json::{Value, json};
use spike::{FakeGemini, GEMINI_ENV, Lab, Peer, Proxy, executable, launch};

/// Os eventos de hook que o modo ACP dispara, observados na 0.41.2.
const MODEL_EVENTS: [&str; 3] = ["BeforeModel", "AfterModel", "BeforeToolSelection"];

struct Gemini {
    peer: Peer,
    session: Value,
    version: String,
}

/// Sobe o Gemini CLI com o arquivo de sistema do laboratório, autentica no Gemini API falso e
/// abre uma sessão com estes servidores.
async fn start(
    lab: &Lab,
    proxy: &Proxy,
    model: &FakeGemini,
    agent: &Path,
    args: &[&str],
    servers: Value,
) -> Gemini {
    let mut env = lab.environment(proxy);
    for (key, value) in [
        ("GEMINI_FORCE_FILE_STORAGE", "true".to_owned()),
        (
            "GEMINI_CLI_SYSTEM_SETTINGS_PATH",
            lab.path("turn/system-settings.json").display().to_string(),
        ),
        (
            "GEMINI_CLI_SYSTEM_DEFAULTS_PATH",
            lab.path("turn/system-defaults.json").display().to_string(),
        ),
    ] {
        env.insert(key.to_owned(), value);
    }
    let mut argv = vec!["--acp"];
    argv.extend_from_slice(args);
    let (program, args) = launch(agent, &argv);
    let mut peer = Peer::spawn(&program, &args, &env, &lab.checkout());
    let initialize = peer
        .ok(
            "initialize",
            json!({
                "protocolVersion": 1,
                "clientInfo": {"name": "trama", "version": "0.0.0-spike"},
                "clientCapabilities": {"fs": {"readTextFile": false, "writeTextFile": false}, "terminal": false},
            }),
        )
        .await;
    let version = initialize["agentInfo"]["version"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    peer.ok(
        "authenticate",
        json!({"methodId": "gateway", "_meta": {"api-key": "spike-not-a-key", "gateway": {"baseUrl": model.url()}}}),
    )
    .await;
    let session = peer
        .ok(
            "session/new",
            json!({"cwd": lab.checkout(), "mcpServers": servers}),
        )
        .await["sessionId"]
        .clone();
    Gemini {
        peer,
        session,
        version,
    }
}

impl Gemini {
    async fn prompt(&mut self, session: &Value) {
        self.peer
            .ok(
                "session/prompt",
                json!({"sessionId": session, "prompt": [{"type": "text", "text": "say hi"}]}),
            )
            .await;
    }
}

fn hook(lab: &Lab, label: &str, name: Option<&str>) -> Value {
    let mut hook = json!({"type": "command", "command": lab.hook(label)});
    if let Some(name) = name {
        hook["name"] = json!(name);
    }
    hook
}

fn hooks(events: &[&str], entries: &[Value]) -> Value {
    events
        .iter()
        .map(|event| ((*event).to_owned(), json!([{"hooks": entries}])))
        .collect()
}

fn stdio(lab: &Lab, label: &str) -> Value {
    let (command, args) = lab.server(label);
    json!({"command": command, "args": args})
}

fn session_stdio(lab: &Lab, name: &str, label: &str) -> Value {
    let (command, args) = lab.server(label);
    json!({"name": name, "command": command, "args": args, "env": []})
}

/// O `~/.gemini/settings.json`: sem telemetria nem atualização, com um modelo fixo (sem o
/// roteador, que pediria JSON ao modelo falso) e estes hooks e servidores.
fn user_settings(lab: &Lab, hooks: Value, servers: Value) {
    lab.json(
        "home/.gemini/settings.json",
        &json!({
            "privacy": {"usageStatisticsEnabled": false},
            "telemetry": {"enabled": false},
            "general": {"enableAutoUpdate": false, "enableAutoUpdateNotification": false},
            "model": {"name": "gemini-2.5-flash"},
            "hooks": hooks,
            "mcpServers": servers,
        }),
    );
}

/// O arquivo de settings de sistema que o Trama geraria para o turno.
fn system_settings(lab: &Lab, hooks: Value) {
    lab.json("turn/system-settings.json", &json!({"hooks": hooks}));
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
#[ignore = "sobe o Gemini CLI real sem conta; rode com TRAMA_SPIKE_GEMINI e --ignored"]
async fn hooks_from_a_generated_system_file_and_the_user_file_run_once() {
    let Some(agent) = executable(GEMINI_ENV) else {
        return;
    };
    let lab = Lab::new();
    let proxy = Proxy::start().await;
    let model = FakeGemini::start(None).await;
    user_settings(
        &lab,
        hooks(
            &MODEL_EVENTS,
            &[hook(&lab, "same", None), hook(&lab, "user_only", None)],
        ),
        json!({}),
    );
    system_settings(
        &lab,
        hooks(
            &MODEL_EVENTS,
            &[hook(&lab, "same", None), hook(&lab, "system_only", None)],
        ),
    );

    let mut gemini = start(&lab, &proxy, &model, &agent, &["--skip-trust"], json!([])).await;
    let session = gemini.session.clone();
    gemini.prompt(&session).await;
    gemini.peer.close().await;

    lab.assert_isolated();
    for event in MODEL_EVENTS {
        assert_eq!(
            counts(&lab, event),
            pairs(&[("same", 1), ("system_only", 1), ("user_only", 1)]),
            "{event} na {}",
            gemini.version
        );
    }
    assert_eq!(proxy.refused(), Vec::<String>::new());
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "sobe o Gemini CLI real sem conta; rode com TRAMA_SPIKE_GEMINI e --ignored"]
async fn a_named_and_an_unnamed_copy_of_a_hook_run_apart() {
    let Some(agent) = executable(GEMINI_ENV) else {
        return;
    };
    let lab = Lab::new();
    let proxy = Proxy::start().await;
    let model = FakeGemini::start(None).await;
    user_settings(
        &lab,
        hooks(&["BeforeModel"], &[hook(&lab, "same", Some("same"))]),
        json!({}),
    );
    system_settings(&lab, hooks(&["BeforeModel"], &[hook(&lab, "same", None)]));

    let mut gemini = start(&lab, &proxy, &model, &agent, &["--skip-trust"], json!([])).await;
    let session = gemini.session.clone();
    gemini.prompt(&session).await;
    gemini.peer.close().await;

    lab.assert_isolated();
    assert_eq!(
        counts(&lab, "BeforeModel"),
        pairs(&[("same", 2)]),
        "na {}",
        gemini.version
    );
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "sobe o Gemini CLI real sem conta; rode com TRAMA_SPIKE_GEMINI e --ignored"]
async fn the_acp_mode_runs_no_session_start_and_no_tool_hooks() {
    let Some(agent) = executable(GEMINI_ENV) else {
        return;
    };
    let lab = Lab::new();
    let proxy = Proxy::start().await;
    let model = FakeGemini::start(Some("mcp_dynG_ping_dynG")).await;
    let events = [
        "SessionStart",
        "BeforeAgent",
        "AfterAgent",
        "BeforeTool",
        "AfterTool",
        "BeforeModel",
    ];
    user_settings(&lab, hooks(&events, &[hook(&lab, "user", None)]), json!({}));
    system_settings(&lab, hooks(&events, &[hook(&lab, "system", None)]));

    let servers = json!([session_stdio(&lab, "dynG", "dynG")]);
    let mut gemini = start(&lab, &proxy, &model, &agent, &["--skip-trust"], servers).await;
    let session = gemini.session.clone();
    gemini.prompt(&session).await;
    gemini.peer.close().await;

    lab.assert_isolated();
    assert!(
        lab.log("logs/mcp.log")
            .iter()
            .any(|line| line == "request\tdynG\ttools/call"),
        "o modelo falso não chegou a chamar a tool MCP"
    );
    let ran: Vec<String> = lab.hooks().into_iter().map(|run| run.event).collect();
    assert!(ran.iter().any(|event| event == "BeforeModel"), "{ran:?}");
    for event in ["SessionStart", "BeforeTool", "AfterTool"] {
        assert!(
            !ran.iter().any(|ran| ran == event),
            "{event} disparou no modo ACP da {}: o mapeamento da I49 pode voltar a valer",
            gemini.version
        );
    }
    let _ = writeln!(
        std::io::stderr(),
        "gemini {} ran in ACP: {ran:?}",
        gemini.version
    );
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "sobe o Gemini CLI real sem conta; rode com TRAMA_SPIKE_GEMINI e --ignored"]
async fn a_session_opened_after_the_settings_cache_reads_the_rewritten_system_file() {
    let Some(agent) = executable(GEMINI_ENV) else {
        return;
    };
    let lab = Lab::new();
    let proxy = Proxy::start().await;
    let model = FakeGemini::start(None).await;
    user_settings(&lab, json!({}), json!({}));
    system_settings(&lab, hooks(&["BeforeModel"], &[hook(&lab, "first", None)]));

    let mut gemini = start(&lab, &proxy, &model, &agent, &["--skip-trust"], json!([])).await;
    let first = gemini.session.clone();
    system_settings(&lab, hooks(&["BeforeModel"], &[hook(&lab, "second", None)]));
    // O Gemini CLI guarda as settings de cada pasta por 10 s.
    tokio::time::sleep(Duration::from_secs(11)).await;
    let second = gemini
        .peer
        .ok(
            "session/new",
            json!({"cwd": lab.checkout(), "mcpServers": []}),
        )
        .await["sessionId"]
        .clone();
    gemini.prompt(&first).await;
    gemini.prompt(&second).await;
    gemini.peer.close().await;

    lab.assert_isolated();
    let by_session: Vec<(String, String)> = lab
        .hooks()
        .into_iter()
        .map(|run| (run.session, run.label))
        .collect();
    assert_eq!(
        by_session,
        vec![
            (first.as_str().unwrap().to_owned(), "first".to_owned()),
            (second.as_str().unwrap().to_owned(), "second".to_owned()),
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "sobe o Gemini CLI real sem conta; rode com TRAMA_SPIKE_GEMINI e --ignored"]
async fn a_session_server_replaces_the_settings_server_with_the_same_name() {
    let Some(agent) = executable(GEMINI_ENV) else {
        return;
    };
    let lab = Lab::new();
    let proxy = Proxy::start().await;
    let model = FakeGemini::start(None).await;
    user_settings(
        &lab,
        json!({}),
        json!({"userG": stdio(&lab, "userG"), "sharedG": stdio(&lab, "sharedG_file")}),
    );
    system_settings(&lab, json!({}));

    let servers = json!([
        session_stdio(&lab, "sharedG", "sharedG_session"),
        session_stdio(&lab, "dynG", "dynG")
    ]);
    let mut gemini = start(&lab, &proxy, &model, &agent, &["--skip-trust"], servers).await;
    let session = gemini.session.clone();
    gemini.prompt(&session).await;
    gemini.peer.close().await;

    lab.assert_isolated();
    let mcp: BTreeSet<String> = model
        .offered()
        .concat()
        .into_iter()
        .filter(|name| name.starts_with("mcp_"))
        .collect();
    let expected = [
        "mcp_dynG_ping_dynG",
        "mcp_sharedG_ping_sharedG_session",
        "mcp_userG_ping_userG",
    ];
    assert_eq!(
        mcp,
        expected.into_iter().map(str::to_owned).collect(),
        "na {}",
        gemini.version
    );
    // Os servidores das settings também conectam uma vez no `initialize`, fora de qualquer
    // sessão; o da sessão com o mesmo nome fica no lugar do arquivo só dentro dela.
    assert_eq!(
        lab.server_starts().into_iter().collect::<Vec<_>>(),
        pairs(&[
            ("dynG", 1),
            ("sharedG_file", 1),
            ("sharedG_session", 1),
            ("userG", 2)
        ])
    );
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "sobe o Gemini CLI real sem conta; rode com TRAMA_SPIKE_GEMINI e --ignored"]
async fn an_untrusted_folder_runs_no_hook_and_connects_no_server() {
    let Some(agent) = executable(GEMINI_ENV) else {
        return;
    };
    let lab = Lab::new();
    let proxy = Proxy::start().await;
    let model = FakeGemini::start(None).await;
    user_settings(
        &lab,
        hooks(&MODEL_EVENTS, &[hook(&lab, "user", None)]),
        json!({"userG": stdio(&lab, "userG")}),
    );
    system_settings(&lab, hooks(&MODEL_EVENTS, &[hook(&lab, "system", None)]));

    let servers = json!([session_stdio(&lab, "dynG", "dynG")]);
    let mut gemini = start(&lab, &proxy, &model, &agent, &[], servers).await;
    let session = gemini.session.clone();
    gemini.prompt(&session).await;
    gemini.peer.close().await;

    assert!(
        !model.offered().is_empty(),
        "o turno não chegou ao modelo falso"
    );
    assert_eq!(lab.hooks(), Vec::new(), "na {}", gemini.version);
    assert_eq!(lab.server_starts().len(), 0, "na {}", gemini.version);
    assert_eq!(proxy.refused(), Vec::<String>::new());
}
