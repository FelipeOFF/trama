//! As duas parcelas da gravação de cache no `--json` do `trama run` e do `trama thread show`, com o
//! fuso fixo pelo `TZ`.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use common::anthropic::{cache_usage, message_end, message_start_with, text_block};
use common::{Cli, Reply, TestServer, output, stderr, stdout};
use serde_json::{Value, json};
use trama_core::ThreadId;

fn cached_answer() -> Reply {
    Reply::sse(
        message_start_with("msg_1", cache_usage(100, 30, 50, Some((20, 30))))
            + &text_block(0, &["Oi"])
            + &message_end("end_turn", 7),
    )
}

/// Roda `trama run --json` no fuso de São Paulo e devolve o resultado.
async fn run_json(cli: &Cli, server: &TestServer, args: &[&str]) -> Value {
    let run = output(
        cli.trama(server)
            .env("TZ", "America/Sao_Paulo")
            .args(["run", "--json"])
            .args(args),
    )
    .await;
    assert_eq!(run.status.code(), Some(0), "{}", stderr(&run));
    serde_json::from_str(&stdout(&run)).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_run_json_brings_the_two_parcels_next_to_the_total() {
    let server = TestServer::start().await;
    server.reply(cached_answer());
    let cli = Cli::new();

    let result = run_json(&cli, &server, &["Oi"]).await;

    assert_eq!(
        result["usage"],
        json!({
            "input": 100, "output": 7, "cache_read": 30,
            "cache_write": 50, "cache_write_5m": 20, "cache_write_1h": 30,
        })
    );
    let thread: ThreadId = result["thread"].as_str().unwrap().parse().unwrap();
    let records = cli.db().request_usage(thread).unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].usage.cache_write, 50);
}

#[tokio::test(flavor = "multi_thread")]
async fn thread_show_json_brings_the_parcels_and_null_for_a_turn_from_before_them() {
    let server = TestServer::start().await;
    server.reply(cached_answer());
    server.reply(cached_answer());
    let cli = Cli::new();
    let first = run_json(&cli, &server, &["Oi"]).await;
    let thread = first["thread"].as_str().unwrap().to_owned();
    run_json(&cli, &server, &["--thread", &thread, "De novo"]).await;
    // O primeiro turno fica como um gravado antes do registro de uso, sem as parcelas.
    let conn = rusqlite::Connection::open(cli.instance().join("trama.db")).unwrap();
    conn.execute(
        "UPDATE turns SET cache_write_5m_tokens = NULL, cache_write_1h_tokens = NULL
         WHERE turn_index = 0",
        [],
    )
    .unwrap();

    let show = output(
        cli.trama(&server)
            .args(["thread", "show", "--json", &thread]),
    )
    .await;

    assert_eq!(show.status.code(), Some(0), "{}", stderr(&show));
    let shown: Value = serde_json::from_str(&stdout(&show)).unwrap();
    assert_eq!(
        shown["turns"][0]["usage"],
        json!({
            "input": 100, "output": 7, "cache_read": 30,
            "cache_write": 50, "cache_write_5m": null, "cache_write_1h": null,
        })
    );
    assert_eq!(
        shown["turns"][1]["usage"],
        json!({
            "input": 100, "output": 7, "cache_read": 30,
            "cache_write": 50, "cache_write_5m": 20, "cache_write_1h": 30,
        })
    );
}
