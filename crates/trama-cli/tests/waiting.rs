//! O limite de uso com horário de volta no `trama run` (H07): o processo fica aberto, mostra no
//! stderr quando o turno continua, e um Ctrl-C durante a espera cancela o turno.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

mod common;

use std::time::SystemTime;

use common::anthropic::api_error;
use common::{Cli, PATIENCE, TestServer, interrupt, read_until};
use tokio::io::AsyncReadExt;
use trama_core::TurnState;

#[tokio::test(flavor = "multi_thread")]
async fn a_usage_limit_with_a_return_time_shows_when_the_turn_continues_and_ctrl_c_cancels_it() {
    let server = TestServer::start().await;
    server.reply(api_error(429, "rate_limit_error", "limite de uso").header("retry-after", "3600"));
    let cli = Cli::new();
    let asked = SystemTime::now();
    let mut child = cli.trama(&server).args(["run", "Oi"]).spawn().unwrap();
    let mut stderr = child.stderr.take().unwrap();

    let mut shown = read_until(&mut stderr, "(Ctrl-C cancela)").await;
    interrupt(&child);
    stderr.read_to_string(&mut shown).await.unwrap();
    let run = tokio::time::timeout(PATIENCE, child.wait_with_output())
        .await
        .unwrap()
        .unwrap();

    assert_eq!(run.status.code(), Some(130), "{shown}");
    assert_eq!(String::from_utf8(run.stdout).unwrap(), "");
    let line = shown
        .lines()
        .find(|line| line.starts_with("· limite de uso: o turno continua em "))
        .unwrap_or_else(|| panic!("o horário não apareceu: {shown}"));
    let at = line
        .trim_start_matches("· limite de uso: o turno continua em ")
        .trim_end_matches(" (Ctrl-C cancela)");
    let at = jiff::fmt::strtime::parse("%Y-%m-%d %H:%M:%S %:z", at)
        .unwrap()
        .to_timestamp()
        .unwrap();
    let hour_later = jiff::Timestamp::try_from(asked).unwrap().as_second() + 3_600;
    assert!(
        (hour_later - 5..=hour_later + 60).contains(&at.as_second()),
        "{line}"
    );
    assert!(shown.contains("· turno cancelado"), "{shown}");
    let db = cli.db();
    let workspace = db.list_workspaces().unwrap()[0].id;
    let thread = db.list_threads(workspace, false).unwrap()[0].id;
    let transcript = db.load_transcript(thread).unwrap();
    assert_eq!(transcript.turns[0].turn.state, TurnState::Cancelled);
    assert_eq!(server.requests().len(), 1);
}
