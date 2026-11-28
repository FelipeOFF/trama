//! As fontes de valores com nome da redação pela API do runtime (J16 c a e, J39): os `.env*` e o
//! `mise.toml` do checkout e dos repositórios dele, as variáveis do ambiente do processo dadas pelo
//! seam de ambiente e os arquivos de credencial da pasta home temporária. Cada valor sai como
//! `[redacted:NOME]` do transcript e do request ao modelo, e cada fonte, a do cofre inclusive, se
//! desliga nas settings da instância.
//!
//! Os valores são falsos e não casam com os padrões de token embutidos.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::fs;
use std::path::Path;

use common::anthropic::{message_end, message_start, text_block};
use common::xprotect;
use common::{Env, KEY, Reply, TestServer, finish, tool_use_block};
use serde_json::{Value, json};
use trama_core::{StopReason, ThreadId, TurnState};
use trama_runtime::auth::{Auth, ProviderId};
use trama_runtime::{
    Instance, Options, Prompt, RuntimeError, SettingsError, TurnEvent, TurnHandle,
};

fn answer(text: &str) -> Reply {
    Reply::sse(message_start("msg_1", 10) + &text_block(0, &[text]) + &message_end("end_turn", 1))
}

#[tokio::test(flavor = "multi_thread")]
async fn simultaneous_turns_keep_their_checkout_values_and_patterns_separate() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let first = env.project();
    let second = env.dir.path().join("another-project");
    write(&first.join(".env"), "API_TOKEN=fixture-value-from-first");
    write(&second.join(".env"), "API_TOKEN=fixture-value-from-second");
    for (directory, name) in [(&first, "first-pattern"), (&second, "second-pattern")] {
        let settings = json!({ "redaction": { "patterns": [{ "type": name, "regex": name }] } });
        write(
            &directory.join(".trama/settings.json"),
            &settings.to_string(),
        );
    }
    let first_checkout = env.runtime.open_workspace(first).await.unwrap();
    let second_checkout = env.runtime.open_workspace(second).await.unwrap();
    let release = std::sync::Arc::new(tokio::sync::Notify::new());
    let mut reply = answer("fixture-value-from-first first-pattern second-pattern");
    reply.body.insert(0, common::Piece::Wait(release.clone()));
    server.reply(reply);
    let first = env
        .runtime
        .start_thread(
            first_checkout.opened.checkout.id,
            Prompt::text("First turn"),
        )
        .await
        .unwrap();
    common::wait_until("the first request", async || {
        server
            .requests()
            .iter()
            .any(|request| request.path == "/v1/messages")
            .then_some(())
    })
    .await;
    server.reply(answer(
        "fixture-value-from-second first-pattern second-pattern",
    ));
    let second = env
        .runtime
        .start_thread(
            second_checkout.opened.checkout.id,
            Prompt::text("Second turn"),
        )
        .await
        .unwrap();
    let (second_events, second) = finish(second).await;
    release.notify_one();
    let (first_events, first) = finish(first).await;

    for (events, thread, expected) in [
        (
            first_events,
            first.turn.thread_id,
            "[redacted:API_TOKEN] [redacted:first-pattern] second-pattern",
        ),
        (
            second_events,
            second.turn.thread_id,
            "[redacted:API_TOKEN] first-pattern [redacted:second-pattern]",
        ),
    ] {
        assert_eq!(common::streamed_text(&events), expected);
        assert!(transcript(&env, thread).contains(expected));
    }
}

