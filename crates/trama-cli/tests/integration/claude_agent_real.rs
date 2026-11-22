//! O `trama run` no Claude Agent real (`claude-agent-acp`). Desligado por padrão: usa a conta
//! Claude logada no agente.
//!
//! ```sh
//! TRAMA_CLAUDE_ACP_EXECUTABLE=/caminho/absoluto/claude-agent-acp \
//!     cargo test -p trama-cli --test integration -- --ignored claude_agent_real::
//! ```
//!
//! Sem `TRAMA_CLAUDE_ACP_EXECUTABLE`, o teste avisa e passa sem subir o agente. O agente sobe com
//! o ambiente do login shell da pessoa, na pasta home dela, onde está o login do Claude.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use common::{Cli, output, stderr, stdout};

#[tokio::test(flavor = "multi_thread")]
#[ignore = "sobe o claude-agent-acp real com a conta Claude; rode com TRAMA_CLAUDE_ACP_EXECUTABLE e --ignored"]
async fn trama_run_answers_a_turn_in_the_real_claude_agent() {
    let Ok(executable) = std::env::var("TRAMA_CLAUDE_ACP_EXECUTABLE") else {
        eprintln!("TRAMA_CLAUDE_ACP_EXECUTABLE is not set; skipping the real agent test");
        return;
    };
    let cli = Cli::new();
    let mut command = cli.bare();
    for name in ["HOME", "SHELL", "USER", "LOGNAME", "TMPDIR"] {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }

    let run = output(
        command
            .env("TRAMA_HOME", cli.instance())
            .env("TRAMA_CLAUDE_ACP_EXECUTABLE", executable)
            .args([
                "run",
                "--model",
                "claude-agent/default",
                "Responda só com a palavra trama, em minúsculas, sem usar tools.",
            ]),
    )
    .await;

    assert_eq!(run.status.code(), Some(0), "{}", stderr(&run));
    assert_eq!(stdout(&run).trim(), "trama", "{}", stderr(&run));
}
