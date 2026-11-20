//! O MCP pelo `trama run` (I34): o servidor stdio declarado nas settings sobe sem as credenciais
//! dos providers e morre com o processo do `trama`.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use common::anthropic::{message_end, message_start, text_block};
use common::{Cli, PATIENCE, Reply, TestServer, output, stderr, tool_use_block};
use serde_json::{Value, json};

/// O servidor MCP falso do `trama-mcp`, que o `cargo test --workspace` compila ao lado do
/// `trama`.
fn fake_server() -> PathBuf {
    let path = Path::new(env!("CARGO_BIN_EXE_trama")).with_file_name("trama-mcp-fake-server");
    assert!(
        path.is_file(),
        "o servidor MCP falso não está em {}: rode os testes com --workspace",
        path.display()
    );
    path
}

/// Se o processo ainda roda: um zumbi conta como morto.
fn alive(pid: u64) -> bool {
    let output = std::process::Command::new("ps")
        .args(["-o", "stat=", "-p", &pid.to_string()])
        .output()
        .unwrap();
    let stat = String::from_utf8_lossy(&output.stdout);
    let stat = stat.trim();
    !stat.is_empty() && !stat.starts_with('Z')
}

fn launch(dir: &Path) -> Value {
    let path = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| {
            path.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("launch-")
        })
        .expect("o servidor MCP não subiu");
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_server_starts_without_the_provider_keys_and_dies_with_the_trama_process() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(
        message_start("msg_1", 10)
            + &tool_use_block(0, "toolu_1", "search_mcp_tools", &json!({"query": ""}))
            + &message_end("tool_use", 5),
    ));
    server.reply(Reply::sse(
        message_start("msg_2", 10) + &text_block(0, &["Pronto."]) + &message_end("end_turn", 1),
    ));
    let cli = Cli::new();
    let script = tempfile::tempdir().unwrap();
    fs::write(
        script.path().join("server.json"),
        json!({"tools": [{"name": "echo", "description": "Echoes."}]}).to_string(),
    )
    .unwrap();
    fs::create_dir_all(cli.instance()).unwrap();
    fs::write(
        cli.instance().join("settings.json"),
        json!({"mcp": {"servers": {"fake": {
            "command": fake_server(),
            "args": [script.path()],
        }}}})
        .to_string(),
    )
    .unwrap();

    let run = output(cli.trama(&server).args(["run", "Busque"])).await;

    assert_eq!(run.status.code(), Some(0), "{}", stderr(&run));
    let launched = launch(script.path());
    assert!(
        launched["env"].get("ANTHROPIC_API_KEY").is_none(),
        "{launched}"
    );
    assert_eq!(launched["env"]["HOME"], cli.home().display().to_string());
    let pid = launched["pid"].as_u64().unwrap();
    let started = Instant::now();
    while alive(pid) {
        assert!(
            started.elapsed() < PATIENCE,
            "o servidor MCP sobreviveu ao trama"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}
