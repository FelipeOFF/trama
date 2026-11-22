//! O `trama run` no Antigravity CLI real (`agy acp`), declarado nas settings (H35). Desligado por
//! padrão: usa a conta logada no `agy` da pessoa.
//!
//! ```sh
//! cargo test -p trama-cli --test integration -- --ignored antigravity_real::
//! ```
//!
//! O `agy` precisa estar no `PATH` do login shell. `TRAMA_AGY_MODEL` escolhe o modelo do turno,
//! `default` sem ela. O agente sobe com o ambiente do login shell da pessoa, na pasta home dela,
//! onde está o login do `agy`.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use common::{Cli, output, stderr, stdout};
use serde_json::json;

#[tokio::test(flavor = "multi_thread")]
#[ignore = "sobe o agy real com a conta da pessoa; rode com --ignored"]
async fn trama_run_answers_a_turn_in_the_real_antigravity_cli() {
    let cli = Cli::new();
    std::fs::create_dir_all(cli.instance()).unwrap();
    std::fs::write(
        cli.instance().join("settings.json"),
        json!({"agents": {"agy": {"command": "agy", "args": ["acp"]}}}).to_string(),
    )
    .unwrap();
    let model = std::env::var("TRAMA_AGY_MODEL").unwrap_or_else(|_| "default".to_owned());
    let mut command = cli.bare();
    for name in ["HOME", "SHELL", "USER", "LOGNAME", "TMPDIR"] {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }

    let run = output(command.env("TRAMA_HOME", cli.instance()).args([
        "run",
        "--model",
        &format!("agy/{model}"),
        "Responda só com a palavra trama, em minúsculas, sem usar tools.",
    ]))
    .await;

    assert_eq!(run.status.code(), Some(0), "{}", stderr(&run));
    assert_eq!(stdout(&run).trim(), "trama", "{}", stderr(&run));
}