/// The bodies of the requests to the model whose text has `prompt`, in the order they came.
fn requests_of(server: &TestServer, prompt: &str) -> Vec<String> {
    server
        .requests()
        .iter()
        .filter(|request| request.path == "/v1/messages")
        .map(|request| String::from_utf8_lossy(&request.body).into_owned())
        .filter(|body| body.contains(prompt))
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_checkout_secret_never_reaches_the_model_through_a_turn_that_runs_beside_another() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let first = env.project();
    let second = env.dir.path().join("another-project");
    write(&first.join(".env"), "API_TOKEN=fixture-model-value-first\n");
    write(
        &second.join(".env"),
        "API_TOKEN=fixture-model-value-second\n",
    );
    for (directory, name) in [(&first, "first-pattern"), (&second, "second-pattern")] {
        let settings = json!({ "redaction": { "patterns": [{ "type": name, "regex": name }] } });
        write(
            &directory.join(".trama/settings.json"),
            &settings.to_string(),
        );
    }
    let first_checkout = env.runtime.open_workspace(first).await.unwrap();
    let second_checkout = env.runtime.open_workspace(second).await.unwrap();
    // Each turn prints both `.env` values and both patterns. The first starts before the
    // runtime sees the second checkout and prints while the second turn is running.
    let printing = |other: &str| {
        terminal(&format!(
            "cut -d= -f2 .env ../{other}/.env; echo first-pattern second-pattern"
        ))
    };
    let release = std::sync::Arc::new(tokio::sync::Notify::new());
    let mut held = printing("another-project");
    held.body.insert(0, common::Piece::Wait(release.clone()));
    server.reply(held);
    let first = env
        .runtime
        .start_thread(
            first_checkout.opened.checkout.id,
            Prompt::text("First checkout turn"),
        )
        .await
        .unwrap();
    common::wait_until("the first request", async || {
        (!requests_of(&server, "First checkout turn").is_empty()).then_some(())
    })
    .await;
    let release_second = std::sync::Arc::new(tokio::sync::Notify::new());
    let mut held = printing("projeto");
    held.body
        .insert(0, common::Piece::Wait(release_second.clone()));
    server.reply(held);
    let second = env
        .runtime
        .start_thread(
            second_checkout.opened.checkout.id,
            Prompt::text("Second checkout turn"),
        )
        .await
        .unwrap();
    common::wait_until("the second request", async || {
        (!requests_of(&server, "Second checkout turn").is_empty()).then_some(())
    })
    .await;
    server.reply(answer("First done."));
    release.notify_one();
    finish(first).await;
    server.reply(answer("Second done."));
    release_second.notify_one();
    finish(second).await;

    for (prompt, own, other) in [
        ("First checkout turn", "first-pattern", "second-pattern"),
        ("Second checkout turn", "second-pattern", "first-pattern"),
    ] {
        let requests = requests_of(&server, prompt);
        assert_eq!(requests.len(), 2, "{prompt}: {requests:?}");
        // The second request carries what the command printed: no `.env` value of either
        // checkout, and only the patterns of the turn's own checkout.
        let printed = &requests[1];
        assert!(printed.matches("[redacted:API_TOKEN]").count() >= 2);
        assert_redacted(
            printed,
            &[
                "fixture-model-value-first",
                "fixture-model-value-second",
                &format!("[redacted:{other}]"),
            ],
            &["[redacted:API_TOKEN]", &format!("[redacted:{own}]")],
            &[other],
        );
    }
}

fn tool_call(name: &str, input: &Value) -> Reply {
    Reply::sse(
        message_start("msg_1", 10)
            + &tool_use_block(0, "toolu_1", name, input)
            + &message_end("tool_use", 5),
    )
}

/// Um comando do terminal que mostra o que o modelo vê.
fn terminal(command: &str) -> Reply {
    tool_call("terminal", &json!({ "command": command }))
}

/// O transcript da thread, como outro processo o leria, num texto só.
fn transcript(env: &Env, thread: ThreadId) -> String {
    format!(
        "{:?}",
        env.other_connection().load_transcript(thread).unwrap()
    )
}

/// Todos os requests que o provider recebeu, num texto só.
fn sent(server: &TestServer) -> String {
    server
        .requests()
        .iter()
        .map(|request| String::from_utf8_lossy(&request.body).into_owned())
        .collect()
}

fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn instance_settings(env: &Env, settings: &Value) {
    fs::write(env.runtime.instance().settings(), settings.to_string()).unwrap();
}

