//! O Ctrl-C do `trama run` de ponta a ponta (H22): o primeiro cancela o turno e o processo sai
//! com 130; o segundo sai na hora, sem esperar o cancelamento, e deixa o turno para a reserva
//! vencida encerrar (H10).

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

mod common;

use std::time::{Duration, Instant};

use common::anthropic::{block_start, delta, message_start};
use common::{Cli, Ending, PATIENCE, Reply, TestServer, interrupt, read_until};
use rusqlite::{Connection, TransactionBehavior};
use serde_json::json;
use tokio::io::AsyncReadExt;
use trama_core::{ContentBlock, Role, TurnState};

/// Uma resposta que manda "Olá" e para, com a conexão aberta, até o turno desistir dela.
fn hanging() -> Reply {
    Reply::sse(
        message_start("msg_1", 12)
            + &block_start(0, json!({ "type": "text", "text": "" }))
            + &delta(0, json!({ "type": "text_delta", "text": "Olá" })),
    )
    .ending(Ending::Hang)
}

fn text(text: &str) -> Vec<ContentBlock> {
    vec![ContentBlock::Text {
        text: text.to_owned(),
    }]
}

#[tokio::test(flavor = "multi_thread")]
async fn the_first_ctrl_c_cancels_the_turn_keeps_the_partial_and_exits_with_130() {
    let server = TestServer::start().await;
    server.reply(hanging());
    let cli = Cli::new();
    let mut child = cli.trama(&server).args(["run", "Oi"]).spawn().unwrap();
    let mut stdout = child.stdout.take().unwrap();

    let mut shown = read_until(&mut stdout, "Olá").await;
    interrupt(&child);
    stdout.read_to_string(&mut shown).await.unwrap();
    let run = tokio::time::timeout(PATIENCE, child.wait_with_output())
        .await
        .unwrap()
        .unwrap();

    let stderr = String::from_utf8(run.stderr).unwrap();
    assert_eq!(run.status.code(), Some(130), "{stderr}");
    assert_eq!(shown, "Olá\n");
    assert!(stderr.contains("· turno cancelado"), "{stderr}");
    let db = cli.db();
    let workspace = db.list_workspaces().unwrap()[0].id;
    let thread = db.list_threads(workspace, false).unwrap()[0].id;
    let transcript = db.load_transcript(thread).unwrap();
    let record = &transcript.turns[0];
    assert_eq!(record.turn.state, TurnState::Cancelled);
    let messages: Vec<_> = record
        .messages
        .iter()
        .map(|message| (message.role, message.content.clone()))
        .collect();
    assert_eq!(
        messages,
        [(Role::User, text("Oi")), (Role::Assistant, text("Olá"))]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_second_ctrl_c_exits_at_once_and_leaves_the_turn_reserved() {
    let server = TestServer::start().await;
    server.reply(hanging());
    let cli = Cli::new();
    let mut child = cli.trama(&server).args(["run", "Oi"]).spawn().unwrap();
    let mut stdout = child.stdout.take().unwrap();
    read_until(&mut stdout, "Olá").await;

    // Com a escrita do banco presa por outra conexão, o cancelamento não consegue fechar o turno.
    let mut lock = Connection::open(cli.instance().join("trama.db")).unwrap();
    let held = lock
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    interrupt(&child);
    tokio::time::sleep(Duration::from_millis(300)).await;
    let sent = Instant::now();
    interrupt(&child);
    let run = tokio::time::timeout(PATIENCE, child.wait_with_output())
        .await
        .unwrap()
        .unwrap();
    let waited = sent.elapsed();
    drop(held);

    let stderr = String::from_utf8(run.stderr).unwrap();
    assert_eq!(run.status.code(), Some(130), "{stderr}");
    assert!(waited < Duration::from_secs(3), "{waited:?}");
    assert!(stderr.contains("· saindo sem esperar o turno"), "{stderr}");
    let db = cli.db();
    let workspace = db.list_workspaces().unwrap()[0].id;
    let thread = db.list_threads(workspace, false).unwrap()[0].id;
    let turn = db.open_turn(thread).unwrap().unwrap();
    assert_eq!(turn.state, TurnState::Streaming);
    assert!(db.turn_lease(turn.id).unwrap().is_some());
}
