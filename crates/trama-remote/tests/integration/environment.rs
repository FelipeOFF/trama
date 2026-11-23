//! O ambiente dos comandos (J29): o de login num ambiente SSH, o da sessão quando o login falha e
//! o do container, com as variáveis da tool e as de `environments.<nome>.env` por cima, e nada do
//! processo que lançou o cliente.

use std::collections::BTreeSet;
use std::path::Path;

use serde_json::json;

use crate::common::Fixture;

/// As linhas `NOME=valor` da saída do `env`.
fn vars(output: &str) -> BTreeSet<String> {
    output.lines().map(str::to_owned).collect()
}

#[tokio::test]
async fn an_ssh_environment_runs_commands_with_the_login_environment_and_the_tool_variables() {
    let fixture = Fixture::new();
    fixture.login_env(&[("LOGIN_MARK", "do-login"), ("TERM", "xterm-256color")]);
    let mut remote = fixture.spawn_with(&[("LAUNCHER_MARK", "do-lancador")]);
    let mut params = fixture.params();
    params["env"] = json!({"DEPLOY_REGION": "sa-east-1", "PAGER": "less"});

    let result = remote.call("initialize", params).await;
    let output = remote.run("env").await;

    assert_eq!(result["environment"], "login", "{result}");
    assert!(result.get("warning").is_none(), "{result}");
    assert_eq!(fixture.login_args().unwrap(), "-lc\nenv\n");
    let vars = vars(&output);
    for expected in [
        "LOGIN_MARK=do-login",
        "TERM=dumb",
        "GIT_PAGER=cat",
        "PAGER=less",
        // O valor de `environments.<nome>.env` chega ao comando e sai redigido.
        "DEPLOY_REGION=[redacted:DEPLOY_REGION]",
        "PATH=/usr/bin:/bin",
        &format!("HOME={}", fixture.home().display()),
    ] {
        assert!(vars.contains(expected), "{expected} fora de {output}");
    }
    assert!(!output.contains("LAUNCHER_MARK"), "{output}");
}

#[tokio::test]
async fn the_login_shell_gets_only_what_a_login_gets_from_the_session() {
    let fixture = Fixture::new();
    let mut remote = fixture.spawn_with(&[("LAUNCHER_MARK", "do-lancador"), ("LANG", "C")]);

    remote.call("initialize", fixture.params()).await;

    let login = fixture.login_shell_env();
    assert!(!login.contains("LAUNCHER_MARK"), "{login}");
    assert!(login.contains("LANG=C"), "{login}");
    assert!(
        login.contains(&format!("SHELL={}", fixture.shell().display())),
        "{login}"
    );
}

#[tokio::test]
async fn a_login_that_fails_falls_back_to_the_session_environment_with_a_warning() {
    let fixture = Fixture::new();
    fixture.break_login();
    let mut remote = fixture.spawn_with(&[("SESSION_MARK", "da-sessao")]);

    let result = remote.call("initialize", fixture.params()).await;
    let output = remote.run("env").await;

    assert_eq!(result["environment"], "session", "{result}");
    let warning = result["warning"].as_str().unwrap();
    assert!(
        warning.contains("-lc env") && warning.contains('3'),
        "{warning}"
    );
    let vars = vars(&output);
    assert!(vars.contains("SESSION_MARK=da-sessao"), "{output}");
    assert!(vars.contains("TERM=dumb"), "{output}");
}

#[tokio::test]
async fn a_login_past_the_timeout_of_the_initialize_falls_back_to_the_session_environment() {
    let fixture = Fixture::new();
    fixture.hang_login();
    let mut remote = fixture.spawn_with(&[("SESSION_MARK", "da-sessao")]);
    let mut params = fixture.params();
    params["login_timeout_secs"] = serde_json::json!(1);

    let result = remote.call("initialize", params).await;

    assert_eq!(result["environment"], "session", "{result}");
    let warning = result["warning"].as_str().unwrap();
    assert!(warning.contains("não terminou em 1 s"), "{warning}");
}