/// Uma pasta com `.git` direto nela, que o Trama reconhece como repositório.
fn repository(dir: &Path) {
    fs::create_dir_all(dir.join(".git")).unwrap();
}

/// Confere que cada valor saiu do texto, que cada marcador entrou e que cada texto que fica
/// continua.
fn assert_redacted(text: &str, gone: &[&str], markers: &[&str], kept: &[&str]) {
    for value in gone {
        assert!(!text.contains(value), "{value} vazou: {text}");
    }
    for marker in markers {
        assert!(text.contains(marker), "falta {marker}: {text}");
    }
    for value in kept {
        assert!(text.contains(value), "{value} sumiu: {text}");
    }
}

/// Manda o prompt à thread e espera o turno acabar.
async fn prompt(env: &Env, thread: ThreadId, text: &str) {
    let handle: TurnHandle = env
        .runtime
        .prompt_thread(thread, Prompt::text(text))
        .await
        .unwrap()
        .started()
        .unwrap();
    finish(handle).await;
}

const ROOT_ENV: &str = "\
# o .env da raiz
GITHUB_TOKEN=valor-do-token-raiz
DB_PASSWORD=\"senha-do-banco-raiz\"
PORT=porta-comprida-3000
NODE_ENV=producao-comprida
SHORT_KEY=curta
esta linha não se lê
export stripeApiKey='chave-camel-da-raiz'
";

const API_ENV: &str = "AWS_SECRET_ACCESS_KEY=segredo-aws-da-api\nDEBUG=depuracao-comprida\n";

const WEB_MISE: &str = r#"
[env]
SENTRY_AUTH_TOKEN = "token-do-sentry-web"
sentry-private-dsn = "dsn-privado-do-web"
DEBUG = "depuracao-do-mise"

[settings]
api_key = "fora-da-tabela-env"
"#;

