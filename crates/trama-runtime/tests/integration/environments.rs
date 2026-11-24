//! O cadastro dos ambientes remotos pela API do runtime (R17, J46 e a #117): as settings
//! `environments.<nome>` nos dois arquivos, a conferência dos campos nas settings mescladas e o
//! `${NOME}` do `env` de um ambiente, que resolve só no cofre. Nada conecta: o ambiente é só
//! lido das settings.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use common::anthropic::{message_end, message_start, text_block};
use common::{Env, Reply, TestServer, finish, tool_use_block, without_agent};
use serde_json::{Map, Value, json};
use trama_core::{StopReason, TurnState, WorkspaceId};
use trama_runtime::environments::Location;
use trama_runtime::secrets::SecretName;
use trama_runtime::{RuntimeError, SettingsCheck, SettingsError, SettingsSchema, SettingsScope};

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
            json!({ "kind": "ssh", "login_timeout": "30" }),
            "environments.x.login_timeout",
            "uma duração",
        ),
        (
            json!({ "kind": "ssh", "connect_timeout": "0s" }),
            "environments.x.connect_timeout",
            "uma duração",
        ),
        (
            json!({ "kind": "ssh", "keepalive_interval": "15 s" }),
            "environments.x.keepalive_interval",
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

/// Uma instância cujo ambiente do processo tem só estas variáveis.
async fn with_vars(server: &TestServer, vars: &[(&str, &str)]) -> Env {
    let vars: HashMap<String, String> = vars
        .iter()
        .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
        .collect();
    Env::with(server, move |options| {
        options.with_env(without_agent(move |name| vars.get(name).cloned()))
    })
    .await
}

async fn opened(env: &Env) -> WorkspaceId {
    env.runtime
        .open_workspace(env.project())
        .await
        .unwrap()
        .opened
        .workspace
        .id
}

/// Guarda o segredo no cofre da instância.
async fn keep(env: &Env, name: &str, value: &str) {
    env.runtime
        .secrets()
        .set(&name.parse::<SecretName>().unwrap(), value)
        .await
        .unwrap();
}

fn instance_file(env: &Env) -> PathBuf {
    env.runtime.instance().settings()
}

/// A chave e o arquivo de cada problema da conferência.
fn keys(check: &SettingsCheck) -> Vec<(String, PathBuf)> {
    check
        .problems
        .iter()
        .map(|problem| match problem {
            RuntimeError::Settings(SettingsError::Invalid { key, file, .. }) => {
                (key.clone(), file.clone().unwrap())
            }
            other => panic!("não é um valor inválido: {other:?}"),
        })
        .collect()
}

#[tokio::test]
async fn the_check_points_the_environment_and_the_field_its_kind_requires_in_the_merged_settings() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let workspace = opened(&env).await;
    let root = fs::canonicalize(env.project()).unwrap();
    write(
        &instance_file(&env),
        &json!({ "environments": {
            "sem_destino": { "kind": "ssh" },
            "sem_container": { "kind": "docker", "docker_command": "podman" },
            "sem_pasta": { "kind": "devcontainer" },
            "sem_tipo": { "destination": "ana@vps" },
            "so_caminho": { "paths": { root.display().to_string(): "/srv/app" } },
            "do_workspace": { "paths": { root.display().to_string(): "/srv/app" } },
        } }),
    );
    write(
        &workspace_file(&env),
        &json!({ "environments": { "do_workspace": { "kind": "ssh", "destination": "vps" } } }),
    );

    let check = env.runtime.check_settings(Some(workspace)).await.unwrap();

    let instance = instance_file(&env);
    assert_eq!(
        keys(&check),
        [
            (
                "environments.sem_container.container".to_owned(),
                instance.clone()
            ),
            (
                "environments.sem_destino.destination".to_owned(),
                instance.clone()
            ),
            (
                "environments.sem_pasta.devcontainer_path".to_owned(),
                instance.clone()
            ),
            ("environments.sem_tipo.kind".to_owned(), instance),
        ]
    );
    let shown: Vec<String> = check.problems.iter().map(ToString::to_string).collect();
    assert!(
        shown[1].contains("falta o destino SSH, obrigatório num ambiente `ssh`"),
        "{shown:?}"
    );
    assert!(env.runtime.environments(env.project()).await.is_err());
}

