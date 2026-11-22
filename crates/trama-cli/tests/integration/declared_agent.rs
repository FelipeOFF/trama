//! O `trama run` num agente ACP declarado nas settings (H35), de ponta a ponta: o binário com
//! `TRAMA_HOME` temporário, o `agents.agy` no `settings.json` da instância e o agente falso do
//! `trama-acp` falando o ACP v1.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use common::agent::ClaudeAgent;
use common::{Cli, output, stderr, stdout};
use serde_json::{Value, json};

/// O `agents.agy` nas settings da instância, com este comando.
fn declare(cli: &Cli, command: &Value) {
    std::fs::create_dir_all(cli.instance()).unwrap();
    std::fs::write(
        cli.instance().join("settings.json"),
        json!({"agents": {"agy": {"command": command, "args": ["acp"]}}}).to_string(),
    )
    .unwrap();
}

/// A resposta do agente ao `initialize`, no ACP v1.
fn v1_initialized() -> Value {
    json!({"reply": {
        "protocolVersion": 1,
        "agentInfo": {"name": "agy", "version": "1.5.0"},
        "agentCapabilities": {},
    }})
}

#[tokio::test(flavor = "multi_thread")]
async fn trama_run_answers_in_a_declared_agent_that_speaks_v1() {
    let cli = Cli::new();
    let agent = ClaudeAgent::new(&json!([
        [{"expect": "initialize"}, v1_initialized()],
        [
            {"expect": "initialize"},
            v1_initialized(),
            {"expect": "session/new"},
            {"reply": {"sessionId": "s1"}},
            {"expect": "session/prompt"},
            {"notify": {"method": "session/update", "params": {"sessionId": "s1", "update": {
                "sessionUpdate": "agent_message_chunk",
                "content": {"type": "text", "text": "Olá"},
            }}}},
            {"reply": {"stopReason": "end_turn"}},
        ],
    ]));
    declare(&cli, &json!(agent.executable()));

    let run = output(cli.bare().env("TRAMA_HOME", cli.instance()).args([
        "run",
        "--model",
        "agy/default",
        "Oi",
    ]))
    .await;

    assert_eq!(run.status.code(), Some(0), "{}", stderr(&run));
    assert_eq!(stdout(&run), "Olá\n");
}

#[tokio::test(flavor = "multi_thread")]
async fn trama_run_fails_with_the_command_of_a_declared_agent_that_is_not_installed() {
    let cli = Cli::new();
    declare(&cli, &json!("agy-que-nao-existe"));

    let run = output(cli.bare().env("TRAMA_HOME", cli.instance()).args([
        "run",
        "--model",
        "agy/default",
        "Oi",
    ]))
    .await;

    assert_eq!(run.status.code(), Some(1), "{}", stderr(&run));
    assert!(
        stderr(&run).contains("o comando `agy-que-nao-existe` não está no PATH do login shell"),
        "{}",
        stderr(&run)
    );
}
