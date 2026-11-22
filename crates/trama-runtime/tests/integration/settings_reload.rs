//! O hot reload das settings pela API do runtime (H53): uma mudança no `settings.json` da instância
//! ou do workspace vale a partir da próxima rodada do turno em andamento, venha ela da
//! `trama_settings`, do terminal ou da pessoa, e um arquivo que fica inválido deixa o processo com a
//! última versão válida dele, com um aviso.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::fs;
use std::path::Path;

use common::anthropic::{message_end, message_start, text_block};
use common::{Env, Recorded, Reply, TestServer, default_catalog, finish, next, tool_use_block};
use serde_json::{Value, json};
use trama_core::{StopReason, TurnState};
use trama_runtime::{ModelSpec, Prompt, TurnEvent, TurnHandle};

/// O texto que o terminal devolve quando o comando passa do limite de `millis`.
fn timed_out(millis: u64) -> String {
    format!(
        "Command timed out after {millis} ms and was killed. Its cleanup may not have run, so \
         locks, temporary files or partial changes it left behind can break later commands."
    )
}

/// A resposta do modelo que pede a tool `name` com `input`, na chamada `id`.
fn calls(id: &str, name: &str, input: &Value) -> Reply {
    Reply::sse(
        message_start(&format!("msg_{id}"), 10)
            + &tool_use_block(0, id, name, input)
            + &message_end("tool_use", 5),
    )
}

/// A resposta do modelo que encerra o turno.
fn done() -> Reply {
    Reply::sse(
        message_start("msg_fim", 10) + &text_block(0, &["Pronto."]) + &message_end("end_turn", 1),
    )
}

/// O resultado da chamada `id` que o request leva ao modelo: o texto e se ela falhou.
fn result(request: &Recorded, id: &str) -> (String, bool) {
    let body = request.json();
    let found = body["messages"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|message| message["content"].as_array().cloned().unwrap_or_default())
        .find(|block| block["type"] == "tool_result" && block["tool_use_id"] == id)
        .unwrap_or_else(|| panic!("o request não leva o resultado de {id}: {body}"));
    (
        found["content"].as_str().unwrap().to_owned(),
        found["is_error"].as_bool().unwrap(),
    )
}

const fn completed() -> TurnState {
    TurnState::Completed {
        stop: StopReason::EndTurn,
    }
}

/// Os problemas de cada aviso de settings que não valem, na ordem dos eventos.
fn rejected(events: &[TurnEvent]) -> Vec<&Vec<String>> {
    events
        .iter()
        .filter_map(|event| match event {
            TurnEvent::SettingsRejected { problems } => Some(problems),
            _ => None,
        })
        .collect()
}

fn write(file: &Path, settings: &Value) {
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, settings.to_string()).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_setting_changed_by_trama_settings_holds_from_the_next_round_of_the_same_turn() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let set = json!({
        "op": "set", "path": "/terminal/max_timeout_ms", "value": 300, "scope": "instance",
    });
    server.reply(calls("toolu_1", "trama_settings", &set));
    server.reply(calls(
        "toolu_2",
        "terminal",
        &json!({ "command": "sleep 2" }),
    ));
    server.reply(done());

    let (_, outcome) = finish(env.start("Limite o terminal").await).await;

    assert_eq!(outcome.turn.state, completed());
    let requests = server.requests();
    let (changed, failed) = result(&requests[1], "toolu_1");
    assert!(!failed, "{changed}");
    assert!(
        changed.contains("takes effect right away, from the next round of this turn"),
        "{changed}"
    );
    assert_eq!(result(&requests[2], "toolu_2"), (timed_out(300), true));
}

/// O limite do terminal na versão válida das settings. O comando que muda o arquivo roda sob ele:
/// o limite é folgado para esse comando terminar com a máquina carregada, e um comando parado só
/// sai pelo limite.
const LIMIT: u64 = 5_000;

/// Um comando que só termina pelo limite do terminal.
const STUCK: &str = "sleep 600";

/// O comando que grava `content` no arquivo, como o modelo faria pelo terminal.
fn overwrite(file: &Path, content: &str) -> Value {
    json!({ "command": format!("printf '%s' '{content}' > '{}'", file.display()) })
}

#[tokio::test(flavor = "multi_thread")]
async fn a_settings_file_that_turns_invalid_keeps_its_last_valid_version_and_warns_once() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let file = env.runtime.instance().settings();
    write(&file, &json!({ "terminal": { "max_timeout_ms": LIMIT } }));
    let invalid = r#"{ "terminal": { "max_timeout_ms": "muito" } }"#;
    server.reply(calls("toolu_1", "terminal", &overwrite(&file, invalid)));
    server.reply(calls("toolu_2", "terminal", &json!({ "command": STUCK })));
    server.reply(calls("toolu_3", "terminal", &json!({ "command": STUCK })));
    server.reply(done());

    let (events, outcome) = finish(env.start("Mude as settings").await).await;

    assert_eq!(outcome.turn.state, completed());
    let requests = server.requests();
    assert_eq!(result(&requests[2], "toolu_2"), (timed_out(LIMIT), true));
    assert_eq!(result(&requests[3], "toolu_3"), (timed_out(LIMIT), true));
    let warnings = rejected(&events);
    assert_eq!(warnings.len(), 1, "{events:?}");
    assert_eq!(warnings[0].len(), 1, "{warnings:?}");
    let problem = &warnings[0][0];
    assert!(problem.contains("`terminal.max_timeout_ms`"), "{problem}");
    assert!(problem.contains(&file.display().to_string()), "{problem}");
}

