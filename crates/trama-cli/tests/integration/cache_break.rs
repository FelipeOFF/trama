//! A quebra de cache no `trama run` de ponta a ponta (J15, J36): a quebra certa vira um aviso no
//! stderr, e toda quebra fica no transcript, visível no `--json` do `trama thread show`.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::fs;

use common::anthropic::{cache_usage, message_end, message_start, message_start_with, text_block};
use common::{Cli, Reply, TestServer, output, stderr, stdout};
use serde_json::{Value, json};

fn cached(read: u64, write: u64) -> Reply {
    Reply::sse(
        message_start_with("msg_1", cache_usage(10, read, write, None))
            + &text_block(0, &["Oi"])
            + &message_end("end_turn", 1),
    )
}

/// Roda o primeiro turno e mais um na mesma thread, e devolve a thread e o stderr do segundo.
async fn two_runs(cli: &Cli, server: &TestServer, between: impl FnOnce()) -> (String, String) {
    let first = output(cli.trama(server).args(["run", "--json", "Oi"])).await;
    assert_eq!(first.status.code(), Some(0), "{}", stderr(&first));
    let result: Value = serde_json::from_str(&stdout(&first)).unwrap();
    let thread = result["thread"].as_str().unwrap().to_owned();
    between();
    let second = output(
        cli.trama(server)
            .args(["run", "--thread", &thread, "De novo"]),
    )
    .await;
    assert_eq!(second.status.code(), Some(0), "{}", stderr(&second));
    (thread, stderr(&second))
}

/// Os blocos `cache` do transcript no `--json` do `trama thread show`.
async fn shown_events(cli: &Cli, server: &TestServer, thread: &str) -> Vec<Value> {
    let show = output(cli.trama(server).args(["thread", "show", "--json", thread])).await;
    assert_eq!(show.status.code(), Some(0), "{}", stderr(&show));
    let shown: Value = serde_json::from_str(&stdout(&show)).unwrap();
    collect_cache_blocks(&shown)
}

fn collect_cache_blocks(value: &Value) -> Vec<Value> {
    match value {
        Value::Object(fields) if fields.get("type") == Some(&json!("cache")) => vec![value.clone()],
        Value::Object(fields) => fields.values().flat_map(collect_cache_blocks).collect(),
        Value::Array(items) => items.iter().flat_map(collect_cache_blocks).collect(),
        _ => Vec::new(),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_certain_break_warns_on_stderr_and_shows_in_the_thread() {
    let server = TestServer::start().await;
    server.reply(cached(0, 500));
    server.reply(cached(0, 520));
    let cli = Cli::new();
    let settings = cli.instance().join("settings.json");

    let (thread, warned) = two_runs(&cli, &server, || {
        let five = json!({ "providers": { "anthropic": { "prompt_cache": { "ttl": "5m" } } } });
        fs::write(&settings, five.to_string()).unwrap();
    })
    .await;

    let line = warned
        .lines()
        .find(|line| line.contains("aviso: quebra de cache: "))
        .unwrap_or_else(|| panic!("sem aviso de quebra: {warned}"));
    assert!(line.contains("TTL mudou"), "{line}");
    assert!(
        // O primeiro turno leva o prompt e o bloco `<checkout-path>` (K40).
        line.contains("mensagens acrescentadas a partir da 3ª"),
        "{line}"
    );
    assert!(line.ends_with("(lidos 0, gravados 520)"), "{line}");
    let events = shown_events(&cli, &server, &thread).await;
    assert_eq!(events.len(), 1, "{events:?}");
    assert_eq!(events[0]["kind"], "break");
    assert_eq!(events[0]["baseline"]["kind"], "observed_cache_activity");
    let ttl = json!({ "reason": "parameter_changed", "parameter": "ttl" });
    assert!(
        events[0]["reasons"].as_array().unwrap().contains(&ttl),
        "{events:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn requests_that_neither_read_nor_wrote_cache_have_neither_a_warning_nor_an_event() {
    let server = TestServer::start().await;
    for _ in 0..2 {
        server.reply(Reply::sse(
            message_start("msg_1", 400) + &text_block(0, &["Oi"]) + &message_end("end_turn", 1),
        ));
    }
    let cli = Cli::new();

    let (thread, warned) = two_runs(&cli, &server, || {}).await;

    assert!(!warned.contains("de cache"), "{warned}");
    assert_eq!(
        shown_events(&cli, &server, &thread).await,
        Vec::<Value>::new()
    );
}
