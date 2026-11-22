#![cfg(test)]

//! O Gemini CLI sob o Trama (I49, I61, I62): o processo sobe confiando na pasta e com o arquivo
//! de settings de sistema do Trama, e cada sessão grava nele as settings dela antes do
//! `session/new`, que é quando o Gemini CLI o lê.

use crate::common;

use std::path::Path;

use common::{CHECKOUT, FakeAgent, Script, within};
use serde_json::{Map, Value, json};
use trama_acp::{Agent, GEMINI_SETTINGS_ENV, GeminiOverlay, SessionSetup};
use trama_core::ThreadId;

fn overlay(settings: &Value) -> GeminiOverlay {
    GeminiOverlay {
        settings: settings.as_object().cloned().unwrap_or_else(Map::new),
    }
}

fn read(path: &Path) -> Value {
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

#[tokio::test]
async fn the_gemini_cli_starts_trusting_the_folder_and_reading_the_settings_file_of_the_trama() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("system-settings.json");
    let fake = FakeAgent::new(Script::new().handshake());
    let command = fake
        .declared_command()
        .arg("--acp")
        .arg("--skip-trust")
        .gemini_cli(&file);

    within(Agent::start(command)).await.unwrap();

    let launch = &fake.launched()[0];
    let trust = launch.args.iter().filter(|arg| *arg == "--skip-trust");
    assert_eq!(trust.count(), 1, "{:?}", launch.args);
    assert_eq!(
        launch.env.get(GEMINI_SETTINGS_ENV),
        Some(&file.display().to_string())
    );

    let fake = FakeAgent::new(Script::new().handshake());
    within(Agent::start(fake.declared_command().gemini_cli(&file)))
        .await
        .unwrap();
    assert_eq!(fake.launched()[0].args.last().unwrap(), "--skip-trust");
}

#[tokio::test]
async fn each_session_writes_its_settings_to_the_file_before_the_session_new() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("system-settings.json");
    let (first, second) = (
        dir.path().join("first.json"),
        dir.path().join("second.json"),
    );
    let fake = FakeAgent::v1(
        Script::new()
            .handshake_v1()
            .expect("session/new")
            .copy_env_file(GEMINI_SETTINGS_ENV, &first)
            .reply(json!({"sessionId": "s1"}))
            .expect("session/new")
            .copy_env_file(GEMINI_SETTINGS_ENV, &second)
            .reply(json!({"sessionId": "s2"})),
    );
    let agent = within(Agent::start(fake.declared_command().gemini_cli(&file)))
        .await
        .unwrap();
    let hooks = json!({"hooks": {"SessionEnd": [{"hooks": [
        {"type": "command", "command": "limpa"},
    ]}]}});

    within(
        agent.open_session(&SessionSetup::new(ThreadId::new(), CHECKOUT).gemini(overlay(&hooks))),
    )
    .await
    .unwrap();
    within(agent.open_session(&SessionSetup::new(ThreadId::new(), CHECKOUT)))
        .await
        .unwrap();

    assert_eq!(read(&first), hooks);
    assert_eq!(read(&second), json!({}));
    assert_eq!(read(&file), json!({}));
}

#[tokio::test]
async fn another_agent_gets_no_settings_file() {
    let fake = FakeAgent::new(Script::new().handshake());

    within(Agent::start(fake.declared_command())).await.unwrap();

    assert_eq!(fake.launched()[0].env.get(GEMINI_SETTINGS_ENV), None);
}
