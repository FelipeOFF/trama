//! O título da thread no `trama run` (H19): o processo espera o pedido que corre em paralelo com o
//! turno antes de sair, inclusive quando o prompt só entra na fila, e o pedido não muda o desfecho
//! do turno.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::sync::Arc;
use std::time::Duration;

use common::anthropic::{message_end, message_start, text_block};
use common::{
    Cli, PATIENCE, Piece, Reply, TestServer, interrupt, output, read_until, stderr, stdout,
};
use serde_json::json;
use tokio::io::AsyncReadExt;
use tokio::sync::Notify;

fn answer(text: &str) -> Reply {
    Reply::sse(message_start("msg_1", 12) + &text_block(0, &[text]) + &message_end("end_turn", 3))
}

/// A resposta do pedido de título, que só começa depois de `pause`.
fn titled(title: &str, pause: Duration) -> Reply {
    let json = json!({ "title": title, "summary": "Um oi.", "keywords": ["oi"], "intents": ["cumprimentar"] });
    let mut reply = answer(&json.to_string());
    reply.body.insert(0, Piece::Pause(pause));
    reply
}

/// O título da única thread da instância.
fn title(cli: &Cli) -> Option<String> {
    let db = cli.db();
    let workspace = db.list_workspaces().unwrap()[0].id;
    db.list_threads(workspace, false).unwrap()[0].title.clone()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_run_waits_for_the_thread_title_before_it_exits() {
    let server = TestServer::start().await;
    server.reply(answer("Olá."));
    server.side_reply(titled("Cumprimenta o agente", Duration::from_millis(500)));
    let cli = Cli::new();

    let run = output(cli.trama(&server).args(["run", "Oi"])).await;

    assert_eq!(run.status.code(), Some(0), "{}", stderr(&run));
    assert_eq!(stdout(&run), "Olá.\n");
    assert_eq!(server.side_requests().len(), 1);
    assert_eq!(title(&cli).as_deref(), Some("Cumprimenta o agente"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_ctrl_c_while_waiting_for_the_title_exits_with_the_code_of_the_turn() {
    let server = TestServer::start().await;
    server.reply(answer("Olá."));
    let release = Arc::new(Notify::new());
    let mut held = titled("Cumprimenta o agente", Duration::ZERO);
    held.body.insert(0, Piece::Wait(Arc::clone(&release)));
    server.side_reply(held);
    let cli = Cli::new();
    let mut child = cli.trama(&server).args(["run", "Oi"]).spawn().unwrap();
    let mut stdout = child.stdout.take().unwrap();
    let mut printed = Vec::new();
    tokio::time::timeout(PATIENCE, async {
        while !printed.ends_with("Olá.\n".as_bytes()) {
            let mut chunk = [0; 64];
            let read = stdout.read(&mut chunk).await.unwrap();
            assert!(read > 0, "o trama fechou o stdout antes da resposta");
            printed.extend_from_slice(&chunk[..read]);
        }
    })
    .await
    .expect("o turno não terminou a tempo");
    // O desfecho já saiu no stdout: o processo espera o título, cujo pedido já chegou ao servidor.
    tokio::time::timeout(PATIENCE, async {
        while server.side_requests().is_empty() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("o pedido de título não chegou ao servidor");

    interrupt(&child);
    let status = tokio::time::timeout(PATIENCE, child.wait())
        .await
        .expect("o trama não saiu com o Ctrl-C")
        .unwrap();

    stdout.read_to_end(&mut printed).await.unwrap();

    assert_eq!(status.code(), Some(0));
    assert_eq!(String::from_utf8(printed).unwrap(), "Olá.\n");
    assert_eq!(title(&cli), None);
    release.notify_one();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_run_whose_prompt_goes_to_the_queue_waits_for_the_title_before_it_exits() {
    let server = TestServer::start().await;
    let release = Arc::new(Notify::new());
    server.reply(
        Reply::sse(message_start("msg_1", 12) + &text_block(0, &["Primeira"]))
            .then(Piece::Wait(Arc::clone(&release)))
            .then(Piece::Bytes(message_end("end_turn", 3).into_bytes())),
    );
    server.reply(answer("Segunda"));
    server.side_reply(titled("Cumprimenta o agente", Duration::ZERO));
    server.side_reply(titled("Pede mais uma resposta", Duration::from_millis(500)));
    let cli = Cli::new();
    let mut first = cli.trama(&server).args(["run", "Oi"]).spawn().unwrap();
    let mut shown = read_until(first.stdout.as_mut().unwrap(), "Primeira").await;
    tokio::time::timeout(PATIENCE, async {
        while title(&cli).is_none() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("o título do primeiro envio não chegou");
    let db = cli.db();
    let workspace = db.list_workspaces().unwrap()[0].id;
    let thread = db.list_threads(workspace, false).unwrap()[0].id.to_string();

    let queued = output(
        cli.trama(&server)
            .args(["run", "--thread", &thread, "Mais uma"]),
    )
    .await;
    let renamed = title(&cli);
    release.notify_one();
    let ran = tokio::time::timeout(PATIENCE, first.wait_with_output())
        .await
        .expect("o primeiro trama não terminou a tempo")
        .unwrap();

    assert_eq!(queued.status.code(), Some(0), "{}", stderr(&queued));
    assert!(
        stderr(&queued).contains("a mensagem ficou na fila"),
        "{}",
        stderr(&queued)
    );
    assert_eq!(renamed.as_deref(), Some("Pede mais uma resposta"));
    assert_eq!(server.side_requests().len(), 2);
    assert_eq!(ran.status.code(), Some(0), "{}", stderr(&ran));
    shown.push_str(&stdout(&ran));
    assert_eq!(shown, "Primeira\nSegunda\n");
}