#[tokio::test(flavor = "multi_thread")]
async fn the_secret_values_of_the_env_files_and_mise_toml_of_each_repository_leave_the_thread() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let dir = env.project();
    write(&dir.join(".env"), ROOT_ENV);
    repository(&dir.join("api"));
    write(&dir.join("api/.env.local"), API_ENV);
    repository(&dir.join("web"));
    write(&dir.join("web/mise.toml"), WEB_MISE);
    server.reply(terminal("cat .env api/.env.local web/mise.toml"));
    server.reply(answer("Lido."));

    let (_, outcome) = finish(env.start("Leia os arquivos").await).await;

    assert_eq!(
        outcome.turn.state,
        TurnState::Completed {
            stop: StopReason::EndTurn
        }
    );
    let gone = [
        "valor-do-token-raiz",
        "senha-do-banco-raiz",
        "chave-camel-da-raiz",
        "segredo-aws-da-api",
        "token-do-sentry-web",
        "dsn-privado-do-web",
    ];
    let markers = [
        "GITHUB_TOKEN=[redacted:GITHUB_TOKEN]",
        "DB_PASSWORD=\\\"[redacted:DB_PASSWORD]\\\"",
        "[redacted:stripeApiKey]",
        "AWS_SECRET_ACCESS_KEY=[redacted:AWS_SECRET_ACCESS_KEY]",
        "[redacted:SENTRY_AUTH_TOKEN]",
        "[redacted:sentry-private-dsn]",
    ];
    let kept = [
        "porta-comprida-3000",
        "producao-comprida",
        "SHORT_KEY=curta",
        "depuracao-comprida",
        "depuracao-do-mise",
        "fora-da-tabela-env",
    ];
    let thread = transcript(&env, outcome.turn.thread_id);
    assert_redacted(&thread, &gone, &markers, &kept);
    assert_redacted(&sent(&server), &gone, &markers, &kept);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_change_to_the_env_file_counts_from_the_next_turn_and_a_removed_value_leaves_the_set() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let file = env.project().join(".env");
    write(&file, "API_TOKEN=valor-antigo-do-token\n");
    for _ in 0..3 {
        server.reply(answer("Visto."));
    }

    let first = env.start("primeiro valor-antigo-do-token").await;
    let thread = first.thread();
    finish(first).await;
    write(
        &file,
        "API_TOKEN=valor-novo-e-mais-comprido\nOTHER_SECRET=outro-segredo-novo\n",
    );
    prompt(
        &env,
        thread,
        "segundo valor-antigo-do-token valor-novo-e-mais-comprido outro-segredo-novo",
    )
    .await;
    fs::remove_file(&file).unwrap();
    prompt(&env, thread, "terceiro valor-novo-e-mais-comprido").await;

    let kept = transcript(&env, thread);
    assert!(kept.contains("primeiro [redacted:API_TOKEN]"), "{kept}");
    assert!(
        kept.contains("segundo valor-antigo-do-token [redacted:API_TOKEN] [redacted:OTHER_SECRET]"),
        "{kept}"
    );
    assert!(
        kept.contains("terceiro valor-novo-e-mais-comprido"),
        "{kept}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_mise_toml_that_does_not_parse_stays_out_and_the_env_file_still_counts() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let dir = env.project();
    write(&dir.join(".env"), "API_TOKEN=valor-do-env-valido\n");
    write(
        &dir.join("mise.toml"),
        "[env]\nMISE_TOKEN = \"valor-do-mise-quebrado\"\n[env\n",
    );
    server.reply(answer("Visto."));

    let (_, outcome) = finish(
        env.start("valor-do-env-valido valor-do-mise-quebrado")
            .await,
    )
    .await;

    assert_eq!(
        outcome.turn.state,
        TurnState::Completed {
            stop: StopReason::EndTurn
        }
    );
    let kept = transcript(&env, outcome.turn.thread_id);
    assert!(
        kept.contains("[redacted:API_TOKEN] valor-do-mise-quebrado"),
        "{kept}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn without_the_checkout_files_source_or_with_the_name_allowed_the_value_stays() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    write(
        &env.project().join(".env"),
        "API_TOKEN=valor-do-token-livre\nDEBUG_TOKEN=valor-do-token-de-debug\n",
    );
    for _ in 0..3 {
        server.reply(answer("Visto."));
    }
    let both = "valor-do-token-livre valor-do-token-de-debug";

    let first = env.start(&format!("primeiro {both}")).await;
    let thread = first.thread();
    finish(first).await;
    instance_settings(
        &env,
        &json!({ "redaction": { "allow": ["env:DEBUG_TOKEN"] } }),
    );
    prompt(&env, thread, &format!("segundo {both}")).await;
    instance_settings(
        &env,
        &json!({ "redaction": { "sources": { "checkout_files": false } } }),
    );
    prompt(&env, thread, &format!("terceiro {both}")).await;

    let kept = transcript(&env, thread);
    assert!(
        kept.contains("primeiro [redacted:API_TOKEN] [redacted:DEBUG_TOKEN]"),
        "{kept}"
    );
    assert!(
        kept.contains("segundo [redacted:API_TOKEN] valor-do-token-de-debug"),
        "{kept}"
    );
    assert!(kept.contains(&format!("terceiro {both}")), "{kept}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_process_variables_with_a_secret_name_leave_the_thread_through_the_environment_seam() {
    let server = TestServer::start().await;
    let env = Env::with(&server, |options| {
        options.with_env_vars([
            ("GITHUB_TOKEN", "token-do-processo-1"),
            ("npm-auth-key", "chave-kebab-do-processo"),
            ("PORT", "porta-do-processo-comprida"),
            ("SHORT_SECRET", "curto"),
        ])
    })
    .await;
    server.reply(terminal(
        "echo token-do-processo-1 chave-kebab-do-processo porta-do-processo-comprida curto",
    ));
    server.reply(answer("Visto."));

    let (_, outcome) = finish(env.start("Mostre o ambiente").await).await;

    let gone = ["token-do-processo-1", "chave-kebab-do-processo"];
    let markers =
        ["[redacted:GITHUB_TOKEN] [redacted:npm-auth-key] porta-do-processo-comprida curto"];
    let thread = transcript(&env, outcome.turn.thread_id);
    assert_redacted(&thread, &gone, &markers, &[]);
    assert_redacted(&sent(&server), &gone, &markers, &[]);
}

#[tokio::test(flavor = "multi_thread")]
async fn without_the_process_env_source_or_with_the_name_allowed_the_variable_stays() {
    let server = TestServer::start().await;
    let env = Env::with(&server, |options| {
        options.with_env_vars([
            ("API_TOKEN", "token-do-processo-livre"),
            ("DEBUG_TOKEN", "token-do-processo-debug"),
        ])
    })
    .await;
    for _ in 0..3 {
        server.reply(answer("Visto."));
    }
    let both = "token-do-processo-livre token-do-processo-debug";

    let first = env.start(&format!("primeiro {both}")).await;
    let thread = first.thread();
    finish(first).await;
    instance_settings(
        &env,
        &json!({ "redaction": { "allow": ["env:DEBUG_TOKEN"] } }),
    );
    prompt(&env, thread, &format!("segundo {both}")).await;
    instance_settings(
        &env,
        &json!({ "redaction": { "sources": { "process_env": false } } }),
    );
    prompt(&env, thread, &format!("terceiro {both}")).await;

    let kept = transcript(&env, thread);
    assert!(
        kept.contains("primeiro [redacted:API_TOKEN] [redacted:DEBUG_TOKEN]"),
        "{kept}"
    );
    assert!(
        kept.contains("segundo [redacted:API_TOKEN] token-do-processo-debug"),
        "{kept}"
    );
    assert!(kept.contains(&format!("terceiro {both}")), "{kept}");
}

const AWS_CREDENTIALS: &str = "\
[default]
aws_access_key_id = id-de-acesso-publico
aws_secret_access_key = segredo-aws-do-default
; comentário
[trabalho]
aws_secret_access_key=segredo-aws-do-trabalho
aws_session_token = sessao-aws-do-trabalho
region = regiao-comprida-1
";

const DOCKER_CONFIG: &str = r#"{
  "auths": {
    "registry.example.com": { "auth": "YXV0aC1kby1kb2NrZXI=", "email": "pessoa@example.com" },
    "other.example.com": { "identitytoken": "token-de-identidade-docker" }
  },
  "credsStore": "armazem-de-credenciais"
}"#;

