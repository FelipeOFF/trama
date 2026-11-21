//! Os servidores por Streamable HTTP pela API do `trama-mcp` (I25, I29), contra o servidor falso
//! do `trama-mcp-fake-server --http`, que escuta em `127.0.0.1`: as duas revisões do protocolo, os
//! headers de cada request e o servidor que pede OAuth.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use trama_mcp::{Launch, ServerConfig, ServerState, Servers, Timeouts, Transport};

/// Quanto um teste espera uma condição antes de declarar falha.
const PATIENCE: Duration = Duration::from_secs(60);

/// Um servidor falso por HTTP no ar, que sai quando o valor é largado.
struct HttpFake {
    dir: tempfile::TempDir,
    url: String,
    process: Child,
}

impl HttpFake {
    async fn start(script: &Value) -> Self {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("server.json"), script.to_string()).unwrap();
        // O perfil de cobertura do servidor falso, que é código de teste e fica fora da medição,
        // vai para a pasta dele, longe dos que entram na junção.
        let process = Command::new(env!("CARGO_BIN_EXE_trama-mcp-fake-server"))
            .arg("--http")
            .arg(dir.path())
            .env("LLVM_PROFILE_FILE", dir.path().join("profile-%p.profraw"))
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        let port = wait_for_port(dir.path()).await;
        Self {
            dir,
            url: format!("http://127.0.0.1:{port}/mcp"),
            process,
        }
    }

    fn config(&self, headers: &[(&str, &str)]) -> ServerConfig {
        ServerConfig {
            name: "remoto".to_owned(),
            transport: Transport::Http {
                url: self.url.clone(),
                headers: headers
                    .iter()
                    .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
                    .collect::<BTreeMap<_, _>>(),
            },
        }
    }

    /// Os requests HTTP que o servidor recebeu, cada um com o método e os headers.
    fn requests(&self) -> Vec<Value> {
        fs::read_to_string(self.dir.path().join("requests.jsonl"))
            .unwrap_or_default()
            .split_inclusive('\n')
            .filter(|line| line.ends_with('\n'))
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    /// As revisões do protocolo que os requests declararam no header.
    fn versions(&self) -> Vec<String> {
        let mut versions: Vec<String> = self
            .requests()
            .iter()
            .filter_map(|request| request["headers"]["mcp-protocol-version"].as_str())
            .map(str::to_owned)
            .collect();
        versions.dedup();
        versions
    }
}

