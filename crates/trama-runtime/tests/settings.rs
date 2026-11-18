//! As settings pela API do runtime (H31): as da instância, sobrescritas chave por chave pelas do
//! workspace, com os valores dados na hora por cima, e cada chave lida com o tipo dela.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

mod common;

use std::fs;
use std::path::Path;

use common::{Env, TestServer};
use serde::Deserialize;
use serde_json::{Value, json};
use trama_core::WorkspaceId;
use trama_runtime::{RuntimeError, Settings, SettingsError};

fn write(file: &Path, settings: &Value) {
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, settings.to_string()).unwrap();
}

/// O workspace do projeto, aberto.
async fn workspace(env: &Env) -> WorkspaceId {
    let opened = env.runtime.open_workspace(env.project()).await.unwrap();
    opened.opened.workspace.id
}

#[derive(Debug, PartialEq, Eq, Deserialize)]
struct Sandbox {
    enabled: bool,
    #[serde(default)]
    paths: Vec<String>,
}

#[tokio::test]
async fn the_workspace_overrides_the_instance_key_by_key_and_values_given_now_override_both() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let workspace = workspace(&env).await;
    write(
        &env.runtime.instance().settings(),
        &json!({
            "model": "anthropic/claude-opus-5-5",
            "auto_resume": false,
            "sandbox": { "paths": ["/tmp"], "enabled": false },
            "compaction": { "method": "jev" },
        }),
    );
    write(
        &env.project().join(".trama").join("settings.json"),
        &json!({
            "sandbox": { "enabled": true },
            "compaction": null,
            "terminal": { "timeout_ms": 5_000 },
        }),
    );

    let settings = env.runtime.settings(workspace).await.unwrap();
    let flagged = settings.clone().with("sandbox.enabled", json!(false));

    assert_eq!(
        settings.get::<String>("model").unwrap().as_deref(),
        Some("anthropic/claude-opus-5-5")
    );
    assert_eq!(settings.get::<bool>("auto_resume").unwrap(), Some(false));
    assert_eq!(settings.get::<bool>("sandbox.enabled").unwrap(), Some(true));
    assert_eq!(
        settings.get::<Sandbox>("sandbox").unwrap(),
        Some(Sandbox {
            enabled: true,
            paths: vec!["/tmp".to_owned()]
        })
    );
    assert_eq!(
        settings.get::<u64>("terminal.timeout_ms").unwrap(),
        Some(5_000)
    );
    assert_eq!(settings.get::<String>("compaction.method").unwrap(), None);
    assert_eq!(settings.get::<bool>("nao.existe").unwrap(), None);
    assert_eq!(flagged.get::<bool>("sandbox.enabled").unwrap(), Some(false));
    assert_eq!(
        flagged.get::<u64>("terminal.timeout_ms").unwrap(),
        Some(5_000)
    );
    assert_eq!(settings.keys("sandbox"), ["enabled", "paths"]);
    assert!(settings.keys("model").is_empty());
}

#[tokio::test]
async fn without_settings_files_no_key_has_a_value() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let workspace = workspace(&env).await;

    let settings = env.runtime.settings(workspace).await.unwrap();

    assert_eq!(settings.get::<String>("model").unwrap(), None);
    assert!(settings.keys("providers").is_empty());
}

#[tokio::test]
async fn a_value_of_the_wrong_type_is_refused_with_the_key_and_the_file() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let workspace = workspace(&env).await;
    let file = env.project().join(".trama").join("settings.json");
    write(&file, &json!({ "sandbox": { "enabled": "sim" } }));

    let settings = env.runtime.settings(workspace).await.unwrap();
    let refused = settings.get::<bool>("sandbox.enabled");
    let given_now = Settings::default()
        .with("sandbox.enabled", json!(3))
        .get::<bool>("sandbox.enabled");

    match refused {
        Err(SettingsError::Invalid {
            key,
            file: Some(from),
            ..
        }) => {
            assert_eq!(key, "sandbox.enabled");
            assert!(from.ends_with(".trama/settings.json"), "{from:?}");
        }
        other => panic!("a chave foi aceita: {other:?}"),
    }
    let error = given_now.unwrap_err();
    assert!(
        matches!(&error, SettingsError::Invalid { file: None, .. }),
        "{error:?}"
    );
    assert!(error.to_string().contains("`sandbox.enabled`"), "{error}");
}

#[tokio::test]
async fn a_settings_file_that_is_not_a_json_object_is_refused_with_its_path() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let workspace = workspace(&env).await;
    let instance = env.runtime.instance().settings();

    for content in ["{ \"model\": ", "[1, 2]"] {
        fs::write(&instance, content).unwrap();

        let refused = env.runtime.settings(workspace).await;

        match refused {
            Err(RuntimeError::Settings(SettingsError::Malformed { path, .. })) => {
                assert_eq!(path, instance);
            }
            other => panic!("as settings foram aceitas: {other:?}"),
        }
    }
    fs::remove_file(&instance).unwrap();
    fs::create_dir(&instance).unwrap();
    let unreadable = env.runtime.settings(workspace).await;
    assert!(
        matches!(
            &unreadable,
            Err(RuntimeError::Settings(SettingsError::Read { .. }))
        ),
        "{unreadable:?}"
    );
}

#[test]
fn a_settings_fifo_is_refused_without_waiting_for_a_writer() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    let fifo = common::fifo::Fifo::new(path.clone());
    let (sent, received) = std::sync::mpsc::channel();
    let reader = std::thread::spawn(move || {
        sent.send(Settings::load([path])).unwrap();
    });

    let result = received.recv_timeout(std::time::Duration::from_secs(1));
    drop(fifo);
    reader.join().unwrap();

    let error = result
        .expect("as settings ficaram esperando um escritor")
        .unwrap_err();
    assert!(matches!(error, SettingsError::Read { source, .. }
        if source.kind() == std::io::ErrorKind::InvalidInput));
}

#[test]
fn linked_settings_still_load_and_invalid_utf8_is_still_a_read_error() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    let link = dir.path().join("linked.json");
    fs::write(&path, r#"{"model":"anthropic/model"}"#).unwrap();
    std::os::unix::fs::symlink(&path, &link).unwrap();

    let settings = Settings::load([&link]).unwrap();
    assert_eq!(
        settings.get::<String>("model").unwrap().as_deref(),
        Some("anthropic/model")
    );

    fs::write(&path, [0xff]).unwrap();
    assert!(
        matches!(Settings::load([&link]), Err(SettingsError::Read { source, .. })
        if source.kind() == std::io::ErrorKind::InvalidData)
    );
}
