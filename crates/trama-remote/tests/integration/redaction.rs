//! A redação remota (J28): o cliente monta na memória o conjunto com as fontes do lado de lá e
//! redige toda resposta antes de mandá-la, só com as fontes que o `initialize` ligou.

use serde_json::{Value, json};

use crate::common::{Fixture, Remote};

const DOTENV_VALUE: &str = "valor-do-dotenv-123";
const MISE_VALUE: &str = "valor-do-mise-456";
const REPO_VALUE: &str = "valor-do-repo-789";
const SESSION_VALUE: &str = "valor-da-sessao-abc";
const LOGIN_VALUE: &str = "valor-do-login-def";
const AWS_VALUE: &str = "wJalrXUtnFEMIbPxRfiCYEXAMPLEKEY";
const NPM_VALUE: &str = "npm_tokenDoNpmrc12345";
const ENV_VALUE: &str = "valor-do-ambiente-ghi";
const GITHUB_TOKEN: &str = "ghp_abcdefghijklmnopqrstuvwxyz0123456789";

/// Um checkout e um home com um valor de cada fonte remota.
fn sources(fixture: &Fixture) {
    fixture.write(".env", &format!("API_TOKEN={DOTENV_VALUE}\nPORT=3000\n"));
    fixture.write(
        "mise.toml",
        &format!("[env]\nDB_PASSWORD = \"{MISE_VALUE}\"\n"),
    );
    fixture.write(
        "libs/core/.env.local",
        &format!("CORE_SECRET={REPO_VALUE}\n"),
    );
    fixture.write_home(
        ".aws/credentials",
        &format!("[default]\naws_access_key_id = AKIAIOSFODNN7EXAMPLE\naws_secret_access_key = {AWS_VALUE}\n"),
    );
    fixture.write_home(
        ".npmrc",
        &format!("//registry.npmjs.org/:_authToken={NPM_VALUE}\n"),
    );
    fixture.login_env(&[("LOGIN_SECRET", LOGIN_VALUE)]);
    fixture.write(
        "todos.txt",
        &format!(
            "{DOTENV_VALUE}\n{MISE_VALUE}\n{REPO_VALUE}\n{SESSION_VALUE}\n{LOGIN_VALUE}\n\
             {AWS_VALUE}\n{NPM_VALUE}\n{ENV_VALUE}\n{GITHUB_TOKEN}\n"
        ),
    );
}

fn params(fixture: &Fixture) -> Value {
    let mut params = fixture.params();
    params["repositories"] = json!(["libs/core"]);
    params["env"] = json!({"DEPLOY_KEY": ENV_VALUE});
    params
}

async fn started(fixture: &Fixture, params: Value) -> Remote {
    let mut remote = fixture.spawn_with(&[("SESSION_API_KEY", SESSION_VALUE)]);
    let reply = remote.request("initialize", params).await;
    assert!(reply.get("result").is_some(), "{reply}");
    remote
}

const ALL_MARKERS: &str = "[redacted:API_TOKEN]\n[redacted:DB_PASSWORD]\n[redacted:CORE_SECRET]\n\
[redacted:SESSION_API_KEY]\n[redacted:LOGIN_SECRET]\n[redacted:aws_secret_access_key]\n\
[redacted:_authToken]\n[redacted:DEPLOY_KEY]\n[redacted:github-token]";

#[tokio::test]
async fn every_remote_source_is_redacted_in_a_read_a_grep_and_the_terminal() {
    let fixture = Fixture::new();
    sources(&fixture);
    let mut remote = started(&fixture, params(&fixture)).await;

    let read = remote
        .tool("files/read", json!({"path": "todos.txt"}))
        .await;
    let grep = remote
        .tool(
            "files/grep",
            json!({"pattern": "valor", "path": "todos.txt"}),
        )
        .await;
    let terminal = remote.run("cat todos.txt").await;
    let environment = remote.run("env").await;

    let read = read["content"].as_str().unwrap();
    for marker in ALL_MARKERS.lines() {
        assert!(read.contains(marker), "{marker} fora de {read}");
    }
    assert_eq!(
        terminal,
        format!("{ALL_MARKERS}\nProcess exited with code 0")
    );
    let grep = grep["content"].as_str().unwrap();
    assert!(grep.contains("[redacted:API_TOKEN]"), "{grep}");
    assert!(
        environment.contains("LOGIN_SECRET=[redacted:LOGIN_SECRET]"),
        "{environment}"
    );
    assert!(
        environment.contains("DEPLOY_KEY=[redacted:DEPLOY_KEY]"),
        "{environment}"
    );
    for value in [
        DOTENV_VALUE,
        MISE_VALUE,
        LOGIN_VALUE,
        ENV_VALUE,
        GITHUB_TOKEN,
    ] {
        for text in [read, grep, &terminal, &environment] {
            assert!(!text.contains(value), "{value} em {text}");
        }
    }
}

