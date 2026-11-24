//! O Ctrl-C do `trama run` de ponta a ponta (H22): o primeiro cancela o turno e o processo sai
//! com 130; o segundo sai na hora, sem esperar o cancelamento, e deixa o turno para a reserva
//! vencida encerrar (H10).

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::sync::Arc;
use std::time::Duration;

use common::anthropic::{block_start, delta, message_start};
use common::{
    Cli, Ending, PATIENCE, Piece, Reply, TestServer, default_catalog, interrupt, read_until,
};
use rusqlite::{Connection, TransactionBehavior};
use serde_json::json;
use tokio::io::AsyncReadExt;
use tokio::process::Child;
use tokio::sync::Notify;
use trama_core::{ContentBlock, Role, TurnState};

const CANCELLING: &str = "cancelando o turno (outro Ctrl-C sai agora)";

async fn starting(cli: &Cli, server: &TestServer) -> (Child, Arc<Notify>) {
    let mut command = cli.trama(server);
    let release = Arc::new(Notify::new());
    let mut catalog = default_catalog();
    catalog.body.insert(0, Piece::Wait(Arc::clone(&release)));
    server.always("GET", "/v1/models", catalog);
    let child = command.args(["run", "Oi"]).spawn().unwrap();
    tokio::time::timeout(PATIENCE, async {
        while server.fixed_requests().is_empty() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("o trama não pediu o catálogo");
    (child, release)
}

#[tokio::test(flavor = "multi_thread")]
async fn the_second_ctrl_c_exits_even_while_the_turn_is_being_prepared() {
    let server = TestServer::start().await;
    let cli = Cli::new();
    let (mut child, _release) = starting(&cli, &server).await;
    let mut stderr = child.stderr.take().unwrap();

    interrupt(&child);
    read_until(&mut stderr, CANCELLING).await;
    interrupt(&child);
    let run = tokio::time::timeout(PATIENCE, child.wait_with_output())
        .await
        .unwrap()
        .unwrap();
    let mut rest = String::new();
    stderr.read_to_string(&mut rest).await.unwrap();

    assert_eq!(run.status.code(), Some(130), "{rest}");
    assert!(rest.contains("saindo sem esperar o turno"), "{rest}");
    assert!(server.requests().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn the_first_ctrl_c_during_preparation_cancels_the_turn_when_it_opens() {
    let server = TestServer::start().await;
    server.reply(hanging());
    let cli = Cli::new();
    let (mut child, release) = starting(&cli, &server).await;
    let mut stderr = child.stderr.take().unwrap();

    interrupt(&child);
    read_until(&mut stderr, CANCELLING).await;
    release.notify_one();
    let run = tokio::time::timeout(PATIENCE, child.wait_with_output())
        .await
        .unwrap()
        .unwrap();
    let mut rest = String::new();
    stderr.read_to_string(&mut rest).await.unwrap();

    assert_eq!(run.status.code(), Some(130), "{rest}");
    let db = cli.db();
    let workspace = db.list_workspaces().unwrap()[0].id;
    let thread = db.list_threads(workspace, false).unwrap()[0].id;
    assert_eq!(
        db.load_transcript(thread).unwrap().turns[0].turn.state,
        TurnState::Cancelled
    );
}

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
    let messages: Vec<_> = common::conversation(&record.messages)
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
    let mut stderr = child.stderr.take().unwrap();

    // Com a escrita do banco presa por outra conexão, o cancelamento não consegue fechar o turno.
    let mut lock = Connection::open(cli.instance().join("trama.db")).unwrap();
    let held = lock
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    interrupt(&child);
    read_until(&mut stderr, CANCELLING).await;
    interrupt(&child);
    let run = tokio::time::timeout(PATIENCE, child.wait_with_output())
        .await
        .unwrap()
        .unwrap();
    drop(held);

    let mut rest = String::new();
    stderr.read_to_string(&mut rest).await.unwrap();
    assert_eq!(run.status.code(), Some(130), "{rest}");
    assert!(rest.contains("· saindo sem esperar o turno"), "{rest}");
    let db = cli.db();
    let workspace = db.list_workspaces().unwrap()[0].id;
    let thread = db.list_threads(workspace, false).unwrap()[0].id;
    let turn = db.open_turn(thread).unwrap().unwrap();
    assert_eq!(turn.state, TurnState::Streaming);
    assert!(db.turn_lease(turn.id).unwrap().is_some());
}