#[tokio::test]
async fn an_environment_declared_in_the_workspace_takes_its_path_from_the_instance() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    opened(&env).await;
    let root = fs::canonicalize(env.project()).unwrap();
    write(
        &instance_file(&env),
        &json!({ "environments": {
            "vps": { "paths": { root.display().to_string(): "/srv/app", "/outro": "/srv/outro" } },
            "app": { "kind": "docker", "container": "app-1" },
        } }),
    );
    write(
        &workspace_file(&env),
        &json!({ "environments": { "vps": { "kind": "ssh", "destination": "ana@vps" } } }),
    );

    let found = env.runtime.environments(env.project()).await.unwrap();

    assert_eq!(found.warnings, Vec::<String>::new());
    let names: Vec<&str> = found
        .environments
        .iter()
        .map(|environment| environment.name.as_str())
        .collect();
    assert_eq!(names, ["app", "vps"]);
    let vps = found.named("vps").unwrap();
    assert_eq!(
        vps.location,
        Location::Ssh {
            destination: "ana@vps".to_owned()
        }
    );
    assert_eq!(vps.path.as_deref(), Some("/srv/app"));
    assert_eq!(vps.connection_persist, "10m");
    assert_eq!(vps.login_timeout, Duration::from_secs(30));
    assert_eq!(vps.connect_timeout, Duration::from_secs(15));
    assert_eq!(vps.keepalive_interval, Duration::from_secs(15));
    assert_eq!(vps.file.as_deref(), Some(workspace_file(&env).as_path()));
    let app = found.named("app").unwrap();
    assert_eq!(app.location.target(), Some("app-1"));
    assert_eq!(app.location.kind().name(), "docker");
    assert_eq!(app.path, None);
    assert_eq!(app.host_key, None);
    assert_eq!(app.last_tested_at, None);

    let outside = env.runtime.environments(env.dir.path()).await.unwrap();
    let names: Vec<&str> = outside
        .environments
        .iter()
        .map(|environment| environment.name.as_str())
        .collect();
    assert_eq!(names, ["app"]);
}

#[tokio::test]
async fn the_state_of_the_database_comes_with_each_environment() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    write(
        &instance_file(&env),
        &json!({ "environments": { "vps": { "kind": "ssh", "destination": "vps" } } }),
    );
    let mut db = env.other_connection();
    db.accept_host_key("vps", "vps ssh-ed25519 AAAA").unwrap();
    db.record_environment_test("vps").unwrap();

    let found = env.runtime.environments(env.project()).await.unwrap();

    let vps = found.named("vps").unwrap();
    assert_eq!(vps.host_key.as_deref(), Some("vps ssh-ed25519 AAAA"));
    assert!(vps.last_tested_at.is_some());
}

#[tokio::test]
async fn a_wsl_environment_holds_and_the_check_warns_that_it_does_not_run_off_windows() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    write(
        &instance_file(&env),
        &json!({ "environments": { "win": { "kind": "wsl" } } }),
    );

    let check = env.runtime.check_settings(None).await.unwrap();

    assert!(check.problems.is_empty(), "{:?}", check.problems);
    assert_eq!(
        check.warnings,
        ["o ambiente `win` é do tipo `wsl`, que só vale com o Trama no Windows"]
    );
    let found = env.runtime.environments(env.project()).await.unwrap();
    assert_eq!(found.named("win").unwrap().location, Location::Wsl);
    assert_eq!(found.named("win").unwrap().location.target(), None);
}