#[tokio::test]
async fn only_the_sources_the_initialize_turned_on_are_redacted() {
    let fixture = Fixture::new();
    sources(&fixture);
    let mut params = params(&fixture);
    params["redaction"] = json!({"sources": {
        "checkout_files": false,
        "process_env": false,
        "credential_files": false,
        "patterns": false,
    }});
    let mut remote = started(&fixture, params).await;

    let terminal = remote.run("cat todos.txt").await;

    // Só os valores de `environments.<nome>.env` continuam: são variáveis dos comandos.
    assert_eq!(
        terminal,
        format!(
            "{DOTENV_VALUE}\n{MISE_VALUE}\n{REPO_VALUE}\n{SESSION_VALUE}\n{LOGIN_VALUE}\n\
             {AWS_VALUE}\n{NPM_VALUE}\n[redacted:DEPLOY_KEY]\n{GITHUB_TOKEN}\n\
             Process exited with code 0"
        )
    );
}

#[tokio::test]
async fn the_allow_frees_a_name_and_a_type_and_the_patterns_of_the_person_redact() {
    let fixture = Fixture::new();
    fixture.write(".env", &format!("API_TOKEN={DOTENV_VALUE}\n"));
    fixture.write(
        "texto.txt",
        &format!("{DOTENV_VALUE} {GITHUB_TOKEN} {ENV_VALUE} interno-0042-xyz\n"),
    );
    let mut params = fixture.params();
    params["env"] = json!({"DEPLOY_KEY": ENV_VALUE});
    params["redaction"] = json!({
        "allow": ["env:API_TOKEN", "env:DEPLOY_KEY", "pattern:github-token"],
        "patterns": [{"type": "interno", "regex": "interno-\\d{4}-[a-z]+"}],
    });
    let mut remote = started(&fixture, params).await;

    let terminal = remote.run("cat texto.txt").await;

    assert_eq!(
        terminal,
        format!(
            "{DOTENV_VALUE} {GITHUB_TOKEN} {ENV_VALUE} [redacted:interno]\nProcess exited with code 0"
        )
    );
}

#[tokio::test]
async fn a_changed_dotenv_counts_in_the_next_call() {
    let fixture = Fixture::new();
    fixture.write(".env", &format!("API_TOKEN={DOTENV_VALUE}\n"));
    fixture.write("texto.txt", "valor-novo-do-dotenv\n");
    let mut remote = started(&fixture, fixture.params()).await;
    let before = remote.run("cat texto.txt").await;

    fixture.write(
        ".env",
        "API_TOKEN=valor-novo-do-dotenv-mais-longo\nOTHER_TOKEN=valor-novo-do-dotenv\n",
    );
    let after = remote.run("cat texto.txt; cat .env").await;

    assert_eq!(before, "valor-novo-do-dotenv\nProcess exited with code 0");
    assert_eq!(
        after,
        "[redacted:OTHER_TOKEN]\nAPI_TOKEN=[redacted:API_TOKEN]\nOTHER_TOKEN=[redacted:OTHER_TOKEN]\n\
         Process exited with code 0"
    );
}

#[tokio::test]
async fn a_secret_split_between_two_pieces_of_the_terminal_output_is_redacted() {
    let fixture = Fixture::new();
    fixture.write(".env", &format!("API_TOKEN={DOTENV_VALUE}\n"));
    let mut remote = started(&fixture, fixture.params()).await;

    let output = remote
        .run("printf 'valor-do-'; sleep 0.3; printf 'dotenv-123\\n'")
        .await;

    assert_eq!(output, "[redacted:API_TOKEN]\nProcess exited with code 0");
}

#[tokio::test]
async fn the_text_of_an_error_is_redacted_too() {
    let fixture = Fixture::new();
    fixture.write(".env", &format!("API_TOKEN={DOTENV_VALUE}\n"));
    let mut remote = started(&fixture, fixture.params()).await;

    let missing = remote
        .tool("files/read", json!({"path": format!("{DOTENV_VALUE}.txt")}))
        .await;
    let outside = remote
        .request(
            "git/status",
            json!({"repositories": [format!("../{DOTENV_VALUE}")]}),
        )
        .await;

    assert_eq!(missing["is_error"], true);
    assert_eq!(
        missing["content"],
        "`[redacted:API_TOKEN].txt` does not exist."
    );
    let message = outside["error"]["message"].as_str().unwrap();
    assert!(message.contains("[redacted:API_TOKEN]"), "{message}");
    assert!(!message.contains(DOTENV_VALUE), "{message}");
}

#[tokio::test]
async fn the_initialize_warning_is_redacted() {
    let fixture = Fixture::new();
    let mut params = fixture.params();
    params["env"] = json!({"SHELL_TOKEN": "/um/shell/que-nao-existe"});
    // O `$SHELL` da sessão é um valor que a redação conhece: o aviso sai com o marcador.
    let mut remote = fixture.spawn_with(&[("SHELL", "/um/shell/que-nao-existe")]);

    let result = remote.call("initialize", params).await;

    let warning = result["warning"].as_str().unwrap();
    assert!(warning.contains("[redacted:SHELL_TOKEN]"), "{warning}");
    assert!(!warning.contains("que-nao-existe"), "{warning}");
}
