//! O `SessionEnd` no `trama run` de ponta a ponta (I08 do grill do M4b): o binário com
//! `TRAMA_HOME` e HOME temporários, o hook nas settings da instância e o servidor local
//! roteirizado no lugar da Anthropic. O processo fecha o runtime ao sair, inclusive depois do
//! Ctrl-C, e o hook roda uma vez para a thread que ele executou.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::fs;
use std::path::Path;

use common::anthropic::{block_start, delta, message_end, message_start, text_block};
use common::{Cli, Ending, PATIENCE, Reply, TestServer, interrupt, output, read_until, stderr};
use serde_json::{Value, json};
use tokio::io::AsyncReadExt;

/// Grava as settings da instância com um hook `SessionEnd` que acrescenta cada entrada a `file`,
/// e depois dele os `others`, todos com um prazo folgado.
fn session_end_hook(cli: &Cli, file: &Path, others: &[&str]) {
    fs::create_dir_all(cli.instance()).unwrap();
    let recording = format!("input=$(cat); echo \"$input\" >> '{}'", file.display());
    let hooks: Vec<Value> = std::iter::once(recording.as_str())
        .chain(others.iter().copied())
        // O `timeout` estende o orçamento do SessionEnd, de 1,5 s, para a máquina carregada.
        .map(|command| json!({ "type": "command", "command": command, "timeout": 60 }))
        .collect();
    fs::write(
        cli.instance().join("settings.json"),
        json!({ "hooks": { "SessionEnd": [{ "hooks": hooks }] } }).to_string(),
    )
    .unwrap();
}

/// Cada entrada que o hook acrescentou a `file`.
fn inputs(file: &Path) -> Vec<Value> {
    fs::read_to_string(file)
        .unwrap_or_else(|error| panic!("o SessionEnd não rodou: {error}"))
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

/// A única thread da instância.
fn only_thread(cli: &Cli) -> String {
    let db = cli.db();
    let workspace = db.list_workspaces().unwrap()[0].id;
    db.list_threads(workspace, false).unwrap()[0].id.to_string()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_run_fires_session_end_for_its_thread_when_it_exits() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(
        message_start("msg_1", 12) + &text_block(0, &["Olá."]) + &message_end("end_turn", 3),
    ));
    let cli = Cli::new();
    let file = cli.instance().join("session_end.jsonl");
    session_end_hook(&cli, &file, &["echo 'sem rede' >&2; exit 1"]);

    let run = output(cli.trama(&server).args(["run", "Oi"])).await;

    assert_eq!(run.status.code(), Some(0), "{}", stderr(&run));
    assert!(
        stderr(&run)
            .lines()
            .any(|line| line.contains("hook SessionEnd em other")
                && line.contains("falhou")
                && line.contains("sem rede")),
        "{}",
        stderr(&run)
    );
    let inputs = inputs(&file);
    assert_eq!(inputs.len(), 1, "{inputs:?}");
    assert_eq!(inputs[0]["hook_event_name"], "SessionEnd");
    assert_eq!(inputs[0]["reason"], "other");
    assert_eq!(inputs[0]["session_id"], only_thread(&cli));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_run_cancelled_by_ctrl_c_still_fires_session_end() {
    let server = TestServer::start().await;
    server.reply(
        Reply::sse(
            message_start("msg_1", 12)
                + &block_start(0, json!({ "type": "text", "text": "" }))
                + &delta(0, json!({ "type": "text_delta", "text": "Olá" })),
        )
        .ending(Ending::Hang),
    );
    let cli = Cli::new();
    let file = cli.instance().join("session_end.jsonl");
    session_end_hook(&cli, &file, &[]);
    let mut child = cli.trama(&server).args(["run", "Oi"]).spawn().unwrap();
    let mut stdout = child.stdout.take().unwrap();

    read_until(&mut stdout, "Olá").await;
    interrupt(&child);
    let mut rest = String::new();
    stdout.read_to_string(&mut rest).await.unwrap();
    let run = tokio::time::timeout(PATIENCE, child.wait_with_output())
        .await
        .unwrap()
        .unwrap();

    assert_eq!(run.status.code(), Some(130), "{}", stderr(&run));
    let inputs = inputs(&file);
    assert_eq!(inputs.len(), 1, "{inputs:?}");
    assert_eq!(inputs[0]["session_id"], only_thread(&cli));
}