#[tokio::test]
async fn a_name_in_the_env_resolves_only_in_the_vault_even_when_the_process_has_the_variable() {
    let server = TestServer::start().await;
    let env = with_vars(
        &server,
        &[("TOKEN", "do-processo"), ("SO_NO_PROCESSO", "do-processo")],
    )
    .await;
    keep(&env, "TOKEN", "valor-do-cofre-1").await;
    write(
        &instance_file(&env),
        &json!({ "environments": { "vps": { "kind": "ssh", "destination": "vps", "env": {
            "TOKEN": "${TOKEN}",
            "URL": "https://x/${TOKEN}/y",
            "PROCESSO": "${SO_NO_PROCESSO}",
            "PADRAO": "${FALTA:-padrao}",
            "LITERAL": "sem nome",
        } } } }),
    );

    let found = env.runtime.environments(env.project()).await.unwrap();
    let check = env.runtime.check_settings(None).await.unwrap();

    let vps = found.named("vps").unwrap();
    assert_eq!(vps.env["TOKEN"], "valor-do-cofre-1");
    assert_eq!(vps.env["URL"], "https://x/valor-do-cofre-1/y");
    assert_eq!(vps.env["PROCESSO"], "");
    assert_eq!(vps.env["PADRAO"], "padrao");
    assert_eq!(vps.env["LITERAL"], "sem nome");
    let warning = format!(
        "o `${{SO_NO_PROCESSO}}` da variável `PROCESSO` do ambiente `vps` em {} ficou vazio: \
         `SO_NO_PROCESSO` não está no cofre, e o `env` de um ambiente só lê o cofre",
        instance_file(&env).display()
    );
    assert_eq!(found.warnings, std::slice::from_ref(&warning));
    assert!(check.problems.is_empty(), "{:?}", check.problems);
    assert_eq!(check.warnings, [warning]);
    assert!(!format!("{vps:?}").contains("valor-do-cofre-1"));
}

#[tokio::test]
async fn a_name_in_the_env_of_the_workspace_file_resolves_only_released_for_the_workspace() {
    let server = TestServer::start().await;
    let env = with_vars(&server, &[("TOKEN", "do-processo")]).await;
    let workspace = opened(&env).await;
    keep(&env, "TOKEN", "valor-do-cofre-2").await;
    write(
        &workspace_file(&env),
        &json!({ "environments": { "vps": { "kind": "ssh", "destination": "vps",
                                             "env": { "TOKEN": "${TOKEN}" } } } }),
    );

    let withheld = env.runtime.environments(env.project()).await.unwrap();
    let check = env.runtime.check_settings(Some(workspace)).await.unwrap();
    env.runtime
        .allow_secret(env.project(), &"TOKEN".parse::<SecretName>().unwrap())
        .await
        .unwrap();
    let released = env.runtime.environments(env.project()).await.unwrap();

    assert_eq!(withheld.named("vps").unwrap().env["TOKEN"], "");
    assert_eq!(withheld.warnings.len(), 1, "{:?}", withheld.warnings);
    assert!(
        withheld.warnings[0].contains("trama secret allow TOKEN"),
        "{:?}",
        withheld.warnings
    );
    assert_eq!(check.warnings, withheld.warnings);
    assert_eq!(
        released.named("vps").unwrap().env["TOKEN"],
        "valor-do-cofre-2"
    );
    assert_eq!(released.warnings, Vec::<String>::new());
}

/// Roda um turno em que o modelo chama a `trama_settings` com `input`, e devolve o resultado que
/// o request seguinte leva a ele e se ele é um erro.
async fn settings_tool(env: &Env, server: &TestServer, input: Value) -> (String, bool) {
    server.reply(Reply::sse(
        message_start("msg_1", 10)
            + &tool_use_block(0, "toolu_1", "trama_settings", &input)
            + &message_end("tool_use", 5),
    ));
    server.reply(Reply::sse(
        message_start("msg_2", 10) + &text_block(0, &["Pronto."]) + &message_end("end_turn", 1),
    ));
    let (_, outcome) = finish(env.start("Mude a setting").await).await;
    assert_eq!(
        outcome.turn.state,
        TurnState::Completed {
            stop: StopReason::EndTurn
        }
    );
    let request = common::without_checkout_path(&server.requests().last().unwrap().json());
    let result = &request["messages"][2]["content"][0];
    (
        result["content"].as_str().unwrap().to_owned(),
        result["is_error"].as_bool().unwrap(),
    )
}

