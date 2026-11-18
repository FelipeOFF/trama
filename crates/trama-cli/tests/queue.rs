//! A fila e o enviar agora entre dois processos do `trama run` (H08, D15, D16): o segundo
//! `trama run --thread` numa thread com turno aberto põe a mensagem na fila e sai, e o primeiro,
//! dono do turno, a responde; com `--now`, o segundo cancela o turno do primeiro e responde ele
//! mesmo.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

mod common;

use std::sync::Arc;

use common::anthropic::{block_start, delta, message_end, message_start, text_block};
use common::{Cli, Ending, PATIENCE, Piece, Reply, TestServer, output, read_until, stderr, stdout};
use serde_json::{Value, json};
use tokio::io::AsyncReadExt;
use tokio::process::Child;
use tokio::sync::Notify;
use trama_core::{ContentBlock, Role, ThreadId, TurnState};
use trama_db::TurnRecord;

/// Uma resposta inteira com `text`, que termina o turno.
fn answer(text: &str) -> Reply {
    Reply::sse(message_start("msg_2", 12) + &text_block(0, &[text]) + &message_end("end_turn", 3))
}

/// A única thread da instância.
fn only_thread(cli: &Cli) -> ThreadId {
    let db = cli.db();
    let workspace = db.list_workspaces().unwrap()[0].id;
    db.list_threads(workspace, false).unwrap()[0].id
}

/// O papel e o texto de cada mensagem do turno.
fn messages(record: &TurnRecord) -> Vec<(Role, String)> {
    record
        .messages
        .iter()
        .map(|message| {
            let text = message
                .content
                .iter()
                .filter_map(|block| match block {
                    ContentBlock::Text { text } => Some(text.as_str()),
                    _ => None,
                })
                .collect();
            (message.role, text)
        })
        .collect()
}

fn pairs(expected: &[(Role, &str)]) -> Vec<(Role, String)> {
    expected
        .iter()
        .map(|(role, text)| (*role, (*text).to_owned()))
        .collect()
}