#[tokio::test]
async fn a_login_that_prints_no_variable_falls_back_to_the_session_environment() {
    let fixture = Fixture::new();
    fixture.login_output("bem-vindo ao servidor\n");
    let mut remote = fixture.spawn_with(&[("SESSION_MARK", "da-sessao")]);

    let result = remote.call("initialize", fixture.params()).await;
    let output = remote.run("echo $SESSION_MARK").await;

    assert_eq!(result["environment"], "session", "{result}");
    assert!(
        result["warning"]
            .as_str()
            .unwrap()
            .contains("nenhuma variável"),
        "{result}"
    );
    assert_eq!(output, "da-sessao\nProcess exited with code 0");
}

#[tokio::test]
async fn what_the_profile_prints_before_the_first_variable_stays_out() {
    let fixture = Fixture::new();
    fixture.login_output("bem-vindo ao servidor\nLOGIN_MARK=do-login\nPATH=/usr/bin:/bin\n");
    let mut remote = fixture.initialized(fixture.params()).await;

    let output = remote.run("env").await;

    assert!(output.contains("LOGIN_MARK=do-login\n"), "{output}");
    assert!(!output.contains("bem-vindo"), "{output}");
}

#[tokio::test]
async fn a_session_without_a_shell_falls_back_to_the_session_environment() {
    let fixture = Fixture::new();
    let mut remote = fixture.spawn_with(&[("SHELL", "")]);

    let result = remote.call("initialize", fixture.params()).await;

    assert_eq!(result["environment"], "session", "{result}");
    assert!(
        result["warning"].as_str().unwrap().contains("$SHELL"),
        "{result}"
    );
    assert_eq!(fixture.login_args(), None);
}

#[tokio::test]
async fn a_container_runs_commands_with_the_container_environment() {
    let fixture = Fixture::new();
    let mut remote = fixture.spawn_with(&[("CONTAINER_MARK", "do-container")]);
    let mut params = fixture.params();
    params["kind"] = json!("container");
    params["env"] = json!({"APP_ENV": "staging"});

    let result = remote.call("initialize", params).await;
    let output = remote.run("env").await;

    assert_eq!(result["environment"], "container", "{result}");
    assert_eq!(fixture.login_args(), None);
    let vars = vars(&output);
    for expected in [
        "CONTAINER_MARK=do-container",
        "APP_ENV=staging",
        "TERM=dumb",
    ] {
        assert!(vars.contains(expected), "{expected} fora de {output}");
    }
}

#[tokio::test]
async fn a_login_value_with_a_line_break_stays_whole() {
    let fixture = Fixture::new();
    fixture.login_env(&[("MULTI", "primeira\nsegunda"), ("AFTER", "depois")]);
    let mut remote = fixture.initialized(fixture.params()).await;

    let output = remote
        .run("printf '[%s]' \"$MULTI\"; echo; echo \"$AFTER\"")
        .await;

    assert!(
        output.starts_with("[primeira\nsegunda]\ndepois\n"),
        "{output}"
    );
}

/// Uma credencial de provider exportada no host remoto sai redigida da saída do terminal de lá
/// mesmo com `redaction.sources.process_env` desligada e um `redaction.allow` pelo nome: o
/// `initialize` nomeia as variáveis de credencial e o cliente sempre as redige. Num container o
/// ambiente dos comandos é o da sessão, de onde a variável veio.
#[tokio::test]
async fn a_provider_credential_of_the_host_is_redacted_with_process_env_off_and_allow() {
    let fixture = Fixture::new();
    let mut remote = fixture.spawn_with(&[("XAI_API_KEY", "chave-crua-do-host-remoto-123")]);
    let mut params = fixture.params();
    params["kind"] = json!("container");
    params["redaction"] = json!({
        "sources": { "process_env": false },
        "allow": ["env:XAI_API_KEY"],
    });
    params["provider_env_vars"] = json!(["XAI_API_KEY"]);

    remote.call("initialize", params).await;
    let output = remote.run("echo \"$XAI_API_KEY\"").await;

    assert!(output.contains("[redacted:XAI_API_KEY]"), "{output}");
    assert!(
        !output.contains("chave-crua-do-host-remoto-123"),
        "{output}"
    );
}