const GH_HOSTS: &str = "\
github.com:
    user: usuaria-do-github
    oauth_token: oauth-do-github-com
    git_protocol: https
ghe.example.com:
    oauth_token: oauth-do-ghe-example
";

const NPMRC: &str = "\
registry=https://registro.example.com/
//registro.example.com/:_authToken=\"token-do-npm-escopo\"
_authToken=token-do-npm-global
//outro.example.com/:_password=senha-base64-do-npm
//outro.example.com/:username=usuaria-do-npm
# _authToken=comentado-no-npmrc
";

const NETRC: &str = "\
machine api.example.com login usuaria-netrc password senha-da-api-netrc
# comentário
machine git.example.com
  login outra-usuaria
  password senha-do-git-netrc
macdef init
  password senha-dentro-do-macdef

default login anonimo password senha-do-default-netrc
";

/// Os arquivos de credencial falsos na pasta home temporária.
fn credential_files(home: &Path) {
    write(&home.join(".aws/credentials"), AWS_CREDENTIALS);
    write(&home.join(".docker/config.json"), DOCKER_CONFIG);
    write(&home.join(".config/gh/hosts.yml"), GH_HOSTS);
    write(&home.join(".npmrc"), NPMRC);
    write(&home.join(".netrc"), NETRC);
}

