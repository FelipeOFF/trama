//! O hook `http` pela API do motor (I03, I17 do grill do M4b; `docs/research/m4b-claude-code-hooks.md`
//! §3.4): a entrada vai por POST em JSON, e a resposta segue o contrato de um `command`, com um
//! servidor HTTP local e falso.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;
use crate::server;

use std::sync::{Arc, Mutex};

use common::{Bench, block, firing, notices, tool, within};
use serde_json::{Value, json};
use server::{Response, Server, closed_url};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;
use trama_core::{HookEvent, HookNoticeKind};
use trama_hooks::{Decision, Engine, Outcome, Provenance, Refusal, SecretRequest};

/// Um handler `http` para a URL.
fn http(url: &str) -> Value {
    json!({ "type": "http", "url": url })
}

#[tokio::test]
async fn the_input_goes_by_post_as_json_and_an_empty_2xx_is_a_silent_success() {
    let bench = Bench::new();
    let server = Server::start().await;
    let hooks = common::hooks_of(&block(
        HookEvent::PreToolUse,
        Some("Bash"),
        &[http(&server.url("/hooks/pre"))],
    ));
    let firing = tool(HookEvent::PreToolUse, "Bash", &json!({ "command": "ls" }));

    let tracked = bench
        .engine
        .fire_tracked(&hooks, &bench.session(), &firing, &CancellationToken::new())
        .await;

    assert_eq!(tracked.outcome, Outcome::default());
    assert_eq!(tracked.succeeded, [0]);
    let requests = server.requests();
    assert_eq!(requests.len(), 1);
    let request = &requests[0];
    assert_eq!(
        (request.method.as_str(), request.path.as_str()),
        ("POST", "/hooks/pre")
    );
    assert_eq!(request.header("content-type"), Some("application/json"));
    assert_eq!(
        request.json(),
        json!({
            "session_id": "thread",
            "cwd": bench.root().display().to_string(),
            "hook_event_name": "PreToolUse",
            "tool_name": "Bash",
            "tool_input": { "command": "ls" },
        })
    );
}

/// Dispara o evento com um hook `http` só, com campos a mais, numa sessão sem nada.
async fn one(bench: &Bench, event: HookEvent, url: &str, extra: &Value) -> Outcome {
    let mut handler = http(url);
    handler
        .as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    let firing = if event == HookEvent::PreToolUse {
        tool(event, "Bash", &json!({ "command": "ls" }))
    } else {
        firing(event, None)
    };
    bench.fire(&block(event, None, &[handler]), &firing).await
}

#[tokio::test]
async fn a_2xx_with_a_json_object_decides_as_the_stdout_of_a_command() {
    let bench = Bench::new();
    let server = Server::start().await;
    server.respond(Response::json(&json!({
        "hookSpecificOutput": {
            "hookEventName": "PreToolUse",
            "permissionDecision": "deny",
            "permissionDecisionReason": "nada de ls",
        },
    })));
    server.respond(Response::new(
        201,
        &format!(
            "\n{}\n",
            json!({ "hookSpecificOutput": { "additionalContext": "lembre dos testes" } })
        ),
    ));

    let denied = one(&bench, HookEvent::PreToolUse, &server.url("/"), &json!({})).await;
    let context = one(
        &bench,
        HookEvent::UserPromptSubmit,
        &server.url("/"),
        &json!({}),
    )
    .await;

    assert_eq!(
        denied.refusal,
        Some(Refusal {
            decision: Decision::Deny,
            reason: "nada de ls".to_owned(),
        })
    );
    assert_eq!(context.context, ["lembre dos testes"]);
    assert_eq!(context.refusal, None);
}

#[tokio::test]
async fn another_body_another_status_or_no_connection_is_a_failure_that_lets_the_action_go_on() {
    let bench = Bench::new();
    let server = Server::start().await;
    server.respond(Response::new(200, "texto puro"));
    server.respond(Response::new(200, "{quebrado}"));
    server.respond(Response::json(&json!({ "decision": "block" })).status(500));
    let closed = closed_url().await;

    let mut failures = Vec::new();
    for url in [server.url("/"), server.url("/"), server.url("/"), closed] {
        let outcome = one(&bench, HookEvent::UserPromptSubmit, &url, &json!({})).await;
        assert_eq!(outcome.refusal, None, "{outcome:?}");
        assert!(outcome.context.is_empty(), "{outcome:?}");
        let mut found = notices(&outcome);
        assert_eq!(found.len(), 1, "{outcome:?}");
        let (kind, text) = found.remove(0);
        assert_eq!(kind, HookNoticeKind::Failed);
        failures.push(text);
    }

    assert_eq!(
        failures[..3],
        [
            "respondeu com um corpo que não é um objeto JSON",
            "a saída não é um JSON válido: key must be a string at line 1 column 2",
            "respondeu com o status 500",
        ]
    );
    assert!(failures[3].starts_with("não conectou: "), "{failures:?}");
}