/// O mesmo vale para uma credencial que vem do ambiente de login do host.
#[tokio::test]
async fn a_provider_credential_of_the_login_environment_is_redacted_with_process_env_off() {
    let fixture = Fixture::new();
    fixture.login_env(&[("OPENAI_API_KEY", "chave-crua-do-login-456")]);
    let mut remote = fixture.spawn();
    let mut params = fixture.params();
    params["redaction"] = json!({ "sources": { "process_env": false } });
    params["provider_env_vars"] = json!(["OPENAI_API_KEY"]);

    remote.call("initialize", params).await;
    let output = remote.run("echo \"$OPENAI_API_KEY\"").await;

    assert!(output.contains("[redacted:OPENAI_API_KEY]"), "{output}");
    assert!(!output.contains("chave-crua-do-login-456"), "{output}");
}

/// Uma variável de `environments.<nome>.env` com nome de credencial de provider sai redigida como
/// credencial de provider: nem desligada por `redaction.sources` nem liberada por um `allow`.
#[tokio::test]
async fn a_provider_credential_from_the_settings_env_is_redacted_as_a_credential() {
    let fixture = Fixture::new();
    let mut remote = fixture.spawn();
    let mut params = fixture.params();
    params["redaction"] = json!({
        "sources": { "process_env": false },
        "allow": ["env:ANTHROPIC_API_KEY"],
    });
    params["env"] = json!({ "ANTHROPIC_API_KEY": "chave-das-settings-789" });
    params["provider_env_vars"] = json!(["ANTHROPIC_API_KEY"]);

    remote.call("initialize", params).await;
    let output = remote.run("echo \"$ANTHROPIC_API_KEY\"").await;

    assert!(output.contains("[redacted:ANTHROPIC_API_KEY]"), "{output}");
    assert!(!output.contains("chave-das-settings-789"), "{output}");
}

/// Uma variável de `environments.<nome>.env` sem nome de credencial continua saindo como variável
/// de ambiente, que um `allow` libera.
#[tokio::test]
async fn a_plain_settings_env_value_stays_a_process_variable_that_allow_frees() {
    let fixture = Fixture::new();
    let mut remote = fixture.spawn();
    let mut params = fixture.params();
    params["redaction"] = json!({
        "sources": { "process_env": false },
        "allow": ["env:DEPLOY_REGION"],
    });
    params["env"] = json!({ "DEPLOY_REGION": "sa-east-1" });

    remote.call("initialize", params).await;
    let output = remote.run("echo \"$DEPLOY_REGION\"").await;

    assert!(output.contains("sa-east-1"), "{output}");
}

/// Os arquivos da pasta, pelo caminho relativo a ela.
fn files(root: &Path) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                pending.push(path.clone());
            }
            found.insert(path.strip_prefix(root).unwrap().display().to_string());
        }
    }
    found
}

#[tokio::test]
async fn the_environment_values_stay_in_memory_and_the_session_writes_only_the_edits() {
    let fixture = Fixture::new();
    fixture.write("app.txt", "antes\n");
    fixture.write_home(".profile", "export A=1\n");
    let before_home = files(&fixture.home());
    let before_checkout = files(&fixture.checkout());
    let mut remote = fixture.spawn();
    let mut params = fixture.params();
    params["env"] = json!({"DEPLOY_TOKEN": "valor-do-cofre-remoto-123"});

    remote.call("initialize", params).await;
    remote.run("echo \"$DEPLOY_TOKEN\"").await;
    remote.tool("files/read", json!({"path": "app.txt"})).await;
    remote
        .tool(
            "files/edit",
            json!({"path": "app.txt", "edits": [{"old_string": "antes", "new_string": "depois"}]}),
        )
        .await;
    remote.call("files/search", json!({"query": "app"})).await;
    remote.call("shutdown", json!(null)).await;
    remote.exit().await;

    assert_eq!(files(&fixture.home()), before_home);
    assert_eq!(files(&fixture.checkout()), before_checkout);
    assert_eq!(fixture.read("app.txt"), "depois\n");
}