#[tokio::test(flavor = "multi_thread")]
async fn only_the_secret_fields_of_the_credential_files_of_the_home_leave_the_thread() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let home = env.home();
    credential_files(&home);
    let files = [
        ".aws/credentials",
        ".docker/config.json",
        ".config/gh/hosts.yml",
        ".npmrc",
        ".netrc",
    ]
    .map(|file| home.join(file).display().to_string())
    .join(" ");
    server.reply(terminal(&format!("cat {files}")));
    server.reply(answer("Lido."));

    let (_, outcome) = finish(env.start("Leia as credenciais").await).await;

    let gone = [
        "segredo-aws-do-default",
        "segredo-aws-do-trabalho",
        "sessao-aws-do-trabalho",
        "YXV0aC1kby1kb2NrZXI=",
        "token-de-identidade-docker",
        "oauth-do-github-com",
        "oauth-do-ghe-example",
        "token-do-npm-escopo",
        "token-do-npm-global",
        "senha-base64-do-npm",
        "senha-da-api-netrc",
        "senha-do-git-netrc",
        "senha-do-default-netrc",
    ];
    let markers = [
        "aws_secret_access_key = [redacted:aws_secret_access_key]",
        "aws_session_token = [redacted:aws_session_token]",
        "[redacted:auth]",
        "[redacted:identitytoken]",
        "oauth_token: [redacted:oauth_token]",
        "_authToken=\\\"[redacted:_authToken]\\\"",
        "_password=[redacted:_password]",
        "password [redacted:password]",
    ];
    let kept = [
        "id-de-acesso-publico",
        "regiao-comprida-1",
        "pessoa@example.com",
        "armazem-de-credenciais",
        "usuaria-do-github",
        "usuaria-do-npm",
        "comentado-no-npmrc",
        "usuaria-netrc",
        "senha-dentro-do-macdef",
    ];
    let thread = transcript(&env, outcome.turn.thread_id);
    assert_redacted(&thread, &gone, &markers, &kept);
    assert_redacted(&sent(&server), &gone, &markers, &kept);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_missing_or_broken_credential_file_does_not_stop_the_turn_nor_the_others() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let home = env.home();
    write(&home.join(".docker/config.json"), "{ quebrado");
    write(&home.join(".config/gh/hosts.yml"), "github.com: [quebrado");
    write(&home.join(".npmrc"), "_authToken=token-do-npm-que-vale\n");
    fs::create_dir_all(home.join(".netrc")).unwrap();
    server.reply(answer("Visto."));

    let (_, outcome) = finish(env.start("token-do-npm-que-vale").await).await;

    assert_eq!(
        outcome.turn.state,
        TurnState::Completed {
            stop: StopReason::EndTurn
        }
    );
    let kept = transcript(&env, outcome.turn.thread_id);
    assert!(kept.contains("[redacted:_authToken]"), "{kept}");
}

#[tokio::test(flavor = "multi_thread")]
async fn without_the_credential_files_source_or_with_the_field_allowed_the_value_stays() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    credential_files(&env.home());
    for _ in 0..3 {
        server.reply(answer("Visto."));
    }
    let both = "oauth-do-github-com senha-do-git-netrc";

    let first = env.start(&format!("primeiro {both}")).await;
    let thread = first.thread();
    finish(first).await;
    instance_settings(&env, &json!({ "redaction": { "allow": ["env:password"] } }));
    prompt(&env, thread, &format!("segundo {both}")).await;
    instance_settings(
        &env,
        &json!({ "redaction": { "sources": { "credential_files": false } } }),
    );
    prompt(&env, thread, &format!("terceiro {both}")).await;

    let kept = transcript(&env, thread);
    assert!(
        kept.contains("primeiro [redacted:oauth_token] [redacted:password]"),
        "{kept}"
    );
    assert!(
        kept.contains("segundo [redacted:oauth_token] senha-do-git-netrc"),
        "{kept}"
    );
    assert!(kept.contains(&format!("terceiro {both}")), "{kept}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_name_with_a_hyphen_from_mise_toml_is_freed_by_env_in_the_allow() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    write(
        &env.project().join("mise.toml"),
        "[env]\napi-key = \"valor-do-mise-kebab-123\"\n",
    );
    for _ in 0..2 {
        server.reply(answer("Visto."));
    }

    let first = env.start("primeiro valor-do-mise-kebab-123").await;
    let thread = first.thread();
    finish(first).await;
    instance_settings(&env, &json!({ "redaction": { "allow": ["env:api-key"] } }));
    prompt(&env, thread, "segundo valor-do-mise-kebab-123").await;

    let kept = transcript(&env, thread);
    assert!(kept.contains("primeiro [redacted:api-key]"), "{kept}");
    assert!(kept.contains("segundo valor-do-mise-kebab-123"), "{kept}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_debug_of_the_runtime_leaves_the_source_values_out() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    write(
        &env.project().join(".env"),
        "API_TOKEN=valor-que-o-debug-esconde\n",
    );
    server.reply(answer("Visto."));
    finish(env.start("Olá.").await).await;

    let shown = format!("{:?}", env.runtime);

    assert!(!shown.contains("valor-que-o-debug-esconde"), "{shown}");
    assert!(shown.contains("DiskSources"), "{shown}");
}

