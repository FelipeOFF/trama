//! O `trama env-mcp <thread>`, escondido (J37): o servidor MCP `trama-env` que o agente ACP sobe
//! pelo stdio, de ponta a ponta no binário.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;

use std::fmt::Write as _;

use common::{Cli, TestServer, output, output_with_stdin, stdout};
use serde_json::{Value, json};
use trama_core::ThreadId;

#[tokio::test(flavor = "multi_thread")]
async fn the_hidden_subcommand_serves_the_trama_env_tools_until_stdin_closes() {
    let cli = Cli::new();
    let server = TestServer::start().await;
    let thread = ThreadId::new().to_string();
    let messages = [
        json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
               "params": {"protocolVersion": "2025-06-18"}}),
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
        json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
        json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call",
               "params": {"name": "terminal", "arguments": {"command": "echo oi"}}}),
    ];
    let mut input = String::new();
    for message in messages {
        writeln!(input, "{message}").unwrap();
    }

    let served = output_with_stdin(cli.trama(&server).args(["env-mcp", &thread]), &input).await;

    assert!(served.status.success(), "{served:?}");
    let answers: Vec<Value> = stdout(&served)
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(answers.len(), 3, "{answers:?}");
    let answer = |id: i64| answers.iter().find(|answer| answer["id"] == id).unwrap();
    assert_eq!(answer(1)["result"]["serverInfo"]["name"], "trama-env");
    assert_eq!(answer(2)["result"]["tools"].as_array().unwrap().len(), 5);
    assert_eq!(answer(3)["result"]["isError"], true);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_hidden_subcommand_stays_out_of_the_help_and_refuses_a_bad_thread() {
    let cli = Cli::new();
    let server = TestServer::start().await;

    let help = output(cli.trama(&server).arg("--help")).await;
    let refused = output(cli.trama(&server).args(["env-mcp", "nao-e-thread"])).await;

    assert!(!stdout(&help).contains("env-mcp"), "{}", stdout(&help));
    assert_eq!(refused.status.code(), Some(2));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_hidden_subcommand_fails_with_the_reason_when_the_instance_does_not_open() {
    let cli = Cli::new();
    let server = TestServer::start().await;
    let blocked = cli.dir.path().join("arquivo");
    std::fs::write(&blocked, "").unwrap();
    let thread = ThreadId::new().to_string();

    let failed = output(
        cli.trama(&server)
            .env("TRAMA_HOME", blocked.join("instancia"))
            .args(["env-mcp", &thread]),
    )
    .await;

    assert_eq!(failed.status.code(), Some(1));
    assert!(common::stderr(&failed).starts_with("erro: "), "{failed:?}");
}