#[tokio::test]
async fn with_on_failure_block_a_failure_acts_as_the_exit_2_of_the_event() {
    let bench = Bench::new();
    let server = Server::start().await;
    server.respond(Response::new(503, ""));

    let outcome = one(
        &bench,
        HookEvent::PreToolUse,
        &server.url("/"),
        &json!({ "onFailure": "block" }),
    )
    .await;

    assert_eq!(
        outcome.refusal,
        Some(Refusal {
            decision: Decision::Deny,
            reason: "respondeu com o status 503".to_owned(),
        })
    );
}

#[tokio::test]
async fn the_timeout_cancels_the_request_and_lets_the_action_go_on_unless_on_failure_blocks() {
    let bench = Bench::new();
    let server = Server::start().await;
    let gate = Arc::new(Notify::new());
    server.respond(Response::new(200, "").until(&gate));
    server.respond(Response::new(200, "").until(&gate));

    let free = one(
        &bench,
        HookEvent::PreToolUse,
        &server.url("/"),
        &json!({ "timeout": 0.2 }),
    )
    .await;
    let blocked = one(
        &bench,
        HookEvent::PreToolUse,
        &server.url("/"),
        &json!({ "timeout": 0.2, "onFailure": "block" }),
    )
    .await;

    assert_eq!(free.refusal, None);
    assert_eq!(
        notices(&free),
        [(
            HookNoticeKind::Failed,
            "passou de 0.2 s e foi cancelado".to_owned()
        )]
    );
    assert_eq!(
        blocked.refusal,
        Some(Refusal {
            decision: Decision::Deny,
            reason: "passou de 0.2 s e foi cancelado".to_owned(),
        })
    );
}

#[tokio::test]
async fn cancelling_the_event_interrupts_the_request() {
    let bench = Bench::new();
    let server = Server::start().await;
    let gate = Arc::new(Notify::new());
    server.respond(Response::new(200, "").until(&gate));
    let hooks = common::hooks_of(&block(
        HookEvent::PreToolUse,
        None,
        &[http(&server.url("/"))],
    ));
    let cancel = CancellationToken::new();
    let session = bench.session();
    let firing = tool(HookEvent::PreToolUse, "Bash", &json!({ "command": "ls" }));

    let fired = bench.engine.fire(&hooks, &session, &firing, &cancel);
    let cancelled = async {
        server.received(1).await;
        cancel.cancel();
    };
    let (outcome, ()) = within(async { tokio::join!(fired, cancelled) }).await;

    assert!(outcome.interrupted, "{outcome:?}");
    assert_eq!(outcome.notices, []);
}

#[tokio::test]
async fn the_status_message_shows_when_the_request_starts() {
    let bench = Bench::new();
    let server = Server::start().await;
    let seen = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&seen);
    let mut session = bench.session();
    session.status = Some(Arc::new(move |notice| sink.lock().unwrap().push(notice)));
    let url = server.url("/check");
    let hooks = json!({ "Stop": [{ "hooks": [
        { "type": "http", "url": url, "statusMessage": "Conferindo" },
    ] }] });

    bench
        .fire_in(&session, &hooks, &firing(HookEvent::Stop, None))
        .await;

    assert_eq!(
        *seen.lock().unwrap(),
        [common::notice(
            HookEvent::Stop,
            &url,
            HookNoticeKind::Running,
            "Conferindo"
        )]
    );
}

#[tokio::test]
async fn the_headers_expand_only_the_variables_in_allowed_env_vars_and_others_become_empty() {
    let bench = Bench::new();
    let server = Server::start().await;
    let engine = Engine::new([
        ("TOKEN".into(), "abc-123".into()),
        ("OTHER".into(), "xyz".into()),
        ("INJECTED".into(), "um\r\nX-Evil: sim".into()),
    ]);
    let hooks = common::hooks_of(&json!({ "Stop": [{ "hooks": [{
        "type": "http",
        "url": server.url("/"),
        "headers": {
            "Authorization": "Bearer $TOKEN",
            "X-Both": "${TOKEN}|${OTHER}|$OTHER",
            "X-Absent": "a${ABSENT}b",
            "X-Literal": "custa $5 e $",
            "X-Injected": "$INJECTED",
            "Content-Length": "999",
            "Transfer-Encoding": "chunked",
        },
        "allowedEnvVars": ["TOKEN", "ABSENT", "INJECTED"],
    }] }] }));

    let outcome = engine
        .fire(
            &hooks,
            &bench.session(),
            &firing(HookEvent::Stop, None),
            &CancellationToken::new(),
        )
        .await;

    assert_eq!(outcome, Outcome::default());
    let request = &server.requests()[0];
    let header = |name| request.header(name);
    assert_eq!(header("authorization"), Some("Bearer abc-123"));
    assert_eq!(header("x-both"), Some("abc-123||"));
    assert_eq!(header("x-absent"), Some("ab"));
    assert_eq!(header("x-literal"), Some("custa $5 e $"));
    assert_eq!(header("x-injected"), Some("umX-Evil: sim"));
    assert_eq!(header("x-evil"), None);
    assert_eq!(header("transfer-encoding"), None);
    assert_eq!(
        header("content-length"),
        Some(request.body.len().to_string().as_str())
    );
}

