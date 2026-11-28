//! A saída do `trama run` redigida (J17): o stdout, em texto e em `--json`, e o stderr, com o
//! resumo da tool, os avisos e as mensagens de falha, não trazem o valor de um segredo do cofre
//! nem um token achado por padrão.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use common::anthropic::{api_error, error_event, message_end, message_start, text_block};
use common::app::App;
use common::{Cli, Reply, TestServer, output, output_with_stdin, stderr, stdout, tool_use_block};
use serde_json::{Value, json};
use tokio::process::Command;

const VALUE: &str = "valor-do-cofre-0123456789";
const MARKER: &str = "[redacted:API_TOKEN]";

/// Um token do GitHub sintético, montado por partes.
fn github() -> String {
    ["ghp_", "aB3dE5fG7hJ9kL1mN3pQ5rS7tU9vW1xY3zA5"].concat()
}

/// Se o texto traz algum pedaço de seis caracteres do valor ou do token.
fn leaks(text: &str) -> bool {
    let token = github();
    [VALUE, token.as_str()].iter().any(|secret| {
        secret
            .as_bytes()
            .windows(6)
            .any(|part| text.contains(std::str::from_utf8(part).unwrap()))
    })
}

/// A instância com o valor no cofre.
async fn with_secret() -> Cli {
    let cli = Cli::new();
    let set = output_with_stdin(
        cli.auth().args(["secret", "set", "API_TOKEN"]),
        &format!("{VALUE}\n"),
    )
    .await;
    assert_eq!(set.status.code(), Some(0), "{}", stderr(&set));
    cli
}

/// O `trama` da instância, com a chave do cofre e a Anthropic no servidor local.
fn trama(cli: &Cli, server: &TestServer) -> Command {
    let mut command = cli.trama(server);
    command.env("TRAMA_CREDENTIALS_KEY_FILE", cli.key_file());
    command
}

#[tokio::test(flavor = "multi_thread")]
async fn the_reply_and_the_tool_summary_come_out_redacted() {
    let server = TestServer::start().await;
    let cli = with_secret().await;
    let token = github();
    let (head, tail) = VALUE.split_at(10);
    server.reply(Reply::sse(
        message_start("msg_1", 10)
            + &text_block(0, &[&format!("Vou ler {head}"), &format!("{tail}.")])
            + &tool_use_block(
                1,
                "toolu_1",
                "terminal",
                &json!({ "command": format!("echo {token}") }),
            )
            + &message_end("tool_use", 5),
    ));
    server.reply(Reply::sse(
        message_start("msg_2", 10)
            + &text_block(0, &[&format!("Saiu {token} e {VALUE}.")])
            + &message_end("end_turn", 1),
    ));

    let run = output(trama(&cli, &server).args(["run", "Leia"])).await;

    assert_eq!(run.status.code(), Some(0), "{}", stderr(&run));
    let (out, err) = (stdout(&run), stderr(&run));
    assert!(!leaks(&out), "{out}");
    assert!(!leaks(&err), "{err}");
    assert!(out.contains(&format!("Vou ler {MARKER}.")), "{out}");
    assert!(
        out.contains(&format!("Saiu [redacted:github-token] e {MARKER}.")),
        "{out}"
    );
    assert!(err.contains("echo [redacted:github-token]"), "{err}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failure_message_comes_out_redacted_in_the_stderr_and_in_json() {
    let server = TestServer::start().await;
    let cli = with_secret().await;
    let message = format!("a chave {VALUE} não vale");
    server.reply(api_error(400, "invalid_request_error", &message));
    server.reply(api_error(400, "invalid_request_error", &message));

    let text = output(trama(&cli, &server).args(["run", "Oi"])).await;
    let json = output(trama(&cli, &server).args(["run", "--json", "Oi"])).await;

    assert_eq!(text.status.code(), Some(1));
    let err = stderr(&text);
    assert!(!leaks(&err), "{err}");
    assert!(err.contains(&format!("a chave {MARKER} não vale")), "{err}");
    assert_eq!(json.status.code(), Some(1));
    let out = stdout(&json);
    assert!(!leaks(&out), "{out}");
    assert!(!leaks(&stderr(&json)), "{}", stderr(&json));
    let result: Value = serde_json::from_str(&out).unwrap();
    assert!(
        result["failure"]["message"]
            .as_str()
            .unwrap()
            .contains(&format!("a chave {MARKER} não vale")),
        "{result}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_retry_warning_comes_out_redacted_in_the_stderr() {
    retry_warning(false).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_retry_warning_from_the_open_app_comes_out_redacted_in_the_stderr() {
    retry_warning(true).await;
}

async fn retry_warning(through_app: bool) {
    let server = TestServer::start().await;
    let cli = with_secret().await;
    let _app = if through_app {
        Some(App::open(&cli, &server).await)
    } else {
        None
    };
    server.reply(Reply::sse(
        message_start("msg_1", 10)
            + &text_block(0, &["Olá. "])
            + &error_event("overloaded_error", &format!("ocupado com {VALUE}")),
    ));
    server.reply(Reply::sse(
        message_start("msg_2", 10) + &text_block(0, &["Pronto."]) + &message_end("end_turn", 1),
    ));

    let run = output(trama(&cli, &server).args(["run", "Oi"])).await;

    assert_eq!(run.status.code(), Some(0), "{}", stderr(&run));
    let err = stderr(&run);
    assert!(!leaks(&err), "{err}");
    assert!(err.contains(&format!("ocupado com {MARKER}")), "{err}");
}
