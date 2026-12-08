//! A redaction do que vai ao modelo por fora do transcript (J17): as instruções do system prompt
//! e a entrada que um hook `prompt` manda ao modelo auxiliar, inclusive o prompt da pessoa no
//! `UserPromptSubmit`. E a conferência de que o valor não fica em lugar nenhum: nem nos bytes do
//! banco, nem no log, nem no request ao provider, nem no que os hooks receberam.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::fmt::Write as _;
use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use common::anthropic::{block_start, delta, message_end, message_start, text_block};
use common::{Env, Reply, TestServer, finish, tool_use_block};
use serde_json::{Value, json};
use trama_core::{HookEvent, StopReason, TurnState};
use trama_hooks::PROMPT_SYSTEM;
use trama_runtime::secrets::SecretName;

const VALUE: &str = "valor-do-cofre-0123456789";
const MARKER: &str = "[redacted:API_TOKEN]";

/// Um token do GitHub sintético, montado por partes.
fn github() -> String {
    ["ghp_", "aB3dE5fG7hJ9kL1mN3pQ5rS7tU9vW1xY3zA5"].concat()
}

/// Se os bytes trazem o valor ou o token.
fn holds(bytes: &[u8]) -> bool {
    let token = github();
    [VALUE.as_bytes(), token.as_bytes()]
        .iter()
        .any(|secret| bytes.windows(secret.len()).any(|part| part == *secret))
}

async fn keep(env: &Env) {
    env.runtime
        .secrets()
        .set(&"API_TOKEN".parse::<SecretName>().unwrap(), VALUE)
        .await
        .unwrap();
}

fn settings(env: &Env, settings: &Value) {
    fs::write(env.runtime.instance().settings(), settings.to_string()).unwrap();
}

/// Se o request é o de um hook `prompt`, pelo system prompt dele.
fn of_hook(request: &common::Recorded) -> bool {
    serde_json::from_slice::<Value>(&request.body).is_ok_and(|body| body["system"] == PROMPT_SYSTEM)
}

/// Os requests que vão à fila à parte: os dos hooks `prompt` e o do título da thread.
fn aside(request: &common::Recorded) -> bool {
    of_hook(request) || common::server::is_title_request(request)
}

fn answer(text: &str) -> Reply {
    Reply::sse(message_start("msg_1", 10) + &text_block(0, &[text]) + &message_end("end_turn", 1))
}

#[tokio::test(flavor = "multi_thread")]
async fn the_instruction_files_reach_the_system_prompt_redacted() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    keep(&env).await;
    fs::write(
        env.project().join("AGENTS.md"),
        format!("Use a chave {VALUE} e o token {}.", github()),
    )
    .unwrap();
    server.reply(answer("Pronto."));

    finish(env.start("Oi").await).await;

    let request = server.requests().last().unwrap().json();
    let system = request["system"].to_string();
    assert!(
        system.contains(&format!(
            "Use a chave {MARKER} e o token [redacted:github-token]."
        )),
        "{system}"
    );
    assert!(!holds(system.as_bytes()), "{system}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_prompt_hook_sends_the_auxiliary_model_the_prompt_of_the_person_redacted() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    keep(&env).await;
    let guard = json!({ "type": "prompt", "prompt": "Recuse senhas: $ARGUMENTS" });
    settings(
        &env,
        &json!({ "hooks": { HookEvent::UserPromptSubmit.as_str(): [{ "hooks": [guard] }] } }),
    );
    server.side(aside, answer(r#"{"ok": true}"#));
    server.reply(answer("Pronto."));

    finish(env.start(&format!("Minha chave é {VALUE}")).await).await;

    let asked: Vec<String> = server
        .side_requests()
        .iter()
        .filter(|request| of_hook(request))
        .map(|request| request.json()["messages"][0]["content"][0]["text"].to_string())
        .collect();
    assert_eq!(asked.len(), 1);
    assert!(
        asked[0].contains(&format!("Minha chave é {MARKER}")),
        "{asked:?}"
    );
    assert!(!holds(asked[0].as_bytes()), "{asked:?}");
}

/// O que os eventos de log do Trama escrevem, num texto só.
#[derive(Clone, Default)]
struct Logs(Arc<Mutex<String>>);

impl Logs {
    fn text(&self) -> String {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn write(&self, line: &str) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push_str(line);
    }
}

struct Fields(String);

impl tracing::field::Visit for Fields {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        let _ = write!(self.0, " {}={value:?}", field.name());
    }
}

impl tracing::Subscriber for Logs {
    fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
        metadata.target().starts_with("trama")
    }

    fn new_span(&self, span: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        let mut fields = Fields(String::new());
        span.record(&mut fields);
        self.write(&fields.0);
        tracing::span::Id::from_u64(1)
    }

    fn record(&self, _: &tracing::span::Id, values: &tracing::span::Record<'_>) {
        let mut fields = Fields(String::new());
        values.record(&mut fields);
        self.write(&fields.0);
    }

    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}

    fn event(&self, event: &tracing::Event<'_>) {
        let mut fields = Fields(String::new());
        event.record(&mut fields);
        self.write(&format!("{}{}\n", event.metadata().target(), fields.0));
    }

    fn enter(&self, _: &tracing::span::Id) {}

    fn exit(&self, _: &tracing::span::Id) {}
}

