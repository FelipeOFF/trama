//! As definições das tools de arquivo, de busca e do terminal como o provider roteirizado as
//! recebe no corpo do request: o nome, a descrição e o schema de cada uma ficam fixos nos JSON
//! desta pasta, para que mover a implementação de crate não mude o que o modelo vê.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;

use std::fs;

use common::anthropic::{message_end, message_start, text_block};
use common::{Env, Reply, TestServer, finish, openai};
use serde_json::{Value, json};
use trama_runtime::Prompt;

/// As tools cuja implementação mora no crate compartilhado, sem a forma de edição que cada
/// modelo deixa de fora.
const MOVED: [&str; 6] = [
    "read_file",
    "list_directory",
    "grep",
    "edit_file",
    "apply_patch",
    "terminal",
];

/// As definições que o Claude, sem tool call livre, recebe.
const ANTHROPIC: &str = include_str!("tool_definitions/anthropic.json");

/// As definições que o GPT, com tool call livre, recebe.
const OPENAI: &str = include_str!("tool_definitions/openai.json");

/// Um projeto com a Anthropic e a `OpenAI` no mesmo servidor roteirizado.
async fn project() -> (TestServer, Env) {
    let server = TestServer::start().await;
    let variables = [
        ("ANTHROPIC_API_KEY".to_owned(), "chave-anthropic".to_owned()),
        ("ANTHROPIC_BASE_URL".to_owned(), server.base_url()),
        ("OPENAI_API_KEY".to_owned(), "chave-openai".to_owned()),
        ("TRAMA_DISABLE_OPENAI_WEBSOCKET".to_owned(), "1".to_owned()),
    ];
    let env = Env::with(&server, move |options| {
        options.with_env(move |name| {
            variables
                .iter()
                .find(|(variable, _)| variable == name)
                .map(|(_, value)| value.clone())
        })
    })
    .await;
    let settings = json!({ "providers": { "openai": {
        "base_url": server.base_url(),
        "catalog_url": format!("{}/chatgpt", server.base_url()),
    } } });
    fs::write(env.runtime.instance().settings(), settings.to_string()).unwrap();
    server.always("GET", "/models", openai::listing(&["gpt-5.5"]));
    server.always("GET", "/chatgpt/models", openai::catalog(vec![]));
    (server, env)
}

/// Roda um turno sem tools numa thread nova com o modelo.
async fn turn(env: &Env, model: &str) {
    let opened = env.runtime.open_workspace(env.project()).await.unwrap();
    let prompt = Prompt::text("Oi").with_model(model.parse().unwrap());
    let handle = env
        .runtime
        .start_thread(opened.opened.checkout.id, prompt)
        .await
        .unwrap();
    finish(handle).await;
}

/// As tools movidas do primeiro request para `path`, na ordem do request.
fn moved(server: &TestServer, path: &str) -> Value {
    let request = server
        .requests()
        .into_iter()
        .find(|request| request.method == "POST" && request.path == path)
        .unwrap();
    let tools = request.json()["tools"].as_array().unwrap().clone();
    Value::Array(
        tools
            .into_iter()
            .filter(|tool| MOVED.contains(&tool["name"].as_str().unwrap_or_default()))
            .collect(),
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn the_file_search_and_terminal_tools_reach_the_model_with_the_same_definitions() {
    let (server, env) = project().await;
    server.reply(Reply::sse(
        message_start("msg_1", 10) + &text_block(0, &["Oi."]) + &message_end("end_turn", 1),
    ));
    server.reply(Reply::sse(
        openai::created("resp_1")
            + &openai::message_item(0, "msg_1", &["Oi."])
            + &openai::completed(
                "resp_1",
                json!([openai::message_json("msg_1", "Oi.")]),
                openai::usage_json(3, 0, 2),
            ),
    ));

    turn(&env, "anthropic/claude-opus-5-5").await;
    turn(&env, "openai/gpt-5.5").await;

    let anthropic: Value = serde_json::from_str(ANTHROPIC).unwrap();
    let openai: Value = serde_json::from_str(OPENAI).unwrap();
    assert_eq!(moved(&server, "/v1/messages"), anthropic);
    assert_eq!(moved(&server, "/responses"), openai);
}
