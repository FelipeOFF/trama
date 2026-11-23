//! O `trama env test` contra um host SSH de verdade, com o `ssh`, o `~/.ssh/config` e o
//! `ssh-agent` de quem roda. Desligado por padrão: conecta a uma máquina real.
//!
//! ```sh
//! TRAMA_TEST_SSH_DESTINATION=usuario@host cargo test -p trama-cli --test integration -- \
//!   --ignored ssh_real::
//! ```
//!
//! O teste confirma a chave do host pelo pseudo-terminal, envia o `trama-remote` do build para
//! `~/.trama-remote/` do host e fecha a conexão no fim. Sem `TRAMA_TEST_SSH_DESTINATION`, ele avisa
//! e passa sem conectar.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use common::pty::Pty;
use common::{Cli, PATIENCE, output, stderr, stdout};

#[tokio::test(flavor = "multi_thread")]
#[ignore = "conecta a um host SSH real; rode com TRAMA_TEST_SSH_DESTINATION e --ignored"]
async fn env_test_reaches_a_real_ssh_host_after_confirming_the_key() {
    let Ok(destination) = std::env::var("TRAMA_TEST_SSH_DESTINATION") else {
        eprintln!("TRAMA_TEST_SSH_DESTINATION is not set; skipping the real SSH test");
        return;
    };
    let cli = Cli::new();
    let trama = || {
        let mut command = cli.auth();
        // O `~/.ssh/config` e o agente de quem roda o teste.
        for name in ["HOME", "SSH_AUTH_SOCK", "USER"] {
            if let Some(value) = std::env::var_os(name) {
                command.env(name, value);
            }
        }
        command
    };
    let added = output(trama().args(["env", "add", "real", "ssh", &destination])).await;
    assert_eq!(added.status.code(), Some(0), "{}", stderr(&added));

    let pty = Pty::open();
    let mut command = trama();
    command.args(["env", "test", "real"]).stdin(pty.stdin());
    let child = command.spawn().unwrap();
    pty.type_keys(b"s\n");
    let tested = tokio::time::timeout(PATIENCE, child.wait_with_output())
        .await
        .unwrap()
        .unwrap();
    let closed = output(trama().args(["env", "disconnect", "real"])).await;

    assert_eq!(tested.status.code(), Some(0), "{}", stderr(&tested));
    assert!(
        stdout(&tested).contains("responde: trama-remote"),
        "{}",
        stdout(&tested)
    );
    assert_eq!(closed.status.code(), Some(0), "{}", stderr(&closed));
}