/// Os bytes de todos os arquivos sob `dir`, com o caminho de cada um que traz o valor.
fn files_holding(dir: &Path) -> Vec<String> {
    let mut found = Vec::new();
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            found.extend(files_holding(&path));
        } else if holds(&fs::read(&path).unwrap_or_default()) {
            found.push(path.display().to_string());
        }
    }
    found
}

#[tokio::test(flavor = "multi_thread")]
async fn the_value_is_nowhere_in_the_database_the_log_the_requests_or_the_hooks() {
    let logs = Logs::default();
    tracing::subscriber::set_global_default(logs.clone()).unwrap();
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    keep(&env).await;
    let token = github();
    fs::write(
        env.project().join("token.txt"),
        format!("token={VALUE}\noutro={token}\n"),
    )
    .unwrap();
    // The end of the turn syncs the checkout to its tree (#205), which keeps the files' contents
    // as they are: the file with the value stays out of it, as a file ignored by git.
    fs::write(env.project().join(".gitignore"), "token.txt\n").unwrap();
    let hooks = tempfile::tempdir().unwrap();
    let record = |file: &str| json!({ "type": "command", "command": format!("cat >> '{}'", hooks.path().join(file).display()) });
    settings(
        &env,
        &json!({ "hooks": {
            "PostToolUse": [{ "matcher": "*", "hooks": [record("post.jsonl")] }],
            "Stop": [{ "hooks": [record("stop.jsonl")] }],
        } }),
    );
    let (head, tail) = VALUE.split_at(10);
    server.reply(Reply::sse(
        message_start("msg_1", 10)
            + &block_start(0, json!({ "type": "text", "text": "" }))
            + &delta(
                0,
                json!({ "type": "text_delta", "text": format!("Lendo {head}") }),
            )
            + &delta(
                0,
                json!({ "type": "text_delta", "text": format!("{tail}.") }),
            )
            + &common::anthropic::block_stop(0)
            + &tool_use_block(
                1,
                "toolu_1",
                "terminal",
                &json!({ "command": "cat token.txt" }),
            )
            + &message_end("tool_use", 5),
    ));
    let (token_head, token_tail) = token.split_at(8);
    server.reply(Reply::sse(
        message_start("msg_2", 10)
            + &text_block(
                0,
                &[
                    &format!("Achei {token_head}"),
                    &format!("{token_tail} e {VALUE}."),
                ],
            )
            + &message_end("end_turn", 1),
    ));

    let (events, outcome) = finish(env.start("Leia o arquivo").await).await;

    assert_eq!(
        outcome.turn.state,
        TurnState::Completed {
            stop: StopReason::EndTurn
        }
    );
    assert!(!holds(format!("{events:?}").as_bytes()), "{events:?}");
    let sent: Vec<u8> = server
        .requests()
        .iter()
        .flat_map(|request| request.body.clone())
        .collect();
    assert!(!holds(&sent), "{}", String::from_utf8_lossy(&sent));
    assert_eq!(files_holding(hooks.path()), Vec::<String>::new());
    let post = fs::read_to_string(hooks.path().join("post.jsonl")).unwrap();
    assert!(post.contains(MARKER), "{post}");
    drop(env.runtime.close().await);
    assert_eq!(files_holding(&env.instance()), Vec::<String>::new());
    let logged = logs.text();
    assert!(!holds(logged.as_bytes()), "{logged}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stop_failure_hook_gets_the_message_of_the_provider_redacted() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    keep(&env).await;
    let hooks = tempfile::tempdir().unwrap();
    let file = hooks.path().join("falha.json");
    settings(
        &env,
        &json!({ "hooks": { "StopFailure": [{ "hooks": [
            { "type": "command", "command": format!("cat > '{}'", file.display()) },
        ] }] } }),
    );
    server.reply(common::anthropic::api_error(
        400,
        "invalid_request_error",
        &format!("a chave {VALUE} não vale"),
    ));

    let (_, outcome) = finish(env.start("Oi").await).await;

    assert!(
        matches!(outcome.turn.state, TurnState::Failed { .. }),
        "{outcome:?}"
    );
    let received = fs::read_to_string(&file).unwrap();
    assert!(!holds(received.as_bytes()), "{received}");
    drop(env.runtime.close().await);
    assert_eq!(files_holding(&env.instance()), Vec::<String>::new());
    assert!(
        received.contains(&format!("a chave {MARKER} não vale")),
        "{received}"
    );
}
