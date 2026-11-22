//! O `UserPromptSubmit` no `trama run` de ponta a ponta (I24 do grill do M4b): o binário com
//! `TRAMA_HOME` e HOME temporários, o hook nas settings da instância e o servidor local
//! roteirizado no lugar da Anthropic.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::fs;

use common::anthropic::{message_end, message_start, text_block};
use common::{Cli, Reply, TestServer, output, stderr, stdout};
use serde_json::json;

/// Grava as settings da instância com um hook `UserPromptSubmit` na forma shell.
fn prompt_hook(cli: &Cli, command: &str) {
    fs::create_dir_all(cli.instance()).unwrap();
    fs::write(
        cli.instance().join("settings.json"),
        json!({ "hooks": { "UserPromptSubmit": [{
            "hooks": [{ "type": "command", "command": command }],
        }] } })
        .to_string(),
    )
    .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_prompt_the_hook_refuses_exits_with_3_and_the_reason_and_records_no_thread() {
    let server = TestServer::start().await;
    let cli = Cli::new();
    prompt_hook(&cli, "echo 'o prompt tem um token' >&2; exit 2");

    let run = output(cli.trama(&server).args(["run", "meu token é abc"])).await;

    assert_eq!(run.status.code(), Some(3), "{}", stderr(&run));
    assert_eq!(stdout(&run), "");
    assert!(
        stderr(&run).lines().any(|line| line
            == "erro: um hook UserPromptSubmit recusou o prompt, que não foi enviado: o prompt \
                tem um token"),
        "{}",
        stderr(&run)
    );
    let db = cli.db();
    let workspaces = db.list_workspaces().unwrap();
    let threads: usize = workspaces
        .iter()
        .map(|workspace| db.list_threads(workspace.id, false).unwrap().len())
        .sum();
    assert_eq!(threads, 0);
    assert!(
        server
            .requests()
            .iter()
            .all(|request| request.path != "/v1/messages")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_context_a_hook_adds_shows_on_stderr_and_reaches_the_model() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(
        message_start("msg_1", 12) + &text_block(0, &["Olá."]) + &message_end("end_turn", 3),
    ));
    let cli = Cli::new();
    prompt_hook(&cli, "echo 'hoje é sexta'");

    let run = output(cli.trama(&server).args(["run", "Oi"])).await;

    assert_eq!(run.status.code(), Some(0), "{}", stderr(&run));
    assert_eq!(stdout(&run), "Olá.\n");
    assert!(
        stderr(&run).lines().any(|line| line
            == "· hook UserPromptSubmit `echo 'hoje é sexta'` acrescentou contexto: hoje é sexta"),
        "{}",
        stderr(&run)
    );
    let sent = server
        .requests()
        .into_iter()
        .find(|request| request.path == "/v1/messages")
        .unwrap()
        .json();
    assert_eq!(
        sent["messages"][0]["content"][1]["text"],
        "<system-reminder>\nUserPromptSubmit hook additional context: hoje é sexta\n</system-reminder>"
    );
}
