//! A redação dos segredos do cofre (I51, I57) pela API do runtime: o valor com a redação ligada
//! sai do conteúdo da thread que fica gravado e que o modelo lê, e do texto dos avisos de hook. O
//! agente lê e muda as opções de cada segredo pela `trama_settings`, sem ver o valor.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::fs;

use common::anthropic::{message_end, message_start, text_block};
use common::{Env, KEY, Reply, TestServer, finish, tool_use_block, without_agent};
use serde_json::{Value, json};
use trama_core::{ContentBlock, HookNoticeKind, StopReason, ThreadId, TurnState};
use trama_runtime::secrets::{SecretName, Secrets};
use trama_runtime::{Instance, Options, TurnEvent};

const TOKEN: &str = "ghp_segredo_do_cofre";

fn name(text: &str) -> SecretName {
    text.parse().unwrap()
}

fn answer(text: &str) -> Reply {
    Reply::sse(message_start("msg_1", 10) + &text_block(0, &[text]) + &message_end("end_turn", 1))
}

fn tool_call(name: &str, input: &Value) -> Reply {
    Reply::sse(
        message_start("msg_1", 10)
            + &tool_use_block(0, "toolu_1", name, input)
            + &message_end("tool_use", 5),
    )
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

fn settings(env: &Env, settings: &Value) {
    fs::write(env.runtime.instance().settings(), settings.to_string()).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_vault_value_leaves_the_prompt_the_tool_results_and_the_reply_of_the_thread() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    env.runtime
        .secrets()
        .set(&name("GITHUB_TOKEN"), TOKEN)
        .await
        .unwrap();
    fs::write(env.project().join("token.txt"), format!("token={TOKEN}\n")).unwrap();
    server.reply(tool_call("read_file", &json!({ "path": "token.txt" })));
    server.reply(answer(&format!("Achei {TOKEN} no arquivo.")));

    let (_, outcome) = finish(env.start(&format!("O token {TOKEN} vale?")).await).await;

    assert_eq!(
        outcome.turn.state,
        TurnState::Completed {
            stop: StopReason::EndTurn
        }
    );
    let kept = transcript(&env, outcome.turn.thread_id);
    assert!(!kept.contains(TOKEN), "{kept}");
    assert!(
        kept.contains("O token [redacted:GITHUB_TOKEN] vale?"),
        "{kept}"
    );
    assert!(kept.contains("token=[redacted:GITHUB_TOKEN]"), "{kept}");
    assert!(
        kept.contains("Achei [redacted:GITHUB_TOKEN] no arquivo."),
        "{kept}"
    );
    let sent = sent(&server);
    assert!(!sent.contains(TOKEN), "{sent}");
    assert!(sent.contains("[redacted:GITHUB_TOKEN]"), "{sent}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_long_tool_output_keeps_its_pages_without_the_vault_values() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    env.runtime
        .secrets()
        .set(&name("GITHUB_TOKEN"), TOKEN)
        .await
        .unwrap();
    let filler = "linha de enchimento\n".repeat(2_000);
    fs::write(
        env.project().join("grande.txt"),
        format!("token={TOKEN}\n{filler}"),
    )
    .unwrap();
    server.reply(tool_call(
        "terminal",
        &json!({ "command": "cat grande.txt" }),
    ));
    server.reply(answer("Lido."));

    let (_, outcome) = finish(env.start("Leia o arquivo").await).await;

    let request = server.requests().last().unwrap().json();
    let result = request["messages"][2]["content"][0]["content"]
        .as_str()
        .unwrap()
        .to_owned();
    let (_, retained) = result.split_once("retained as `").unwrap();
    let (handle, _) = retained.split_once('`').unwrap();
    let first = env
        .other_connection()
        .tool_output_page(outcome.turn.thread_id, handle, 1)
        .unwrap()
        .unwrap();
    assert!(first.contains("token=[redacted:GITHUB_TOKEN]"), "{first}");
    assert!(!first.contains(TOKEN));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_hook_notice_shows_and_keeps_no_vault_value() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    env.runtime
        .secrets()
        .set(&name("GITHUB_TOKEN"), TOKEN)
        .await
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let hook = dir.path().join("hook.sh");
    fs::write(
        &hook,
        format!(
            "#!/bin/sh\necho '{{\"systemMessage\": \"o token é {TOKEN}\", \
             \"hookSpecificOutput\": {{\"hookEventName\": \"PreToolUse\", \
             \"additionalContext\": \"use {TOKEN}\"}}}}'\n"
        ),
    )
    .unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let command = format!("'{}'", hook.display());
    settings(
        &env,
        &json!({ "hooks": { "PreToolUse": [{
            "matcher": "Bash",
            "hooks": [{ "type": "command", "command": command }]
        }] } }),
    );
    server.reply(tool_call("terminal", &json!({ "command": "echo oi" })));
    server.reply(answer("Pronto."));

    let (events, outcome) = finish(env.start("Rode o comando").await).await;

    let shown: Vec<String> = events
        .iter()
        .filter_map(|event| match event {
            TurnEvent::Hook(notice) => Some(notice.text.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(
        shown,
        [
            "o token é [redacted:GITHUB_TOKEN]",
            "use [redacted:GITHUB_TOKEN]"
        ]
    );
    let recorded = env
        .other_connection()
        .load_transcript(outcome.turn.thread_id)
        .unwrap();
    let kept: Vec<_> = recorded
        .turns
        .iter()
        .flat_map(|record| &record.messages)
        .flat_map(|message| &message.content)
        .filter_map(|block| match block {
            ContentBlock::Hook(notice) => Some((notice.kind, notice.text.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(
        kept,
        [
            (
                HookNoticeKind::Message,
                "o token é [redacted:GITHUB_TOKEN]".to_owned()
            ),
            (
                HookNoticeKind::Context,
                "use [redacted:GITHUB_TOKEN]".to_owned()
            ),
        ]
    );
    assert!(!sent(&server).contains(TOKEN));
    assert!(!transcript(&env, outcome.turn.thread_id).contains(TOKEN));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_secret_with_redaction_off_or_too_short_stays_in_the_thread() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    settings(
        &env,
        &json!({ "secrets": { "PUBLICO": { "redact": false }, "COFRE": { "redact": null } } }),
    );
    let secrets = env.runtime.secrets();
    secrets
        .set(&name("PUBLICO"), "valor-publico-123")
        .await
        .unwrap();
    secrets.set(&name("CURTO"), "abc1234").await.unwrap();
    secrets
        .set(&name("COFRE"), "valor-do-cofre-456")
        .await
        .unwrap();
    server.reply(answer("Ok."));

    let (_, outcome) = finish(
        env.start("valor-publico-123 abc1234 valor-do-cofre-456")
            .await,
    )
    .await;

    let kept = transcript(&env, outcome.turn.thread_id);
    assert!(
        kept.contains("valor-publico-123 abc1234 [redacted:COFRE]"),
        "{kept}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_vault_that_does_not_open_leaves_the_turn_running() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    env.runtime
        .secrets()
        .set(&name("GITHUB_TOKEN"), TOKEN)
        .await
        .unwrap();
    env.keys.fail_with("o keychain está trancado");
    server.reply(answer("Ok."));

    let (_, outcome) = finish(env.start("segue o turno").await).await;

    assert_eq!(
        outcome.turn.state,
        TurnState::Completed {
            stop: StopReason::EndTurn
        }
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_secret_set_by_another_process_is_redacted_from_the_next_prompt() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    server.reply(answer("Primeiro."));
    let (_, first) = finish(env.start("antes do segredo").await).await;
    let thread = first.turn.thread_id;
    let other = Secrets::new(
        Instance::at(env.instance()),
        &Options::default().with_key_source(env.keys.clone()),
    );
    other
        .set(&name("NOVO"), "segredo-de-outro-processo")
        .await
        .unwrap();
    server.reply(answer("Segundo."));

    let sent = env
        .runtime
        .prompt_thread(
            thread,
            trama_runtime::Prompt::text("agora segredo-de-outro-processo"),
        )
        .await
        .unwrap();

    let trama_runtime::Sent::Started(handle) = sent else {
        panic!("o prompt ficou na fila");
    };
    finish(handle).await;
    let kept = transcript(&env, thread);
    assert!(kept.contains("agora [redacted:NOVO]"), "{kept}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_value_from_1password_or_from_the_environment_is_redacted_once_resolved() {
    let server = TestServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let op = dir.path().join("op");
    fs::write(&op, "#!/bin/sh\nprintf 'ghp_do_1password_123'\n").unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&op, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let base_url = server.base_url();
    let path = dir.path().display().to_string();
    let env = Env::with(&server, move |options| {
        options.with_env(without_agent(move |name| match name {
            "ANTHROPIC_API_KEY" => Some(KEY.to_owned()),
            "ANTHROPIC_BASE_URL" => Some(base_url.clone()),
            "PATH" => Some(path.clone()),
            "DECLARADO" => Some("valor-do-ambiente-1".to_owned()),
            "SEM_REDACAO" => Some("valor-do-ambiente-2".to_owned()),
            "SOLTO" => Some("valor-do-ambiente-3".to_owned()),
            _ => None,
        }))
    })
    .await;
    settings(
        &env,
        &json!({ "secrets": { "DECLARADO": {}, "SEM_REDACAO": { "redact": false } } }),
    );
    let secrets = env.runtime.secrets();
    secrets
        .set(&name("OP_TOKEN"), "op://Dev/GitHub/token")
        .await
        .unwrap();
    assert_eq!(
        secrets.redact("ghp_do_1password_123"),
        "ghp_do_1password_123"
    );

    secrets.resolve(&name("OP_TOKEN")).await.unwrap();
    for each in ["DECLARADO", "SEM_REDACAO", "SOLTO"] {
        secrets.lookup(&name(each)).await.unwrap().unwrap();
    }

    assert_eq!(
        secrets.redact(
            "aviso: ghp_do_1password_123 valor-do-ambiente-1 valor-do-ambiente-2 \
             valor-do-ambiente-3"
        ),
        "aviso: [redacted:OP_TOKEN] [redacted:DECLARADO] valor-do-ambiente-2 valor-do-ambiente-3"
    );
    server.reply(answer("Ok."));
    let (_, outcome) = finish(env.start("o 1Password deu ghp_do_1password_123").await).await;
    let kept = transcript(&env, outcome.turn.thread_id);
    assert!(kept.contains("deu [redacted:OP_TOKEN]"), "{kept}");
    assert_eq!(secrets.redactions().len(), 2);
}

/// Roda um turno em que o modelo chama a `trama_settings` com `input` e devolve o resultado que
/// volta a ele, e se é erro.
async fn settings_tool(env: &Env, server: &TestServer, input: Value) -> (String, bool) {
    server.reply(tool_call("trama_settings", &input));
    server.reply(answer("Pronto."));
    finish(env.start("Mude a setting").await).await;
    let request = server.requests().last().unwrap().json();
    let result = &request["messages"][2]["content"][0];
    (
        result["content"].as_str().unwrap().to_owned(),
        result["is_error"].as_bool().unwrap(),
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn the_agent_reads_and_changes_the_options_of_a_secret_but_never_its_value() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    env.runtime.open_workspace(env.project()).await.unwrap();
    env.runtime
        .secrets()
        .set(&name("GITHUB_TOKEN"), TOKEN)
        .await
        .unwrap();

    let (changed, failed) = settings_tool(
        &env,
        &server,
        json!({
            "op": "set",
            "scope": "instance",
            "path": "/secrets/GITHUB_TOKEN",
            "value": { "description": "Token do GitHub", "redact": false }
        }),
    )
    .await;
    let (value, value_failed) = settings_tool(
        &env,
        &server,
        json!({
            "op": "set",
            "scope": "instance",
            "path": "/secrets/GITHUB_TOKEN/value",
            "value": TOKEN
        }),
    )
    .await;
    let (workspace, workspace_failed) = settings_tool(
        &env,
        &server,
        json!({ "op": "set", "scope": "workspace", "path": "/secrets/GITHUB_TOKEN", "value": {} }),
    )
    .await;
    let (read, read_failed) =
        settings_tool(&env, &server, json!({ "op": "get", "path": "/secrets" })).await;

    assert!(!failed, "{changed}");
    let file: Value =
        serde_json::from_str(&fs::read_to_string(env.runtime.instance().settings()).unwrap())
            .unwrap();
    assert_eq!(
        file["secrets"]["GITHUB_TOKEN"],
        json!({ "description": "Token do GitHub", "redact": false })
    );
    assert!(value_failed && value.contains("value"), "{value}");
    assert!(
        workspace_failed && workspace.contains("secrets"),
        "{workspace}"
    );
    assert!(!read_failed, "{read}");
    assert!(read.contains("Token do GitHub"), "{read}");
    assert!(!read.contains(TOKEN), "{read}");
}
