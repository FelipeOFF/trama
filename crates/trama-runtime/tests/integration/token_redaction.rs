//! A redação dos padrões de token pela API do runtime (J16 b, J17, J18, J39): um token que a pessoa
//! nunca cadastrou sai como `[redacted:<tipo>]` do transcript e do request ao modelo, com os
//! padrões da pessoa somados entre as camadas, o `redaction.allow` e a recusa do workspace.
//!
//! As amostras de token são sintéticas e montadas por partes.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::fs;
use std::path::PathBuf;

use common::anthropic::{message_end, message_start, text_block};
use common::xprotect;
use common::{Env, Reply, TestServer, finish, tool_use_block};
use serde_json::{Value, json};
use trama_core::{StopReason, ThreadId, TurnState};
use trama_runtime::{Prompt, RuntimeError, SettingsError, TurnEvent};

fn aws() -> String {
    ["AKIA", "ABCDEFGHIJ234567"].concat()
}

fn github() -> String {
    ["ghp_", "aB3dE5fG7hJ9kL1mN3pQ5rS7tU9vW1xY3zA5"].concat()
}

const ACME: &str = "acme_0123abcd";
const TICKET: &str = "TCK-4242";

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

fn instance_settings(env: &Env, settings: &Value) {
    fs::write(env.runtime.instance().settings(), settings.to_string()).unwrap();
}

fn workspace_file(env: &Env) -> PathBuf {
    env.project().join(".trama").join("settings.json")
}

fn workspace_settings(env: &Env, settings: &Value) {
    let file = workspace_file(env);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, settings.to_string()).unwrap();
}

