//! O cadastro dos ambientes remotos pela API do runtime (R17, J46 e a #117): as settings
//! `environments.<nome>` nos dois arquivos, a conferência dos campos nas settings mescladas e o
//! `${NOME}` do `env` de um ambiente, que resolve só no cofre. Nada conecta: o ambiente é só
//! lido das settings.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;

use std::fs;
use std::path::{Path, PathBuf};

use common::{Env, TestServer};
use serde_json::{Map, Value, json};
use trama_runtime::{SettingsError, SettingsSchema, SettingsScope};

fn write(file: &Path, settings: &Value) {
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, settings.to_string()).unwrap();
}

fn object(value: Value) -> Map<String, Value> {
    match value {
        Value::Object(members) => members,
        other => panic!("{other} não é um objeto"),
    }
}

/// A chave e a mensagem de cada problema que o schema acha no arquivo.
fn problems(settings: Value, scope: SettingsScope) -> Vec<(String, String)> {
    SettingsSchema::trama()
        .unwrap()
        .check(&object(settings), scope, Path::new("settings.json"))
        .into_iter()
        .map(|problem| match problem {
            SettingsError::Invalid { key, message, .. } => (key, message),
            other => panic!("não é um valor inválido: {other:?}"),
        })
        .collect()
}

fn workspace_file(env: &Env) -> PathBuf {
    fs::canonicalize(env.project())
        .unwrap()
        .join(".trama")
        .join("settings.json")
}

#[test]
fn an_environment_with_every_field_holds_in_both_files_and_paths_only_in_the_instance() {
    let declared = json!({ "environments": {
        "minha_vps": { "kind": "ssh", "destination": "ana@vps", "connection_persist": "1h30m",
                       "env": { "TOKEN": "${TOKEN}" } },
        "app-1": { "kind": "docker", "container": "app", "docker_command": "podman" },
        "dev": { "kind": "devcontainer", "devcontainer_path": "/projeto" },
        "win": { "kind": "wsl", "connection_persist": "0" },
    } });
    let paths = json!({ "environments": { "minha_vps": { "paths": { "/projeto": "/srv/app" } } } });

    assert_eq!(problems(declared.clone(), SettingsScope::Instance), []);
    assert_eq!(problems(declared, SettingsScope::Workspace), []);
    assert_eq!(problems(paths.clone(), SettingsScope::Instance), []);
    let refused = problems(paths, SettingsScope::Workspace);
    assert_eq!(refused.len(), 1, "{refused:?}");
    assert_eq!(refused[0].0, "environments.minha_vps.paths");
    assert!(
        refused[0].1.contains("só vale nas settings da instância"),
        "{refused:?}"
    );
}

#[test]
fn a_name_with_another_character_or_a_reserved_name_refuses_the_file() {
    for (name, says) in [
        ("minha vps", "letras, dígitos, `_` e `-`"),
        ("vps.1", "letras, dígitos, `_` e `-`"),
        ("", "letras, dígitos, `_` e `-`"),
        ("localmachine", "reservado"),
        ("env", "reservado"),
        ("file", "reservado"),
    ] {
        let settings = json!({ "environments": { name: { "kind": "ssh", "destination": "x" } } });

        for scope in [SettingsScope::Instance, SettingsScope::Workspace] {
            let found = problems(settings.clone(), scope);

            assert_eq!(found.len(), 1, "{name}: {found:?}");
            assert_eq!(found[0].0, format!("environments.{name}"));
            assert!(found[0].1.contains(says), "{name}: {found:?}");
        }
    }
}

#[test]
fn a_kind_outside_the_list_or_a_duration_that_does_not_hold_refuses_the_file() {
    for (environment, key, says) in [
        (
            json!({ "kind": "vm" }),
            "environments.x.kind",
            "`ssh` ou `docker` ou `devcontainer` ou `wsl`",
        ),
        (
            json!({ "kind": "ssh", "connection_persist": "10 minutos" }),
            "environments.x.connection_persist",
            "uma duração",
        ),
        (
            json!({ "kind": "ssh", "connection_persist": "10" }),
            "environments.x.connection_persist",
            "uma duração",
        ),
        (
            json!({ "kind": "ssh", "env": { "A": 1 } }),
            "environments.x.env.A",
            "um texto",
        ),
    ] {
        let found = problems(
            json!({ "environments": { "x": environment } }),
            SettingsScope::Instance,
        );

        assert_eq!(found.len(), 1, "{key}: {found:?}");
        assert_eq!(found[0].0, key);
        assert!(found[0].1.contains(says), "{key}: {found:?}");
    }
}

#[tokio::test]
async fn a_workspace_file_with_paths_is_refused_when_the_runtime_reads_it() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let workspace = env
        .runtime
        .open_workspace(env.project())
        .await
        .unwrap()
        .opened
        .workspace
        .id;
    write(
        &workspace_file(&env),
        &json!({ "environments": { "vps": { "kind": "ssh", "destination": "vps",
                                             "paths": { "/a": "/b" } } } }),
    );

    let refused = env.runtime.settings(workspace).await.unwrap_err();

    let message = refused.to_string();
    assert!(
        message.contains("environments.vps.paths") && message.contains("settings.json"),
        "{message}"
    );
}
