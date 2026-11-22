//! O `trama run` contra a API real da Anthropic. Desligado por padrão: custa tokens.
//!
//! ```sh
//! ANTHROPIC_API_KEY=… cargo test -p trama-cli --test integration -- --ignored anthropic_real::
//! ```
//!
//! Sem `ANTHROPIC_API_KEY`, o teste avisa e passa sem chamar a API.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use common::{Cli, output, stderr, stdout};

#[tokio::test(flavor = "multi_thread")]
#[ignore = "fala com a API real da Anthropic; rode com ANTHROPIC_API_KEY e --ignored"]
async fn trama_run_answers_a_turn_from_the_real_api() {
    let Ok(key) = std::env::var("ANTHROPIC_API_KEY") else {
        eprintln!("ANTHROPIC_API_KEY is not set; skipping the real API test");
        return;
    };
    let cli = Cli::new();

    let run = output(
        cli.bare()
            .env("TRAMA_HOME", cli.instance())
            .env("ANTHROPIC_API_KEY", key)
            .args(["run", "Responda só com a palavra trama, em minúsculas."]),
    )
    .await;

    assert_eq!(run.status.code(), Some(0), "{}", stderr(&run));
    assert_eq!(stdout(&run).trim(), "trama", "{}", stderr(&run));
}