/// Espera o processo terminar e devolve o código de saída, o stdout e o stderr que sobraram.
async fn rest(child: Child) -> (Option<i32>, String, String) {
    let run = tokio::time::timeout(PATIENCE, child.wait_with_output())
        .await
        .expect("o trama não terminou a tempo")
        .unwrap();
    (
        run.status.code(),
        String::from_utf8(run.stdout).unwrap(),
        String::from_utf8(run.stderr).unwrap(),
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn a_second_run_queues_the_message_and_exits_and_the_first_run_answers_it_in_the_next_turn() {
    let server = TestServer::start().await;
    let release = Arc::new(Notify::new());
    server.reply(
        Reply::sse(message_start("msg_1", 12) + &text_block(0, &["Primeira"]))
            .then(Piece::Wait(Arc::clone(&release)))
            .then(Piece::Bytes(message_end("end_turn", 3).into_bytes())),
    );
    server.reply(answer("Segunda"));
    let cli = Cli::new();
    let mut first = cli.trama(&server).args(["run", "Oi"]).spawn().unwrap();
    let mut shown = read_until(first.stdout.as_mut().unwrap(), "Primeira").await;
    let thread = only_thread(&cli).to_string();

    let queued = output(
        cli.trama(&server)
            .args(["run", "--thread", &thread, "Mais uma"]),
    )
    .await;
    let json = output(cli.trama(&server).args([
        "run",
        "--json",
        "--thread",
        &thread,
        "--model",
        "anthropic/outro",
        "E outra",
    ]))
    .await;
    release.notify_one();
    let mut stdout_rest = String::new();
    first
        .stdout
        .take()
        .unwrap()
        .read_to_string(&mut stdout_rest)
        .await
        .unwrap();
    shown.push_str(&stdout_rest);
    let (code, _, first_stderr) = rest(first).await;

    assert_eq!(queued.status.code(), Some(0), "{}", stderr(&queued));
    assert_eq!(stdout(&queued), "");
    assert!(
        stderr(&queued).contains(&format!(
            "a thread {thread} tem um turno aberto: a mensagem ficou na fila"
        )),
        "{}",
        stderr(&queued)
    );
    assert_eq!(json.status.code(), Some(0), "{}", stderr(&json));
    let result: Value = serde_json::from_str(stdout(&json).trim()).unwrap();
    assert_eq!(result["thread"], thread.as_str());
    assert!(result["queued"].is_string(), "{result}");
    assert!(
        stderr(&json).contains("o --model não vale para a mensagem na fila"),
        "{}",
        stderr(&json)
    );
    assert_eq!(code, Some(0), "{first_stderr}");
    assert_eq!(shown, "Primeira\nSegunda\n");
    assert!(
        first_stderr.contains("· a fila abriu o próximo turno"),
        "{first_stderr}"
    );
    assert!(
        first_stderr.contains("· da fila: Mais uma"),
        "{first_stderr}"
    );
    let transcript = cli.db().load_transcript(thread.parse().unwrap()).unwrap();
    assert_eq!(transcript.turns.len(), 2);
    assert_eq!(
        messages(&transcript.turns[1]),
        pairs(&[
            (Role::User, "Mais uma"),
            (Role::User, "E outra"),
            (Role::Assistant, "Segunda")
        ])
    );
    assert_eq!(server.requests().len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn now_cancels_the_turn_of_the_other_run_keeping_its_partial_and_answers_in_a_new_turn() {
    let server = TestServer::start().await;
    let release = Arc::new(Notify::new());
    server.reply(
        Reply::sse(
            message_start("msg_1", 12)
                + &block_start(0, json!({ "type": "text", "text": "" }))
                + &delta(0, json!({ "type": "text_delta", "text": "Olá" })),
        )
        .then(Piece::Wait(Arc::clone(&release)))
        .then(Piece::Bytes(
            delta(0, json!({ "type": "text_delta", "text": " de novo" })).into_bytes(),
        ))
        .ending(Ending::Hang),
    );
    server.reply(answer("Agora sim"));
    let cli = Cli::new();
    let mut first = cli.trama(&server).args(["run", "Oi"]).spawn().unwrap();
    read_until(first.stdout.as_mut().unwrap(), "Olá").await;
    let thread = only_thread(&cli);
    let db = cli.db();
    tokio::time::timeout(PATIENCE, async {
        while db.load_transcript(thread).unwrap().turns[0].messages.len() < 2 {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("o parcial não foi gravado");

    let now = output(cli.trama(&server).args([
        "run",
        "--now",
        "--thread",
        &thread.to_string(),
        "Pare e faça isto",
    ]))
    .await;
    // O primeiro processo nota o turno cancelado na gravação seguinte do parcial.
    release.notify_one();
    let (code, _, first_stderr) = rest(first).await;

    assert_eq!(now.status.code(), Some(0), "{}", stderr(&now));
    assert_eq!(stdout(&now), "Agora sim\n");
    assert_eq!(code, Some(130), "{first_stderr}");
    assert!(first_stderr.contains("· turno cancelado"), "{first_stderr}");
    let transcript = db.load_transcript(thread).unwrap();
    assert_eq!(transcript.turns.len(), 2);
    assert_eq!(transcript.turns[0].turn.state, TurnState::Cancelled);
    assert_eq!(
        messages(&transcript.turns[0]),
        pairs(&[(Role::User, "Oi"), (Role::Assistant, "Olá")])
    );
    assert_eq!(
        messages(&transcript.turns[1]),
        pairs(&[
            (Role::User, "Pare e faça isto"),
            (Role::Assistant, "Agora sim")
        ])
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn now_without_an_existing_thread_is_a_usage_error() {
    let server = TestServer::start().await;
    let cli = Cli::new();

    let run = output(cli.trama(&server).args(["run", "--now", "Oi"])).await;

    assert_eq!(run.status.code(), Some(2), "{}", stderr(&run));
    assert!(stderr(&run).contains("--thread"), "{}", stderr(&run));
    assert!(server.requests().is_empty());
}
