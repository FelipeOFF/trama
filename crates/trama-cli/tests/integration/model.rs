//! O modelo do `trama run` de ponta a ponta (H17, H31): o `--model`, a setting da instância e a
//! do workspace, e os códigos de saída de um modelo que não existe ou sem credencial.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::fs;
use std::path::Path;

use common::anthropic::{listed, listed_thinking, listing, message_end, message_start, text_block};
use common::{Cli, Reply, TestServer, output, stderr, stdout};
use serde_json::{Value, json};
use trama_core::{Effort, ModelRef};

fn hello() -> Reply {
    Reply::sse(message_start("msg_1", 12) + &text_block(0, &["Olá"]) + &message_end("end_turn", 7))
}

fn write_settings(file: &Path, settings: &Value) {
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, settings.to_string()).unwrap();
}

/// O modelo do último turno de cada thread do workspace do projeto.
fn thread_models(cli: &Cli) -> Vec<ModelRef> {
    let db = cli.db();
    let workspace = db.list_workspaces().unwrap()[0].id;
    let mut threads = db.list_threads(workspace, false).unwrap();
    threads.reverse();
    threads
        .iter()
        .map(|thread| {
            let transcript = db.load_transcript(thread.id).unwrap();
            transcript.turns.last().unwrap().turn.model.clone()
        })
        .collect()
}

fn anthropic(model: &str) -> ModelRef {
    ModelRef::new("anthropic", model)
}

#[tokio::test(flavor = "multi_thread")]
async fn the_model_flag_chooses_the_model_and_its_effort_and_the_thread_records_it() {
    let server = TestServer::start().await;
    let cli = Cli::new();
    let mut command = cli.trama(&server);
    let mut continuation = cli.trama(&server);
    server.always(
        "GET",
        "/v1/models",
        listing(vec![listed_thinking(
            "claude-sonnet-5-5",
            64_000,
            &["low", "high"],
        )]),
    );
    server.reply(hello());
    server.reply(hello());

    let run = output(command.args([
        "run",
        "--model",
        "anthropic/claude-sonnet-5-5[effort=low]",
        "Oi",
    ]))
    .await;

    assert_eq!(run.status.code(), Some(0), "{}", stderr(&run));
    assert_eq!(stdout(&run), "Olá\n");
    let body = server.requests()[0].json();
    assert_eq!(body["model"], "claude-sonnet-5-5");
    assert_eq!(body["max_tokens"], 64_000);
    assert_eq!(body["output_config"], json!({ "effort": "low" }));
    assert_eq!(
        thread_models(&cli),
        [ModelRef {
            effort: Some(Effort::Low),
            ..anthropic("claude-sonnet-5-5")
        }]
    );
    let continued = output(continuation.args(["run", "--continue", "Continue"])).await;
    assert_eq!(continued.status.code(), Some(0), "{}", stderr(&continued));
    let continued_body = server.requests()[1].json();
    assert_eq!(continued_body["model"], "claude-sonnet-5-5");
    assert_eq!(continued_body["output_config"], json!({ "effort": "low" }));
}

#[tokio::test(flavor = "multi_thread")]
async fn without_the_flag_the_workspace_setting_wins_over_the_instance_one() {
    let server = TestServer::start().await;
    let cli = Cli::new();
    let mut first = cli.trama(&server);
    let mut second = cli.trama(&server);
    server.always(
        "GET",
        "/v1/models",
        listing(vec![
            listed("da-instancia", 10_000),
            listed("do-workspace", 20_000),
        ]),
    );
    server.reply(hello());
    server.reply(hello());
    write_settings(
        &cli.instance().join("settings.json"),
        &json!({ "model": "anthropic/da-instancia" }),
    );

    let instance = output(first.args(["run", "Oi"])).await;
    write_settings(
        &cli.project().join(".trama").join("settings.json"),
        &json!({ "model": "anthropic/do-workspace" }),
    );
    let workspace = output(second.args(["run", "Oi"])).await;

    assert_eq!(instance.status.code(), Some(0), "{}", stderr(&instance));
    assert_eq!(workspace.status.code(), Some(0), "{}", stderr(&workspace));
    let requests = server.requests();
    assert_eq!(requests[0].json()["max_tokens"], 10_000);
    assert_eq!(requests[1].json()["max_tokens"], 20_000);
    assert_eq!(
        thread_models(&cli),
        [anthropic("da-instancia"), anthropic("do-workspace")]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_model_that_does_not_exist_exits_with_two_and_the_reason() {
    let server = TestServer::start().await;
    let cli = Cli::new();
    let cases = [
        ("claude-opus-5-5", "provider/model-id"),
        ("anthropic/claude-opus-5-5[effort=enorme]", "`enorme`"),
        ("nao-existe/modelo", "`nao-existe`"),
        ("anthropic/modelo-que-nao-existe", "`modelo-que-nao-existe`"),
    ];

    for (model, reason) in cases {
        let run = output(cli.trama(&server).args(["run", "--model", model, "Oi"])).await;

        assert_eq!(run.status.code(), Some(2), "{model}: {}", stderr(&run));
        assert!(stderr(&run).contains(reason), "{model}: {}", stderr(&run));
        assert_eq!(stdout(&run), "");
    }
    write_settings(
        &cli.instance().join("settings.json"),
        &json!({ "model": 5 }),
    );
    let settings = output(cli.trama(&server).args(["run", "Oi"])).await;
    assert_eq!(settings.status.code(), Some(2), "{}", stderr(&settings));
    assert!(
        stderr(&settings).contains("`model`"),
        "{}",
        stderr(&settings)
    );
    assert!(server.requests().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_provider_without_a_credential_fails_the_turn_as_authentication() {
    let server = TestServer::start().await;
    let cli = Cli::new();

    let run = output(
        cli.trama(&server)
            .args(["run", "--json", "--model", "openai/gpt-5.5", "Oi"]),
    )
    .await;

    assert_eq!(run.status.code(), Some(1), "{}", stderr(&run));
    let result: Value = serde_json::from_str(&stdout(&run)).unwrap();
    assert_eq!(result["state"], "failed");
    assert_eq!(result["failure"]["category"], "authentication");
    assert!(
        result["failure"]["message"]
            .as_str()
            .unwrap()
            .contains("OPENAI_API_KEY"),
        "{result}"
    );
    assert_eq!(
        thread_models(&cli),
        [ModelRef {
            provider_id: "openai".to_owned(),
            model_id: "gpt-5.5".to_owned(),
            effort: None,
        }]
    );
}