fn read_file(file: &Path) -> Value {
    serde_json::from_str(&fs::read_to_string(file).unwrap()).unwrap()
}

#[tokio::test]
async fn the_settings_tool_redacts_the_env_of_an_environment_and_refuses_the_placeholder() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let declared = json!({ "kind": "ssh", "destination": "vps",
                           "env": { "TOKEN": "segredo-do-env-1" } });
    write(
        &instance_file(&env),
        &json!({ "environments": { "vps": declared.clone() } }),
    );

    let (everything, _) = settings_tool(&env, &server, json!({ "op": "get" })).await;
    let (entry, _) = settings_tool(
        &env,
        &server,
        json!({ "op": "get", "path": "/environments/vps", "scope": "instance" }),
    )
    .await;
    let (variable, _) = settings_tool(
        &env,
        &server,
        json!({ "op": "get", "path": "/environments/vps/env/TOKEN" }),
    )
    .await;
    let redacted: Value = serde_json::from_str(&entry).unwrap();
    let (placeholder, refused) = settings_tool(
        &env,
        &server,
        json!({ "op": "set", "path": "/environments/vps", "value": redacted["value"],
                "scope": "instance" }),
    )
    .await;

    for answer in [&everything, &entry, &variable] {
        assert!(!answer.contains("segredo-do-env-1"), "{answer}");
    }
    assert_eq!(
        redacted["value"],
        json!({ "kind": "ssh", "destination": "vps", "env": { "TOKEN": "[redacted]" } })
    );
    assert!(variable.contains("[redacted]"), "{variable}");
    assert!(refused, "{placeholder}");
    assert!(
        placeholder.contains("`/environments/vps/env/TOKEN` holds the `[redacted]` placeholder"),
        "{placeholder}"
    );
    assert_eq!(
        read_file(&instance_file(&env))["environments"]["vps"],
        declared
    );
}

#[tokio::test]
async fn the_settings_tool_changes_an_environment_and_refuses_paths_in_the_workspace_file() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    opened(&env).await;

    let (added, failed) = settings_tool(
        &env,
        &server,
        json!({ "op": "set", "path": "/environments/app",
                "value": { "kind": "docker", "container": "app-1" }, "scope": "workspace" }),
    )
    .await;
    let (incomplete, incomplete_refused) = settings_tool(
        &env,
        &server,
        json!({ "op": "set", "path": "/environments/vps", "value": { "kind": "ssh" },
                "scope": "instance" }),
    )
    .await;
    let (paths, paths_refused) = settings_tool(
        &env,
        &server,
        json!({ "op": "set", "path": "/environments/app/paths",
                "value": { "/projeto": "/srv/app" }, "scope": "workspace" }),
    )
    .await;

    assert!(!failed, "{added}");
    assert_eq!(
        read_file(&workspace_file(&env))["environments"]["app"],
        json!({ "kind": "docker", "container": "app-1" })
    );
    assert!(incomplete_refused, "{incomplete}");
    assert!(
        incomplete.contains("environments.vps.destination"),
        "{incomplete}"
    );
    assert!(paths_refused, "{paths}");
    assert!(paths.contains("environments.app.paths"), "{paths}");
    assert!(
        paths.contains("só vale nas settings da instância"),
        "{paths}"
    );
    assert_eq!(
        read_file(&workspace_file(&env))["environments"]["app"],
        json!({ "kind": "docker", "container": "app-1" })
    );
    assert!(
        !instance_file(&env).exists() || read_file(&instance_file(&env))["environments"].is_null()
    );
}