/// O comando do terminal que espera o arquivo `go` aparecer.
fn wait_for(go: &Path) -> Value {
    json!({ "command": format!("while [ ! -e '{}' ]; do sleep 0.05; done", go.display()) })
}

/// Lê os eventos do turno até a primeira tool começar.
async fn until_a_tool_starts(handle: &mut TurnHandle) {
    loop {
        match next(handle).await {
            Some(TurnEvent::ToolStarted { .. }) => return,
            Some(_) => {}
            None => panic!("o turno terminou antes de a tool começar"),
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_provider_the_person_changes_answers_the_next_request_with_the_message_queued_meanwhile()
{
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    server.always("GET", "/a/v1/models", default_catalog());
    let file = env.runtime.instance().settings();
    let at = |path: &str| {
        let base_url = format!("{}{path}", server.base_url());
        json!({ "providers": { "meu": { "api": "messages", "base_url": base_url } } })
    };
    write(&file, &at("/a"));
    let go = env.dir.path().join("pode-seguir");
    server.reply(calls("toolu_1", "terminal", &wait_for(&go)));
    server.reply(done());
    let opened = env.runtime.open_workspace(env.project()).await.unwrap();
    let prompt = Prompt::text("Espere").with_model(ModelSpec::new("meu", "claude-opus-5-5"));
    let mut handle = env
        .runtime
        .start_thread(opened.opened.checkout.id, prompt)
        .await
        .unwrap();
    until_a_tool_starts(&mut handle).await;

    write(&file, &at("/b"));
    let other = env.other_runtime(&server, |options| options).await;
    let sent = other
        .prompt_thread(handle.thread(), Prompt::text("E mais isto"))
        .await
        .unwrap();
    assert!(sent.queued().is_some(), "o prompt devia entrar na fila");
    fs::write(&go, "").unwrap();
    let (_, outcome) = finish(handle).await;

    assert_eq!(outcome.turn.state, completed());
    let requests = server.requests();
    let paths: Vec<&str> = requests
        .iter()
        .map(|request| request.path.as_str())
        .collect();
    assert_eq!(paths, ["/a/v1/messages", "/b/v1/messages"]);
    assert!(
        requests[1].json()["messages"]
            .to_string()
            .contains("E mais isto"),
        "{}",
        requests[1].json()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn values_the_turn_cannot_use_keep_what_it_had_and_warn_once_each() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    server.always("GET", "/a/v1/models", default_catalog());
    let file = env.runtime.instance().settings();
    let base_url = format!("{}/a", server.base_url());
    write(
        &file,
        &json!({ "providers": { "meu": { "api": "messages", "base_url": base_url } } }),
    );
    let go = env.dir.path().join("pode-seguir");
    server.reply(calls("toolu_1", "terminal", &wait_for(&go)));
    server.reply(calls("toolu_2", "terminal", &json!({ "command": "true" })));
    server.reply(done());
    let opened = env.runtime.open_workspace(env.project()).await.unwrap();
    let prompt = Prompt::text("Espere").with_model(ModelSpec::new("meu", "claude-opus-5-5"));
    let mut handle = env
        .runtime
        .start_thread(opened.opened.checkout.id, prompt)
        .await
        .unwrap();
    until_a_tool_starts(&mut handle).await;

    write(
        &file,
        &json!({
            "providers": { "meu": { "api": "messages" } },
            "compaction": { "jev": { "timeout_secs": 1e300 } },
        }),
    );
    fs::write(&go, "").unwrap();
    let (events, outcome) = finish(handle).await;

    assert_eq!(outcome.turn.state, completed());
    let paths: Vec<String> = server.requests().into_iter().map(|r| r.path).collect();
    assert_eq!(paths, ["/a/v1/messages"; 3]);
    let warnings: Vec<String> = rejected(&events)
        .into_iter()
        .map(|problems| problems.join("\n"))
        .collect();
    assert_eq!(warnings.len(), 2, "{warnings:?}");
    assert!(
        warnings[0].contains("`compaction.jev.timeout_secs`"),
        "{warnings:?}"
    );
    assert!(warnings[1].contains("`providers.meu`"), "{warnings:?}");
    assert!(warnings[1].contains("base_url"), "{warnings:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_settings_file_that_can_no_longer_be_read_keeps_its_last_valid_version() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let file = env.runtime.instance().settings();
    write(&file, &json!({ "terminal": { "max_timeout_ms": LIMIT } }));
    let replace = format!("rm '{0}' && mkdir '{0}'", file.display());
    server.reply(calls("toolu_1", "terminal", &json!({ "command": replace })));
    server.reply(calls("toolu_2", "terminal", &json!({ "command": STUCK })));
    server.reply(done());

    let (events, outcome) = finish(env.start("Troque o arquivo").await).await;

    assert_eq!(outcome.turn.state, completed());
    assert_eq!(
        result(&server.requests()[2], "toolu_2"),
        (timed_out(LIMIT), true)
    );
    let warnings = rejected(&events);
    assert_eq!(warnings.len(), 1, "{events:?}");
    let problem = &warnings[0][0];
    assert!(
        problem.contains("não foi possível ler as settings"),
        "{problem}"
    );
    assert!(problem.contains(&file.display().to_string()), "{problem}");
}