impl Drop for HttpFake {
    /// Fecha o stdin e espera o servidor sair sozinho: morto no meio da saída, ele deixaria pela
    /// metade o perfil da medição de cobertura.
    fn drop(&mut self) {
        drop(self.process.stdin.take());
        let started = Instant::now();
        while matches!(self.process.try_wait(), Ok(None)) && started.elapsed() < PATIENCE {
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

/// A porta que o servidor grava quando passa a escutar.
async fn wait_for_port(dir: &Path) -> u16 {
    tokio::time::timeout(PATIENCE, async {
        loop {
            if let Ok(port) = fs::read_to_string(dir.join("port")) {
                return port.trim().parse().unwrap();
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("o servidor HTTP falso não passou a escutar")
}

fn echo() -> Value {
    json!({"name": "echo", "description": "Echoes."})
}

fn servers(config: ServerConfig, timeouts: Timeouts) -> (Servers, tempfile::TempDir) {
    let checkout = tempfile::tempdir().unwrap();
    let servers = Servers::new(Launch {
        cwd: checkout.path().to_path_buf(),
        env: Vec::new(),
    });
    servers.reconcile(vec![config], timeouts);
    (servers, checkout)
}

/// O motivo de o único servidor estar indisponível.
async fn failure(servers: &Servers) -> String {
    match servers.settled().await.remove(0).1 {
        ServerState::Failed(reason) => reason,
        other => panic!("o servidor não falhou: {other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_on_the_2026_07_28_revision_lists_and_runs_its_tools() {
    let fake = HttpFake::start(&json!({"tools": [echo()]})).await;
    let (servers, checkout) = servers(fake.config(&[]), Timeouts::default());

    let found = trama_mcp::search(&servers, "echo", None).await.unwrap();
    let called = trama_mcp::invoke(
        &servers,
        "remoto__echo",
        json!({"texto": "oi"}),
        checkout.path(),
    )
    .await;

    assert!(found.contains("### `remoto__echo`"), "{found}");
    assert_eq!(
        called,
        trama_mcp::Invoked::ok("```\n{\"texto\":\"oi\"}\n```")
    );
    assert_eq!(fake.versions(), ["2026-07-28"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_old_server_connects_with_the_initialize_of_2025_06_18() {
    let fake = HttpFake::start(&json!({"tools": [echo()], "legacy": true})).await;
    let (servers, _checkout) = servers(fake.config(&[]), Timeouts::default());

    let found = trama_mcp::search(&servers, "echo", None).await.unwrap();

    assert!(found.contains("### `remoto__echo`"), "{found}");
    assert!(
        fake.versions().contains(&"2025-06-18".to_owned()),
        "{:?}",
        fake.requests()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_bearer_and_the_other_headers_go_on_every_request() {
    let fake = HttpFake::start(&json!({
        "tools": [echo()],
        "require_headers": {"authorization": "Bearer segredo"},
    }))
    .await;
    let config = fake.config(&[("Authorization", "Bearer segredo"), ("X-Time", "trama")]);
    let (servers, _checkout) = servers(config, Timeouts::default());

    let found = trama_mcp::search(&servers, "echo", None).await.unwrap();

    assert!(found.contains("### `remoto__echo`"), "{found}");
    let requests = fake.requests();
    assert!(!requests.is_empty());
    for request in &requests {
        assert_eq!(request["headers"]["authorization"], "Bearer segredo");
        assert_eq!(request["headers"]["x-time"], "trama");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_that_asks_for_oauth_is_unavailable_and_points_to_issue_76() {
    let fake = HttpFake::start(&json!({"tools": [echo()], "oauth": true})).await;
    let (servers, _checkout) = servers(fake.config(&[]), Timeouts::default());

    let reason = failure(&servers).await;

    assert_eq!(
        reason,
        "it requires an OAuth sign-in, which Trama does not support yet \
         (https://github.com/FelipeOFF/trama/issues/76)"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_bearer_is_not_taken_for_an_oauth_server() {
    let fake = HttpFake::start(&json!({
        "tools": [echo()],
        "require_headers": {"authorization": "Bearer certo"},
    }))
    .await;
    let (servers, _checkout) = servers(
        fake.config(&[("Authorization", "Bearer errado")]),
        Timeouts::default(),
    );

    let reason = failure(&servers).await;

    assert_eq!(
        reason,
        "it refused the credentials of the `Authorization` header (HTTP 401)"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_header_that_cannot_go_on_a_request_leaves_the_server_unavailable() {
    let fake = HttpFake::start(&json!({"tools": [echo()]})).await;
    let (servers, _checkout) = servers(fake.config(&[("X-Quebra", "a\nb")]), Timeouts::default());

    let reason = failure(&servers).await;

    assert_eq!(
        reason,
        "its header `X-Quebra` has a value that HTTP does not allow"
    );
    assert!(fake.requests().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_to_a_remote_server_waits_without_answer_only_for_the_http_idle_timeout() {
    let fake = HttpFake::start(&json!({"tools": [
        {"name": "lento", "reply": {"sleep_ms": 120_000}},
    ]}))
    .await;
    let timeouts = Timeouts {
        stdio_idle: None,
        http_idle: Some(Duration::from_millis(300)),
        ..Timeouts::default()
    };
    let (servers, checkout) = servers(fake.config(&[]), timeouts);

    let called = trama_mcp::invoke(&servers, "remoto__lento", json!({}), checkout.path()).await;

    assert_eq!(
        called,
        trama_mcp::Invoked::error(
            "MCP tool remoto__lento timed out: the server sent no response nor progress for 300 \
             ms."
        )
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_that_nothing_answers_on_is_unavailable_with_the_reason() {
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let config = ServerConfig {
        name: "remoto".to_owned(),
        transport: Transport::Http {
            url: format!("http://127.0.0.1:{port}/mcp"),
            headers: BTreeMap::new(),
        },
    };
    let (servers, _checkout) = servers(config, Timeouts::default());

    let reason = failure(&servers).await;

    assert!(reason.starts_with("it failed to connect: "), "{reason}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_that_never_answers_is_unavailable_after_the_connect_timeout() {
    // O kernel aceita a conexão na fila do listener, que ninguém atende.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let config = ServerConfig {
        name: "remoto".to_owned(),
        transport: Transport::Http {
            url: format!("http://127.0.0.1:{port}/mcp"),
            headers: BTreeMap::new(),
        },
    };
    let timeouts = Timeouts {
        connect: Some(Duration::from_millis(300)),
        ..Timeouts::default()
    };
    let (servers, _checkout) = servers(config, timeouts);

    let reason = failure(&servers).await;

    assert_eq!(reason, "it did not connect within 300 ms");
    drop(listener);
}
