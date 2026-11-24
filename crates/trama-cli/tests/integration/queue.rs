//! A fila e o enviar agora entre dois processos do `trama run` (H08, D15, D16): o segundo
//! `trama run --thread` numa thread com turno aberto põe a mensagem na fila e sai, e o primeiro,
//! dono do turno, a responde; com `--now`, o segundo cancela o turno do primeiro e responde ele
//! mesmo.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::sync::Arc;

use common::anthropic::{block_start, delta, message_end, message_start, text_block};
use common::{
    Cli, Ending, PATIENCE, Piece, Reply, TestServer, default_catalog, interrupt, output,
    read_until, stderr, stdout,
};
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
    common::conversation(&record.messages)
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
async fn a_queued_message_warns_that_the_sandbox_flag_does_not_apply_to_it() {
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
    read_until(first.stdout.as_mut().unwrap(), "Primeira").await;
    let thread = only_thread(&cli).to_string();

    let queued =
        output(
            cli.trama(&server)
                .args(["run", "--sandbox", "--thread", &thread, "Mais uma"]),
        )
        .await;
    release.notify_one();
    let (code, _, first_stderr) = rest(first).await;
    let help = output(cli.trama(&server).args(["run", "--help"])).await;

    assert_eq!(queued.status.code(), Some(0), "{}", stderr(&queued));
    assert!(
        stderr(&queued).contains(
            "o --sandbox não vale para a mensagem na fila: o turno que a lê roda com as settings \
             do processo que o executa"
        ),
        "{}",
        stderr(&queued)
    );
    assert!(!stderr(&queued).contains("--model"), "{}", stderr(&queued));
    assert_eq!(code, Some(0), "{first_stderr}");
    let help = stdout(&help)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    assert!(
        help.contains("Numa thread com turno aberto, o prompt só entra na fila"),
        "{help}"
    );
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

/// Segura o catálogo depois que o processo passou a ouvir Ctrl-C e viu a thread sem turno.
async fn preparing_prompt(
    cli: &Cli,
    server: &TestServer,
    thread: ThreadId,
) -> (Child, Arc<Notify>) {
    let mut command = cli.trama(server);
    let release = Arc::new(Notify::new());
    let mut catalog = default_catalog();
    catalog.body.insert(0, Piece::Wait(Arc::clone(&release)));
    server.always("GET", "/v1/models", catalog);
    let child = command
        .args(["run", "--json", "--thread", &thread.to_string(), "Mais uma"])
        .spawn()
        .unwrap();
    tokio::time::timeout(PATIENCE, async {
        while server.fixed_requests().is_empty() {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("o trama não pediu o catálogo");
    (child, release)
}

#[tokio::test(flavor = "multi_thread")]
async fn ctrl_c_of_a_queued_prompt_exits_with_130_and_keeps_the_message_and_the_other_turn() {
    let server = TestServer::start().await;
    server.reply(answer("Inicial"));
    let cli = Cli::new();
    let initial = output(cli.trama(&server).args(["run", "Oi"])).await;
    assert_eq!(initial.status.code(), Some(0), "{}", stderr(&initial));
    let thread = only_thread(&cli);
    let queued_server = TestServer::start().await;
    let (mut queued, prepared) = preparing_prompt(&cli, &queued_server, thread).await;

    // Outro processo abre o turno enquanto o primeiro prepara o modelo: o envio irá para a fila.
    let release = Arc::new(Notify::new());
    server.reply(
        Reply::sse(message_start("msg_2", 12) + &text_block(0, &["Primeira"]))
            .then(Piece::Wait(Arc::clone(&release)))
            .then(Piece::Bytes(message_end("end_turn", 3).into_bytes())),
    );
    server.reply(answer("Fila respondida"));
    let mut owner = cli
        .trama(&server)
        .args(["run", "--thread", &thread.to_string(), "Continue"])
        .spawn()
        .unwrap();
    read_until(owner.stdout.as_mut().unwrap(), "Primeira").await;
    let db = cli.db();
    let owned = db.open_turn(thread).unwrap().unwrap();

    interrupt(&queued);
    read_until(queued.stderr.as_mut().unwrap(), "cancelando o turno").await;
    prepared.notify_one();
    let (code, queued_stdout, queued_stderr) = rest(queued).await;
    let pending = db.queue(thread).unwrap();
    let still_open = db.open_turn(thread).unwrap().unwrap();
    let cancellation_requested = db.turn_cancel_requested(owned.id).unwrap();
    release.notify_one();
    let (owner_code, owner_stdout, owner_stderr) = rest(owner).await;

    assert_eq!(pending.len(), 1);
    assert_eq!(
        pending[0].content,
        [ContentBlock::Text {
            text: "Mais uma".to_owned()
        }]
    );
    let result: Value = serde_json::from_str(queued_stdout.trim()).unwrap();
    assert_eq!(result["queued"], pending[0].id.to_string());
    assert_eq!(result["thread"], thread.to_string());
    assert_eq!(still_open.id, owned.id);
    assert_eq!(still_open.state, TurnState::Streaming);
    assert!(!cancellation_requested);
    assert_eq!(owner_code, Some(0), "{owner_stderr}");
    assert!(owner_stdout.contains("Fila respondida"), "{owner_stdout}");
    assert!(queued_server.requests().is_empty());
    assert!(db.queue(thread).unwrap().is_empty());
    let transcript = db.load_transcript(thread).unwrap();
    assert_eq!(transcript.turns.len(), 3);
    assert!(
        transcript
            .turns
            .iter()
            .all(|record| matches!(record.turn.state, TurnState::Completed { .. }))
    );
    assert_eq!(code, Some(130), "{queued_stderr}");
}
