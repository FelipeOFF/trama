//! As settings no `trama` de ponta a ponta (H44, H46): o `trama run` recusa um arquivo fora do
//! schema com a chave e o arquivo.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

mod common;

use std::fs;
use std::path::{Path, PathBuf};

use common::{Cli, TestServer, output, stderr};
use serde_json::{Value, json};

fn write_settings(file: &Path, settings: &Value) {
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, settings.to_string()).unwrap();
}

fn workspace_file(cli: &Cli) -> PathBuf {
    cli.project().join(".trama").join("settings.json")
}

#[tokio::test(flavor = "multi_thread")]
async fn a_run_with_a_settings_file_outside_the_schema_exits_with_two_naming_the_key_and_the_file()
{
    let server = TestServer::start().await;
    let cli = Cli::new();
    write_settings(
        &workspace_file(&cli),
        &json!({ "terminal": { "max_timeout": 1_000 } }),
    );

    let run = output(cli.trama(&server).args(["run", "Oi"])).await;

    assert_eq!(run.status.code(), Some(2), "{}", stderr(&run));
    let error = stderr(&run);
    assert!(error.contains("`terminal`"), "{error}");
    assert!(
        error.contains("a chave `max_timeout` não existe"),
        "{error}"
    );
    assert!(error.contains(".trama/settings.json"), "{error}");
    assert!(error.contains("`max_timeout_ms`"), "{error}");
    assert!(server.requests().is_empty());
}
