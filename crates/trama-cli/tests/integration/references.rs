//! As referências `@` do `trama run` de ponta a ponta (J32 e a #118): uma referência ambígua ou
//! forçada sem correspondência é um erro de uso, com a saída 2, sem abrir o turno.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::fs;

use common::{Cli, TestServer, output, stderr, stdout};

/// O projeto com sete `main.rs`.
fn mains(cli: &Cli) {
    for dir in ["src", "a/src", "b/src", "c/src", "d/src", "e/src", "f/src"] {
        let dir = cli.project().join(dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("main.rs"), "fn main() {}").unwrap();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_ambiguous_reference_exits_with_two_and_lists_the_five_best_candidates() {
    let server = TestServer::start().await;
    let cli = Cli::new();
    mains(&cli);

    let run = output(cli.trama(&server).args(["run", "Leia @main.rs"])).await;

    assert_eq!(run.status.code(), Some(2), "{}", stderr(&run));
    assert_eq!(stdout(&run), "");
    let error = stderr(&run);
    let listed: Vec<&str> = error
        .lines()
        .filter_map(|line| line.strip_prefix("  "))
        .collect();
    assert_eq!(
        listed,
        [
            "src/main.rs",
            "a/src/main.rs",
            "b/src/main.rs",
            "c/src/main.rs",
            "d/src/main.rs",
        ],
        "{}",
        stderr(&run)
    );
    assert!(stderr(&run).contains("@main.rs"), "{}", stderr(&run));
    assert!(server.requests().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_forced_reference_without_a_match_exits_with_two_and_says_the_kind_and_the_name() {
    let server = TestServer::start().await;
    let cli = Cli::new();
    mains(&cli);

    let environment = output(
        cli.trama(&server)
            .args(["run", "Deploya em @env:minha_vps"]),
    )
    .await;
    let file = output(cli.trama(&server).args(["run", "Leia @file:nada.rs"])).await;

    assert_eq!(
        environment.status.code(),
        Some(2),
        "{}",
        stderr(&environment)
    );
    assert!(
        stderr(&environment).contains("o ambiente `@env:minha_vps`"),
        "{}",
        stderr(&environment)
    );
    assert_eq!(file.status.code(), Some(2), "{}", stderr(&file));
    assert!(
        stderr(&file).contains("o arquivo `@file:nada.rs`"),
        "{}",
        stderr(&file)
    );
    assert!(server.requests().is_empty());
}
