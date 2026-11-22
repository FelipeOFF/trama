//! As settings no `trama` de ponta a ponta (H44, H46): o `trama settings check` confere os arquivos
//! da instância e do workspace atual sem rodar turno, e o `trama run` recusa um arquivo fora do
//! schema com a chave e o arquivo.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::fs;
use std::path::{Path, PathBuf};

use common::anthropic::{message_end, message_start, text_block};
use common::{Cli, Reply, TestServer, output, stderr, stdout, tool_use_block};
use serde_json::{Value, json};
use trama_core::SystemClock;
use trama_db::Db;

fn write_settings(file: &Path, settings: &Value) {
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, settings.to_string()).unwrap();
}

fn instance_file(cli: &Cli) -> PathBuf {
    cli.instance().join("settings.json")
}

fn workspace_file(cli: &Cli) -> PathBuf {
    cli.project().join(".trama").join("settings.json")
}

/// Abre o projeto como workspace no banco da instância, como o `trama run` abriria.
fn open_workspace(cli: &Cli) {
    fs::create_dir_all(cli.instance()).unwrap();
    let mut db = Db::open(&cli.instance().join("trama.db"), SystemClock).unwrap();
    db.open_workspace(&cli.project()).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn settings_check_exits_with_zero_and_lists_the_files_when_they_hold() {
    let cli = Cli::new();
    open_workspace(&cli);
    write_settings(
        &instance_file(&cli),
        &json!({
            "$schema": "https://raw.githubusercontent.com/FelipeOFF/trama/main/settings.schema.json",
            "model": "local/llama",
            "providers": { "local": { "preset": "ollama" } },
            "agents": { "agy": { "command": "agy", "args": ["acp"] } },
        }),
    );

    let checked = output(
        cli.bare()
            .env("TRAMA_HOME", cli.instance())
            .args(["settings", "check"]),
    )
    .await;

    assert_eq!(checked.status.code(), Some(0), "{}", stderr(&checked));
    assert_eq!(stderr(&checked), "");
    let lines: Vec<String> = stdout(&checked).lines().map(str::to_owned).collect();
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert_eq!(lines[0], format!("ok: {}", instance_file(&cli).display()));
    assert!(lines[1].starts_with("sem arquivo: "), "{}", lines[1]);
    assert!(lines[1].ends_with(".trama/settings.json"), "{}", lines[1]);
}

#[tokio::test(flavor = "multi_thread")]
async fn settings_check_exits_with_two_pointing_every_problem_of_both_files() {
    let cli = Cli::new();
    open_workspace(&cli);
    write_settings(
        &instance_file(&cli),
        &json!({ "auto_resume": "sim", "sandbox": { "enable": true } }),
    );
    write_settings(
        &workspace_file(&cli),
        &json!({ "compaction": { "method": "rapido" } }),
    );

    let checked = output(
        cli.bare()
            .env("TRAMA_HOME", cli.instance())
            .args(["settings", "check"]),
    )
    .await;

    assert_eq!(checked.status.code(), Some(2), "{}", stderr(&checked));
    assert_eq!(stdout(&checked), "");
    let text = stderr(&checked);
    let problems: Vec<&str> = text.lines().collect();
    assert_eq!(problems.len(), 3, "{problems:?}");
    let instance = instance_file(&cli).display().to_string();
    for (problem, key) in problems.iter().zip(["auto_resume", "sandbox"]) {
        assert!(problem.starts_with("erro: "), "{problem}");
        assert!(problem.contains(&format!("`{key}`")), "{problem}");
        assert!(problem.contains(&instance), "{problem}");
    }
    assert!(
        problems[1].contains("a chave `enable` não existe"),
        "{}",
        problems[1]
    );
    assert!(
        problems[2].contains("`compaction.method`"),
        "{}",
        problems[2]
    );
    assert!(
        problems[2].contains(".trama/settings.json"),
        "{}",
        problems[2]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn settings_check_reads_the_merged_settings_as_a_turn_would() {
    let cli = Cli::new();
    open_workspace(&cli);
    write_settings(
        &instance_file(&cli),
        &json!({
            "model": "nao-existe/modelo",
            "providers": { "sem-api": { "base_url": "http://localhost:1" } },
            "agents": { "agy": { "args": ["acp"] } },
        }),
    );
    write_settings(
        &workspace_file(&cli),
        &json!({ "agents": { "agy": { "command": "  " } } }),
    );

    let checked = output(
        cli.bare()
            .env("TRAMA_HOME", cli.instance())
            .args(["settings", "check"]),
    )
    .await;

    assert_eq!(checked.status.code(), Some(2), "{}", stderr(&checked));
    let problems = stderr(&checked);
    assert_eq!(problems.lines().count(), 3, "{problems}");
    assert!(problems.contains("`nao-existe`"), "{problems}");
    assert!(problems.contains("`providers.sem-api`"), "{problems}");
    assert!(problems.contains("`agents.agy`"), "{problems}");
    assert!(
        problems.contains("o `command` precisa dizer o executável"),
        "{problems}"
    );
    let sem_api = problems
        .lines()
        .find(|line| line.contains("`providers.sem-api`"))
        .unwrap();
    assert!(
        sem_api.contains(&instance_file(&cli).display().to_string()),
        "{sem_api}"
    );
    let agy = problems
        .lines()
        .find(|line| line.contains("`agents.agy`"))
        .unwrap();
    assert!(
        agy.contains(&workspace_file(&cli).display().to_string()),
        "{agy}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn settings_check_refuses_a_jev_timeout_that_fits_no_duration_with_the_key_and_the_file() {
    let cli = Cli::new();
    open_workspace(&cli);
    write_settings(
        &instance_file(&cli),
        &json!({ "compaction": { "jev": { "timeout_secs": 1e30 } } }),
    );

    let checked = output(
        cli.bare()
            .env("TRAMA_HOME", cli.instance())
            .args(["settings", "check"]),
    )
    .await;

    assert_eq!(checked.status.code(), Some(2), "{}", stderr(&checked));
    let problems = stderr(&checked);
    assert!(
        problems.contains("`compaction.jev.timeout_secs`"),
        "{problems}"
    );
    assert!(
        problems.contains(&instance_file(&cli).display().to_string()),
        "{problems}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn api_preset_or_headers_in_a_provider_of_the_m3a_exit_with_two_naming_the_key_and_the_file()
{
    let server = TestServer::start().await;
    let cli = Cli::new();
    open_workspace(&cli);
    write_settings(
        &instance_file(&cli),
        &json!({ "providers": { "anthropic": { "headers": { "x-equipe": "trama" } } } }),
    );

    let checked = output(
        cli.bare()
            .env("TRAMA_HOME", cli.instance())
            .args(["settings", "check"]),
    )
    .await;
    let run = output(cli.trama(&server).args(["run", "Oi"])).await;

    let instance = instance_file(&cli).display().to_string();
    for refused in [&checked, &run] {
        assert_eq!(refused.status.code(), Some(2), "{}", stderr(refused));
        let error = stderr(refused);
        assert!(error.contains("`providers.anthropic.headers`"), "{error}");
        assert!(error.contains(&instance), "{error}");
        assert!(error.contains("provider custom"), "{error}");
    }
    assert!(server.requests().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn outside_a_workspace_settings_check_checks_only_the_instance_file() {
    let cli = Cli::new();
    write_settings(&instance_file(&cli), &json!({ "auto_resume": false }));
    write_settings(&workspace_file(&cli), &json!({ "nada": true }));

    let checked = output(
        cli.bare()
            .env("TRAMA_HOME", cli.instance())
            .args(["settings", "check"]),
    )
    .await;

    assert_eq!(checked.status.code(), Some(0), "{}", stderr(&checked));
    assert_eq!(
        stdout(&checked),
        format!("ok: {}\n", instance_file(&cli).display())
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn settings_check_refuses_a_file_that_is_not_a_json_object_and_fails_on_an_unreadable_one() {
    let cli = Cli::new();
    fs::create_dir_all(cli.instance()).unwrap();
    fs::write(instance_file(&cli), "[1, 2]").unwrap();

    let malformed = output(
        cli.bare()
            .env("TRAMA_HOME", cli.instance())
            .args(["settings", "check"]),
    )
    .await;
    fs::remove_file(instance_file(&cli)).unwrap();
    fs::create_dir(instance_file(&cli)).unwrap();
    let unreadable = output(
        cli.bare()
            .env("TRAMA_HOME", cli.instance())
            .args(["settings", "check"]),
    )
    .await;

    assert_eq!(malformed.status.code(), Some(2), "{}", stderr(&malformed));
    assert!(
        stderr(&malformed).contains("não são um objeto JSON"),
        "{}",
        stderr(&malformed)
    );
    assert_eq!(unreadable.status.code(), Some(1), "{}", stderr(&unreadable));
    assert!(
        stderr(&unreadable).starts_with("erro: "),
        "{}",
        stderr(&unreadable)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_run_with_a_settings_file_outside_the_schema_exits_with_two_naming_the_key_and_the_file()
{
    let server = TestServer::start().await;
    let cli = Cli::new();
    write_settings(
        &workspace_file(&cli),
        &json!({ "terminal": { "max_timeout": 1_000 } }),
    );

    let run = output(cli.trama(&server).args(["run", "Oi"])).await;

    assert_eq!(run.status.code(), Some(2), "{}", stderr(&run));
    let error = stderr(&run);
    assert!(error.contains("`terminal`"), "{error}");
    assert!(
        error.contains("a chave `max_timeout` não existe"),
        "{error}"
    );
    assert!(error.contains(".trama/settings.json"), "{error}");
    assert!(error.contains("`max_timeout_ms`"), "{error}");
    assert!(server.requests().is_empty());
}

/// A resposta do modelo que pede o terminal com `command`.
fn terminal(id: &str, command: &str) -> Reply {
    Reply::sse(
        message_start(&format!("msg_{id}"), 10)
            + &tool_use_block(0, id, "terminal", &json!({ "command": command }))
            + &message_end("tool_use", 5),
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn a_run_whose_settings_file_turns_invalid_keeps_going_and_warns_once_with_the_key_and_file()
{
    let server = TestServer::start().await;
    let cli = Cli::new();
    let file = instance_file(&cli);
    write_settings(&file, &json!({ "auto_resume": true }));
    let invalid = r#"{ "auto_resume": "sim" }"#;
    server.reply(terminal(
        "toolu_1",
        &format!("printf '%s' '{invalid}' > '{}'", file.display()),
    ));
    server.reply(terminal("toolu_2", "true"));
    server.reply(Reply::sse(
        message_start("msg_3", 10) + &text_block(0, &["Pronto."]) + &message_end("end_turn", 1),
    ));

    let run = output(cli.trama(&server).args(["run", "Mude as settings"])).await;

    assert_eq!(run.status.code(), Some(0), "{}", stderr(&run));
    assert_eq!(stdout(&run), "Pronto.\n");
    let error = stderr(&run);
    let warnings: Vec<&str> = error
        .lines()
        .filter(|line| line.contains("aviso"))
        .collect();
    assert_eq!(
        warnings,
        [format!(
            "· aviso: a setting `auto_resume` em {} não vale: precisa ser true ou false; o Trama \
             segue com as settings que valiam antes",
            file.display()
        )],
        "{error}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn settings_check_warns_a_hook_type_that_does_not_run_yet_and_still_exits_with_zero() {
    let cli = Cli::new();
    open_workspace(&cli);
    write_settings(
        &instance_file(&cli),
        &json!({ "hooks": { "PreToolUse": [{ "hooks": [{ "type": "agent", "prompt": "Confira" }] }] } }),
    );

    let checked = output(
        cli.bare()
            .env("TRAMA_HOME", cli.instance())
            .args(["settings", "check"]),
    )
    .await;

    assert_eq!(checked.status.code(), Some(0), "{}", stderr(&checked));
    assert_eq!(
        stderr(&checked),
        format!(
            "aviso: o hook `agent` do PreToolUse em {} é aceito e ainda não roda no Trama\n",
            instance_file(&cli).display()
        )
    );
    assert!(stdout(&checked).starts_with("ok: "), "{}", stdout(&checked));
}

#[tokio::test(flavor = "multi_thread")]
async fn settings_check_warns_about_an_unknown_hook_event_and_passes() {
    let cli = Cli::new();
    open_workspace(&cli);
    write_settings(
        &instance_file(&cli),
        &json!({ "hooks": { "PreToolUze": [] } }),
    );

    let checked = output(
        cli.bare()
            .env("TRAMA_HOME", cli.instance())
            .args(["settings", "check"]),
    )
    .await;

    assert_eq!(checked.status.code(), Some(0), "{}", stderr(&checked));
    assert_eq!(
        stderr(&checked),
        format!(
            "aviso: o hook `hooks.PreToolUze` em {} não vale e fica de fora: o evento não existe \
             no Claude Code\n",
            instance_file(&cli).display()
        )
    );
    assert!(stdout(&checked).starts_with("ok: "), "{}", stdout(&checked));
}