fn patterns(kinds: &[(&str, &str)]) -> Value {
    kinds
        .iter()
        .map(|(kind, regex)| json!({ "type": kind, "regex": regex }))
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_partial_token_in_a_file_comment_is_redacted_in_the_request_and_the_message() {
    use trama_core::{
        CommentEntry, CommentGroup, CommentId, Comments, ContentBlock, FileExcerpt, MessageId,
    };

    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    instance_settings(
        &env,
        &json!({ "redaction": { "patterns": patterns(&[("acme-token", r"acme_[0-9a-f]{8}")]) } }),
    );
    server.reply(answer("Ready."));
    let handle = env.start("Review the configuration").await;
    let thread = handle.thread();
    finish(handle).await;

    let text = format!("token={ACME}");
    let at = text.find("0123").unwrap();
    let (excerpt, quote) = FileExcerpt::of_file("/work", "settings.txt", &text, at..at + 4);
    let group = CommentGroup {
        id: Some(CommentId::new()),
        message: MessageId::new(),
        offset: 0,
        before: String::new(),
        quote,
        after: String::new(),
        comments: vec![CommentEntry::new("Reviewer", "Check the token")],
        file: Some(excerpt),
    };
    let prompt = Prompt::new(vec![ContentBlock::Comments(Comments {
        groups: vec![group],
    })]);
    server.reply(answer("Noted."));
    let trama_runtime::Sent::Started(handle) =
        env.runtime.prompt_thread(thread, prompt).await.unwrap()
    else {
        panic!("the idle thread must start a turn");
    };
    finish(handle).await;

    let request = sent(&server);
    assert!(request.contains("<quote>[redacted:acme-token]</quote>"));
    let chain = env.runtime.comment_threads(thread).await.unwrap();
    assert_eq!(chain[0].group.quote, "[redacted:acme-token]");
    assert!(!request.contains(ACME));
    assert!(!transcript(&env, thread).contains(ACME));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_token_nobody_registered_leaves_the_transcript_and_the_request_as_its_type() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    fs::write(
        env.project().join("chaves.txt"),
        format!("gh={}\n", github()),
    )
    .unwrap();
    server.reply(tool_call("read_file", &json!({ "path": "chaves.txt" })));
    server.reply(answer(&format!("Achei {} também.", aws())));

    let (_, outcome) = finish(env.start(&format!("A chave {} vale?", aws())).await).await;

    assert_eq!(
        outcome.turn.state,
        TurnState::Completed {
            stop: StopReason::EndTurn
        }
    );
    let kept = transcript(&env, outcome.turn.thread_id);
    assert!(
        !kept.contains(&aws()) && !kept.contains(&github()),
        "{kept}"
    );
    assert!(kept.contains("A chave [redacted:aws-key] vale?"), "{kept}");
    assert!(kept.contains("gh=[redacted:github-token]"), "{kept}");
    assert!(kept.contains("Achei [redacted:aws-key] também."), "{kept}");
    let sent = sent(&server);
    assert!(
        !sent.contains(&aws()) && !sent.contains(&github()),
        "{sent}"
    );
    assert!(sent.contains("[redacted:aws-key]"), "{sent}");
    assert!(sent.contains("[redacted:github-token]"), "{sent}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_persons_patterns_add_up_between_the_instance_and_the_workspace() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    instance_settings(
        &env,
        &json!({ "redaction": { "patterns": patterns(&[("acme-token", r"acme_[0-9a-f]{8}")]) } }),
    );
    workspace_settings(
        &env,
        &json!({ "redaction": { "patterns": patterns(&[("ticket", r"TCK-\d+")]) } }),
    );
    server.reply(answer("Visto."));

    let (_, outcome) = finish(env.start(&format!("{ACME} e {TICKET}")).await).await;

    let kept = transcript(&env, outcome.turn.thread_id);
    assert!(
        kept.contains("[redacted:acme-token] e [redacted:ticket]"),
        "{kept}"
    );
    let sent = sent(&server);
    assert!(!sent.contains(ACME) && !sent.contains(TICKET), "{sent}");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_empty_or_null_list_in_the_workspace_keeps_the_instance_patterns() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    instance_settings(
        &env,
        &json!({ "redaction": { "patterns": patterns(&[("acme-token", r"acme_[0-9a-f]{8}")]) } }),
    );
    workspace_settings(&env, &json!({ "redaction": { "patterns": [] } }));
    server.reply(answer("Visto."));
    server.reply(answer("De novo."));

    let first = env.start(&format!("primeiro {ACME}")).await;
    let thread = first.thread();
    finish(first).await;
    workspace_settings(&env, &json!({ "redaction": { "patterns": null } }));
    let second = env
        .runtime
        .prompt_thread(thread, Prompt::text(format!("segundo {ACME}")))
        .await
        .unwrap()
        .started()
        .unwrap();
    finish(second).await;

    let kept = transcript(&env, thread);
    assert!(!kept.contains(ACME), "{kept}");
    assert!(kept.contains("primeiro [redacted:acme-token]"), "{kept}");
    assert!(kept.contains("segundo [redacted:acme-token]"), "{kept}");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_allowed_type_is_not_redacted_from_the_next_turn_and_the_old_transcript_stays() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    server.reply(answer("Visto."));
    server.reply(answer("De novo."));

    let first = env.start(&format!("primeiro {}", aws())).await;
    let thread = first.thread();
    finish(first).await;
    instance_settings(
        &env,
        &json!({ "redaction": { "allow": ["pattern:aws-key", "env:DEBUG_TOKEN"] } }),
    );
    let second = env
        .runtime
        .prompt_thread(
            thread,
            Prompt::text(format!("segundo {} {}", aws(), github())),
        )
        .await
        .unwrap()
        .started()
        .unwrap();
    finish(second).await;

    let kept = transcript(&env, thread);
    assert!(kept.contains("primeiro [redacted:aws-key]"), "{kept}");
    assert!(
        kept.contains(&format!("segundo {} [redacted:github-token]", aws())),
        "{kept}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn without_the_builtin_patterns_the_persons_patterns_still_redact() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    instance_settings(
        &env,
        &json!({ "redaction": {
            "sources": { "patterns": false },
            "patterns": patterns(&[("acme-token", r"acme_[0-9a-f]{8}")]),
        } }),
    );
    server.reply(answer("Visto."));

    let (_, outcome) = finish(env.start(&format!("{} {ACME}", aws())).await).await;

    let kept = transcript(&env, outcome.turn.thread_id);
    assert!(
        kept.contains(&format!("{} [redacted:acme-token]", aws())),
        "{kept}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_workspace_file_is_refused_with_the_allow_or_the_sources_of_the_instance() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let opened = env.runtime.open_workspace(env.project()).await.unwrap();
    let workspace = opened.opened.workspace.id;

    for (settings, key) in [
        (
            json!({ "redaction": { "allow": ["pattern:aws-key"] } }),
            "redaction.allow",
        ),
        (
            json!({ "redaction": { "sources": { "patterns": false } } }),
            "redaction.sources",
        ),
    ] {
        workspace_settings(&env, &settings);
        let error = env.runtime.settings(workspace).await.unwrap_err();
        let RuntimeError::Settings(SettingsError::Invalid {
            key: refused,
            message,
            ..
        }) = &error
        else {
            panic!("não é uma chave recusada: {error:?}");
        };
        assert_eq!(refused, key);
        assert!(
            message.contains("só vale nas settings da instância"),
            "{message}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_regex_that_does_not_compile_or_a_bad_type_refuses_the_file_and_the_check_points_the_key()
{
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let opened = env.runtime.open_workspace(env.project()).await.unwrap();
    let workspace = opened.opened.workspace.id;

    let cases = [
        (
            json!({ "redaction": { "patterns": [{ "type": "acme", "regex": "acme_[0-9" }] } }),
            "redaction.patterns.0.regex",
        ),
        (
            json!({ "redaction": { "patterns": [{ "type": "Acme_Token", "regex": "x" }] } }),
            "redaction.patterns.0.type",
        ),
        (
            json!({ "redaction": { "patterns": [{ "regex": "x" }] } }),
            "redaction.patterns.0",
        ),
        (
            json!({ "redaction": { "allow": ["DEBUG_TOKEN"] } }),
            "redaction.allow.0",
        ),
    ];
    for (settings, key) in cases {
        instance_settings(&env, &settings);
        let check = env.runtime.check_settings(Some(workspace)).await.unwrap();
        let problems: Vec<String> = check.problems.iter().map(ToString::to_string).collect();
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(
            problems[0].contains(&format!("`{key}`")),
            "{key}: {problems:?}"
        );
        assert!(env.runtime.settings(workspace).await.is_err());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_hook_notice_and_a_settings_change_notice_show_no_token() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let dir = tempfile::tempdir().unwrap();
    let hook = dir.path().join("hook.sh");
    fs::write(
        &hook,
        format!(
            "#!/bin/sh\necho '{{\"systemMessage\": \"a chave é {}\"}}'\n",
            aws()
        ),
    )
    .unwrap();
    instance_settings(
        &env,
        &json!({ "hooks": { "PreToolUse": [{
            "matcher": "Bash",
            "hooks": [{ "type": "command", "command": xprotect::bash(&hook) }]
        }] } }),
    );
    let added = json!([{
        "matcher": "Bash",
        "hooks": [{ "type": "command", "command": format!("echo {}", github()) }],
    }]);
    server.reply(tool_call("terminal", &json!({ "command": "echo oi" })));
    server.reply(tool_call(
        "trama_settings",
        &json!({ "op": "set", "scope": "workspace", "path": "/hooks/Stop", "value": added }),
    ));
    server.reply(answer("Pronto."));

    let (events, outcome) = finish(env.start("Rode o comando").await).await;

    let shown: Vec<String> = events
        .iter()
        .filter_map(|event| match event {
            TurnEvent::Hook(notice) => Some(notice.text.clone()),
            TurnEvent::SettingsChanged(change) => Some(format!("{change:?}")),
            _ => None,
        })
        .collect();
    let shown = shown.join("\n");
    assert!(shown.contains("a chave é [redacted:aws-key]"), "{shown}");
    assert!(shown.contains("echo [redacted:github-token]"), "{shown}");
    assert!(
        !shown.contains(&aws()) && !shown.contains(&github()),
        "{shown}"
    );
    let kept = transcript(&env, outcome.turn.thread_id);
    assert!(
        !kept.contains(&aws()) && !kept.contains(&github()),
        "{kept}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn trama_settings_changes_the_redaction_keys_with_the_same_scope_limits() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let set = |scope: &str, path: &str, value: Value| json!({ "op": "set", "scope": scope, "path": path, "value": value });
    let changes = [
        set("instance", "/redaction/allow", json!(["pattern:aws-key"])),
        set(
            "workspace",
            "/redaction/allow",
            json!(["pattern:github-token"]),
        ),
        set("workspace", "/redaction/sources/patterns", json!(false)),
        set(
            "workspace",
            "/redaction/patterns",
            patterns(&[("ticket", r"TCK-\d+")]),
        ),
    ];
    for change in &changes {
        server.reply(tool_call("trama_settings", change));
    }
    server.reply(answer("Pronto."));
    let handle = env.start("Mude as settings").await;
    finish(handle).await;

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
    assert_eq!(failed, [false, true, true, false], "{results:?}");
    assert!(results[1].0.contains("redaction.allow"), "{results:?}");
    let instance: Value =
        serde_json::from_str(&fs::read_to_string(env.runtime.instance().settings()).unwrap())
            .unwrap();
    assert_eq!(instance["redaction"]["allow"], json!(["pattern:aws-key"]));
    let workspace: Value =
        serde_json::from_str(&fs::read_to_string(workspace_file(&env)).unwrap()).unwrap();
    assert_eq!(
        workspace["redaction"],
        json!({ "patterns": patterns(&[("ticket", r"TCK-\d+")]) })
    );
}
