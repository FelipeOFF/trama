//! O monitor da máquina no `trama run` de ponta a ponta (K28 do grill do M5b): com a máquina
//! falsa acima do teto, o stderr mostra uma linha `máquina:` quando o nível muda, e não a cada
//! amostra.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::fs;
use std::sync::Arc;

use common::anthropic::{message_end, message_start, text_block};
use common::{Cli, PATIENCE, Piece, Reply, TestServer, read_until};
use serde_json::json;
use tokio::io::AsyncReadExt;
use tokio::sync::Notify;

const ABOVE: &str = "máquina: memória 91% (teto 90%), 1 turno aberto";
const NORMAL: &str = "máquina: uso normal de novo";

/// Troca a amostra da máquina falsa de uma vez: o monitor nunca lê o arquivo pela metade.
fn sample(cli: &Cli, value: &serde_json::Value) {
    let next = cli.machine_sample().with_extension("tmp");
    fs::write(&next, value.to_string()).unwrap();
    fs::rename(next, cli.machine_sample()).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn trama_run_shows_one_machine_line_per_level_change() {
    let server = TestServer::start().await;
    let release = Arc::new(Notify::new());
    let mut reply = Reply::sse(
        message_start("msg_1", 10) + &text_block(0, &["Pronto."]) + &message_end("end_turn", 1),
    );
    reply.body.insert(0, Piece::Wait(Arc::clone(&release)));
    server.reply(reply);
    let cli = Cli::new();
    fs::create_dir_all(cli.instance()).unwrap();
    fs::write(
        cli.instance().join("settings.json"),
        json!({ "machine": { "interval_ms": 5 } }).to_string(),
    )
    .unwrap();
    sample(&cli, &json!({ "memory_percent": 91.0, "cores": 8 }));

    let mut child = cli.trama(&server).args(["run", "Oi"]).spawn().unwrap();
    let mut stderr = child.stderr.take().unwrap();
    let mut shown = read_until(&mut stderr, ABOVE).await;
    sample(&cli, &json!({ "memory_percent": 40.0, "cores": 8 }));
    shown += &read_until(&mut stderr, NORMAL).await;
    release.notify_one();
    let run = tokio::time::timeout(PATIENCE, child.wait_with_output())
        .await
        .unwrap()
        .unwrap();
    stderr.read_to_string(&mut shown).await.unwrap();

    assert_eq!(run.status.code(), Some(0), "{shown}");
    assert_eq!(String::from_utf8_lossy(&run.stdout), "Pronto.\n");
    assert_eq!(shown.matches("máquina:").count(), 2, "{shown}");
    assert!(shown.contains(&format!("· {ABOVE}\n")), "{shown}");
    assert!(shown.contains(&format!("· {NORMAL}\n")), "{shown}");
}