const VAULT_VALUE: &str = "valor-do-segredo-do-cofre";

/// Um hook `PreToolUse` do `Bash` que avisa a credencial do provider e o valor do cofre.
fn credential_hook(dir: &Path) -> Value {
    let hook = dir.join("hook.sh");
    write(
        &hook,
        &format!(
            "#!/bin/sh\necho '{{\"systemMessage\": \"a chave é {KEY} e o cofre {VAULT_VALUE}\"}}'\n"
        ),
    );
    json!({ "PreToolUse": [{
        "matcher": "Bash",
        "hooks": [{ "type": "command", "command": xprotect::bash(&hook) }]
    }] })
}

#[tokio::test(flavor = "multi_thread")]
async fn without_the_vault_source_its_values_stay_and_the_provider_credential_is_still_redacted() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    env.runtime
        .secrets()
        .set(&"COFRE_TOKEN".parse().unwrap(), VAULT_VALUE)
        .await
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let hooks = credential_hook(dir.path());
    for (vault, prompt_text) in [(false, "desligado"), (true, "ligado")] {
        instance_settings(
            &env,
            &json!({ "hooks": hooks, "redaction": { "sources": { "vault": vault } } }),
        );
        server.reply(terminal(&format!("echo {prompt_text} {VAULT_VALUE}")));
        server.reply(answer("Pronto."));

        let (events, outcome) =
            finish(env.start(&format!("{prompt_text} {VAULT_VALUE}")).await).await;

        let notices: Vec<String> = events
            .iter()
            .filter_map(|event| match event {
                TurnEvent::Hook(notice) => Some(notice.text.clone()),
                _ => None,
            })
            .collect();
        let kept = transcript(&env, outcome.turn.thread_id);
        if vault {
            assert_eq!(
                notices,
                ["a chave é [redacted] e o cofre [redacted:COFRE_TOKEN]"]
            );
            assert!(!kept.contains(VAULT_VALUE), "{kept}");
            assert!(kept.contains("ligado [redacted:COFRE_TOKEN]"), "{kept}");
        } else {
            assert_eq!(
                notices,
                [format!("a chave é [redacted] e o cofre {VAULT_VALUE}")]
            );
            assert!(kept.contains(&format!("desligado {VAULT_VALUE}")), "{kept}");
        }
        assert!(!kept.contains(KEY), "{kept}");
    }
}

/// A chave que o `trama auth login` guardou para o `OpenRouter`, sem casar com os padrões.
const STORED_KEY: &str = "chave-guardada-do-openrouter";

