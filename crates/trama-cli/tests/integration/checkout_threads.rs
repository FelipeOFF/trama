//! O aviso de checkout compartilhado no `trama run` (#127, K07): outra thread com turno aberto e
//! reserva viva no mesmo checkout aparece no stderr com o título e o id curto quando o turno abre.
//! A outra thread é gravada por outra conexão ao banco, como a de outro processo.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;

use std::time::Duration;

use common::anthropic::{message_end, message_start, text_block};
use common::{Cli, Reply, TestServer, output, stderr};
use trama_core::{ContentBlock, LeaseOwnerId, ModelRef};

#[tokio::test(flavor = "multi_thread")]
async fn the_run_of_the_second_thread_shows_the_first_with_its_title_and_short_id() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(
        message_start("msg_1", 12) + &text_block(0, &["Oi"]) + &message_end("end_turn", 1),
    ));
    let cli = Cli::new();
    std::fs::create_dir_all(cli.instance()).unwrap();
    let mut db = cli.db();
    let checkout = db.open_workspace(&cli.project()).unwrap().checkout.id;
    let first = db
        .create_thread(checkout, Some("Refatora o parser"))
        .unwrap();
    let (turn, _) = db
        .submit_prompt(
            first.id,
            vec![ContentBlock::Text {
                text: "trabalhe".to_owned(),
            }],
            ModelRef::new("anthropic", "claude-opus-5-5"),
            first.mutation_version,
        )
        .unwrap()
        .turn()
        .unwrap();
    // O prazo longo só evita que a reserva vença numa máquina carregada.
    db.claim_turn(turn.id, LeaseOwnerId::new(), Duration::from_secs(3_600))
        .unwrap();

    let run = output(cli.trama(&server).args(["run", "Oi"])).await;

    assert_eq!(run.status.code(), Some(0), "{}", stderr(&run));
    let short = &first.id.to_string()[..8];
    let expected = format!(
        "aviso: outras threads têm turno aberto neste checkout e as mudanças podem se cruzar: \
         \"Refatora o parser\" ({short})"
    );
    assert!(stderr(&run).contains(&expected), "{}", stderr(&run));
}
