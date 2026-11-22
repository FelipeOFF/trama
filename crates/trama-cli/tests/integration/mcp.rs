//! O MCP pelo `trama run` (I34): o servidor stdio declarado nas settings sobe sem as credenciais
//! dos providers e morre com o processo do `trama`.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;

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

/// Onde o servidor falso grava o perfil de cobertura: na pasta do roteiro, longe dos que entram
/// na junção. Ele é código de teste e fica fora da medição, e um servidor morto no meio da saída
/// deixaria um perfil pela metade, que impede a junção dos perfis.
fn profile(script: &Path) -> PathBuf {
    script.join("profile-%p.profraw")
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
            "env": {"LLVM_PROFILE_FILE": profile(script.path())},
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

/// O roteiro de um servidor com o resource `file:///notas.md` e as settings da instância que o
/// declaram como `fake`.
fn notes(cli: &Cli, script: &Path) {
    fs::write(
        script.join("server.json"),
        json!({"resources": [{
            "uri": "file:///notas.md",
            "name": "notas.md",
            "mime_type": "text/markdown",
            "text": "Comprar pão.",
        }]})
        .to_string(),
    )
    .unwrap();
    fs::create_dir_all(cli.instance()).unwrap();
    fs::write(
        cli.instance().join("settings.json"),
        json!({"mcp": {"servers": {"fake": {
            "command": fake_server(),
            "args": [script],
            "env": {"LLVM_PROFILE_FILE": profile(script)},
        }}}})
        .to_string(),
    )
    .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_mentioned_resource_goes_to_the_model_attached_to_the_prompt() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(
        message_start("msg_1", 10) + &text_block(0, &["Pronto."]) + &message_end("end_turn", 1),
    ));
    let cli = Cli::new();
    let script = tempfile::tempdir().unwrap();
    notes(&cli, script.path());

    let run = output(
        cli.trama(&server)
            .args(["run", "Resuma @fake:file:///notas.md"]),
    )
    .await;

    assert_eq!(run.status.code(), Some(0), "{}", stderr(&run));
    let request = server.requests()[0].json();
    let blocks = request["messages"][0]["content"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(blocks[0]["text"], "Resuma @fake:file:///notas.md");
    assert!(
        blocks[1]["text"]
            .as_str()
            .unwrap()
            .ends_with("Contents of `file:///notas.md` (text/markdown):\n\n```\nComprar pão.\n```"),
        "{blocks:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_resource_that_does_not_exist_refuses_the_prompt_as_a_usage_error() {
    let server = TestServer::start().await;
    let cli = Cli::new();
    let script = tempfile::tempdir().unwrap();
    notes(&cli, script.path());

    let run = output(
        cli.trama(&server)
            .args(["run", "Resuma @fake:file:///nada.md"]),
    )
    .await;

    assert_eq!(run.status.code(), Some(2), "{}", stderr(&run));
    assert!(
        stderr(&run).contains(
            "o prompt cita o resource `file:///nada.md` do servidor MCP `fake`, que não pôde ser \
             anexado: Resource not found: file:///nada.md"
        ),
        "{}",
        stderr(&run)
    );
    assert!(server.requests().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn settings_check_warns_about_a_server_over_sse_and_still_exits_with_zero() {
    let cli = Cli::new();
    fs::create_dir_all(cli.instance()).unwrap();
    let file = cli.instance().join("settings.json");
    fs::write(
        &file,
        json!({"mcp": {"servers": {"antigo": {"type": "sse", "url": "http://127.0.0.1:9/sse"}}}})
            .to_string(),
    )
    .unwrap();

    let checked = output(
        cli.bare()
            .env("TRAMA_HOME", cli.instance())
            .args(["settings", "check"]),
    )
    .await;

    assert_eq!(checked.status.code(), Some(0), "{}", stderr(&checked));
    assert_eq!(
        stderr(&checked),
        format!(
            "aviso: o servidor MCP `antigo` em {} fica de fora: o transporte SSE, que o MCP \
             deixou de usar, não é falado pelo Trama; use `http`\n",
            file.display()
        )
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_prompt_of_a_server_invoked_with_a_slash_goes_to_the_model_and_one_missing_an_argument_is_refused()
 {
    let server = TestServer::start().await;
    server.reply(Reply::sse(
        message_start("msg_1", 10) + &text_block(0, &["Pronto."]) + &message_end("end_turn", 1),
    ));
    let cli = Cli::new();
    let script = tempfile::tempdir().unwrap();
    fs::write(
        script.path().join("server.json"),
        json!({"prompts": [{
            "name": "revisar",
            "arguments": [{"name": "pr", "required": true}],
            "messages": [{"role": "user", "content": {"type": "text", "text": "Revise o PR {pr}."}}],
        }]})
        .to_string(),
    )
    .unwrap();
    fs::create_dir_all(cli.instance()).unwrap();
    fs::write(
        cli.instance().join("settings.json"),
        json!({"mcp": {"servers": {"fake": {
            "command": fake_server(),
            "args": [script.path()],
            "env": {"LLVM_PROFILE_FILE": profile(script.path())},
        }}}})
        .to_string(),
    )
    .unwrap();

    let run = output(cli.trama(&server).args(["run", "/fake:revisar 42"])).await;
    let missing = output(cli.trama(&server).args(["run", "/fake:revisar"])).await;

    assert_eq!(run.status.code(), Some(0), "{}", stderr(&run));
    let request = server.requests()[0].json();
    let blocks = request["messages"][0]["content"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(blocks[0]["text"], "/fake:revisar 42");
    assert!(
        blocks[1]["text"]
            .as_str()
            .unwrap()
            .ends_with("<mcp_prompt name=\"fake:revisar\">\nRevise o PR 42.\n</mcp_prompt>"),
        "{blocks:?}"
    );
    assert_eq!(missing.status.code(), Some(2), "{}", stderr(&missing));
    assert!(
        stderr(&missing).contains(
            "o `/fake:revisar` não expandiu o prompt MCP, e o prompt não foi enviado: falta o \
             argumento obrigatório `pr`; use `/fake:revisar <pr>`"
        ),
        "{}",
        stderr(&missing)
    );
    assert_eq!(server.requests().len(), 1);
}
