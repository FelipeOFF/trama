//! O `--sandbox` do `trama run` (H13): liga o sandbox do terminal no turno, como a setting
//! `sandbox.enabled`.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]
#![cfg(target_os = "macos")]

use crate::common;

use std::fs;
use std::path::Path;

use common::anthropic::{message_end, message_start, text_block};
use common::{Cli, Reply, TestServer, output, stderr, tool_use_block};
use serde_json::{Value, json};

/// Roda um turno em que o modelo grava `alvo` pelo terminal e devolve o resultado que ele recebe.
async fn write_with(cli: &Cli, target: &Path, flags: &[&str]) -> Value {
    let server = TestServer::start().await;
    server.reply(Reply::sse(
        message_start("msg_1", 10)
            + &tool_use_block(
                0,
                "toolu_1",
                "terminal",
                &json!({ "command": format!("echo escrito > {}", target.display()) }),
            )
            + &message_end("tool_use", 5),
    ));
    server.reply(Reply::sse(
        message_start("msg_2", 10) + &text_block(0, &["Pronto."]) + &message_end("end_turn", 1),
    ));
    let temp = cli.dir.path().join("tmp");
    fs::create_dir_all(&temp).unwrap();

    let run = output(
        cli.trama(&server)
            .env("TMPDIR", &temp)
            .arg("run")
            .args(flags)
            .arg("Grave fora do projeto"),
    )
    .await;

    assert_eq!(run.status.code(), Some(0), "{}", stderr(&run));
    let request = server.requests().last().unwrap().json();
    request["messages"].as_array().unwrap().last().unwrap()["content"][0].clone()
}

#[tokio::test(flavor = "multi_thread")]
async fn sandbox_keeps_the_terminal_from_writing_outside_the_checkout() {
    let cli = Cli::new();
    let outside = fs::canonicalize(cli.dir.path()).unwrap().join("fora.txt");

    let sandboxed = write_with(&cli, &outside, &["--sandbox"]).await;
    let written_in_the_sandbox = outside.exists();
    let free = write_with(&cli, &outside, &[]).await;

    assert_eq!(
        sandboxed["content"],
        format!(
            "/bin/sh: {}: Operation not permitted\nProcess exited with code 1",
            outside.display()
        )
    );
    assert!(!written_in_the_sandbox);
    assert_eq!(free["content"], "Process exited with code 0");
    assert_eq!(fs::read_to_string(&outside).unwrap(), "escrito\n");
}