#[tokio::test(flavor = "multi_thread")]
async fn the_provider_credentials_are_always_redacted_by_name_with_every_source_off() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let options = Options::default()
        .with_key_source(env.keys.clone())
        .with_env(|_| None);
    Auth::new(Instance::at(env.instance()), &options)
        .store_key(&ProviderId::OpenRouter, STORED_KEY)
        .await
        .unwrap();
    instance_settings(
        &env,
        &json!({ "redaction": {
            "sources": {
                "vault": false, "checkout_files": false, "process_env": false,
                "credential_files": false, "patterns": false,
            },
            "allow": ["env:ANTHROPIC_API_KEY", "env:OPENROUTER_API_KEY"],
        } }),
    );
    server.reply(terminal(&format!("echo {KEY} {STORED_KEY}")));
    server.reply(answer("Pronto."));

    let (_, outcome) = finish(env.start(&format!("as chaves {KEY} e {STORED_KEY}")).await).await;

    let markers = [
        "as chaves [redacted:ANTHROPIC_API_KEY] e [redacted:OPENROUTER_API_KEY]",
        "echo [redacted:ANTHROPIC_API_KEY] [redacted:OPENROUTER_API_KEY]",
    ];
    for text in [transcript(&env, outcome.turn.thread_id), sent(&server)] {
        assert_redacted(&text, &[KEY, STORED_KEY], &markers, &[]);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_workspace_file_is_refused_with_any_source_switch_and_trama_settings_keeps_the_scope() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let opened = env.runtime.open_workspace(env.project()).await.unwrap();
    let workspace = opened.opened.workspace.id;
    let file = env.project().join(".trama").join("settings.json");
    for source in ["vault", "checkout_files", "process_env", "credential_files"] {
        write(
            &file,
            &json!({ "redaction": { "sources": { source: false } } }).to_string(),
        );
        let error = env.runtime.settings(workspace).await.unwrap_err();
        let RuntimeError::Settings(SettingsError::Invalid { key, message, .. }) = &error else {
            panic!("não é uma chave recusada: {error:?}");
        };
        assert_eq!(key, "redaction.sources", "{source}");
        assert!(
            message.contains("só vale nas settings da instância"),
            "{message}"
        );
    }
    fs::remove_file(&file).unwrap();

    let set = |scope: &str, source: &str| json!({ "op": "set", "scope": scope, "path": format!("/redaction/sources/{source}"), "value": false });
    let changes = [
        set("instance", "vault"),
        set("instance", "checkout_files"),
        set("instance", "process_env"),
        set("instance", "credential_files"),
        set("workspace", "process_env"),
    ];
    for change in &changes {
        server.reply(tool_call("trama_settings", change));
    }
    server.reply(tool_call(
        "trama_settings",
        &json!({ "op": "get", "scope": "instance", "path": "/redaction/sources" }),
    ));
    server.reply(answer("Pronto."));
    finish(env.start("Mude as settings").await).await;

    let results: Vec<(String, bool)> = server
        .requests()
        .iter()
        .filter_map(|request| {
            let request = request.json();
            let messages = request["messages"].as_array().filter(|m| m.len() >= 3)?;
            let result = &messages[messages.len() - 1]["content"][0];
            Some((
                result["content"].as_str().unwrap_or_default().to_owned(),
                result["is_error"].as_bool().unwrap_or(false),
            ))
        })
        .collect();
    let failed: Vec<bool> = results.iter().map(|(_, failed)| *failed).collect();
    assert_eq!(
        failed,
        [false, false, false, false, true, false],
        "{results:?}"
    );
    assert!(results[4].0.contains("redaction.sources"), "{results:?}");
    let instance: Value =
        serde_json::from_str(&fs::read_to_string(env.runtime.instance().settings()).unwrap())
            .unwrap();
    assert_eq!(
        instance["redaction"]["sources"],
        json!({ "vault": false, "checkout_files": false, "process_env": false, "credential_files": false })
    );
    assert!(results[5].0.contains("credential_files"), "{results:?}");
    // A troca recusada no workspace não grava o arquivo dele, que o teste apagou antes.
    assert!(
        !file.exists(),
        "{}",
        fs::read_to_string(&file).unwrap_or_default()
    );
}