#[tokio::test]
async fn a_header_value_that_does_not_fit_in_a_request_is_a_failure_before_sending() {
    let bench = Bench::new();
    let server = Server::start().await;

    let outcome = one(
        &bench,
        HookEvent::Stop,
        &server.url("/"),
        &json!({ "headers": { "X-Control": "a\u{1}b" } }),
    )
    .await;

    assert_eq!(
        notices(&outcome),
        [(
            HookNoticeKind::Failed,
            "o header `X-Control` não vale num request HTTP".to_owned()
        )]
    );
    assert!(server.requests().is_empty());
}

#[tokio::test]
async fn the_policy_of_the_session_keeps_other_urls_from_running_and_limits_the_variables() {
    let bench = Bench::new();
    let server = Server::start().await;
    let engine = Engine::new([
        ("TOKEN".into(), "abc-123".into()),
        ("OTHER".into(), "xyz".into()),
    ]);
    let handler = |path: &str| {
        json!({
            "type": "http",
            "url": server.url(path),
            "headers": { "X-Token": "$TOKEN", "X-Other": "$OTHER" },
            "allowedEnvVars": ["TOKEN", "OTHER"],
        })
    };
    let hooks = common::hooks_of(&block(
        HookEvent::Stop,
        None,
        &[handler("/permitido"), handler("/fora")],
    ));
    let mut session = bench.session();
    session.http.allow_urls([server.url("/permitido")]);
    session.http.allow_env_vars(["TOKEN".to_owned()]);

    let outcome = engine
        .fire(
            &hooks,
            &session,
            &firing(HookEvent::Stop, None),
            &CancellationToken::new(),
        )
        .await;

    let requests = server.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].path, "/permitido");
    assert_eq!(requests[0].header("x-token"), Some("abc-123"));
    assert_eq!(requests[0].header("x-other"), Some(""));
    assert_eq!(
        outcome.notices,
        [common::notice(
            HookEvent::Stop,
            &server.url("/fora"),
            HookNoticeKind::Failed,
            "a URL não casa com nenhum padrão do `allowedHttpHookUrls`"
        )]
    );
}

#[tokio::test]
async fn a_variable_missing_from_the_environment_comes_from_the_secrets_of_the_session() {
    let bench = Bench::new();
    let server = Server::start().await;
    let engine = Engine::new([("TOKEN".into(), "do-ambiente".into())]);
    let mut hooks = common::hooks_of(&json!({ "Stop": [{ "hooks": [{
        "type": "http",
        "url": server.url("/"),
        "headers": {
            "X-Token": "$TOKEN",
            "X-Cofre": "Bearer ${COFRE}",
            "X-Sem": "${SEM}",
            "X-Fora": "$FORA",
        },
        "allowedEnvVars": ["TOKEN", "COFRE", "SEM"],
    }] }] }));
    hooks[0].provenance = Provenance::Checkout;
    let asked: Arc<Mutex<Vec<SecretRequest>>> = Arc::default();
    let mut session = bench.session();
    let seen = Arc::clone(&asked);
    session.secrets = Some(Arc::new(move |request: SecretRequest| {
        seen.lock().unwrap().push(request.clone());
        Box::pin(async move { (request.name == "COFRE").then(|| "do-cofre".to_owned()) })
    }));

    engine
        .fire(
            &hooks,
            &session,
            &firing(HookEvent::Stop, None),
            &CancellationToken::new(),
        )
        .await;

    let request = &server.requests()[0];
    assert_eq!(request.header("x-token"), Some("do-ambiente"));
    assert_eq!(request.header("x-cofre"), Some("Bearer do-cofre"));
    assert_eq!(request.header("x-sem"), Some(""));
    assert_eq!(request.header("x-fora"), Some(""));
    let url = server.url("/");
    let asked: Vec<(String, Provenance, String)> = asked
        .lock()
        .unwrap()
        .iter()
        .map(|request| {
            (
                request.name.clone(),
                request.provenance,
                request.url.clone(),
            )
        })
        .collect();
    assert_eq!(
        asked,
        [
            ("COFRE".to_owned(), Provenance::Checkout, url.clone()),
            ("SEM".to_owned(), Provenance::Checkout, url),
        ]
    );
}
