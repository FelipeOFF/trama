//! Os hooks em segundo plano pela API do motor (§5.5 de `docs/research/m4b-claude-code-hooks.md`):
//! o `async` roda sem o evento esperar e sem decidir nada, e o que ele deixa chega depois; o
//! `asyncRewake` tem prazo e acorda o modelo com o exit 2; os que ainda rodam morrem com o motor.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::time::{Duration, Instant};

use common::{Answer, Bench, alive, block, command_with, eventually, firing, notices, tool};
use serde_json::json;
use trama_core::{HookEvent, HookNoticeKind};
use trama_hooks::{Later, Outcome};

fn background() -> serde_json::Value {
    json!({ "async": true })
}

/// Espera o que os hooks em segundo plano da sessão deixam, até alguns segundos.
async fn later(bench: &Bench) -> Later {
    let mut taken = Later::default();
    eventually(|| {
        let more = bench.engine.take_later("thread");
        taken.context.extend(more.context);
        taken.notices.extend(more.notices);
        taken.rewake |= more.rewake;
        !taken.is_empty()
    })
    .await;
    taken
}

#[tokio::test]
async fn an_async_hook_does_not_hold_the_event_nor_decide_and_its_context_comes_later() {
    let bench = Bench::new();
    let script = bench.script(
        &Answer::json(&json!({
            "decision": "block",
            "continue": false,
            "systemMessage": "os testes passaram",
            "hookSpecificOutput": {
                "permissionDecision": "deny",
                "additionalContext": "rodei os testes",
            },
        }))
        .sleep(1.0),
    );
    let started = Instant::now();

    let outcome = bench
        .fire(
            &block(
                HookEvent::PreToolUse,
                None,
                &[command_with(&script, &background())],
            ),
            &tool(HookEvent::PreToolUse, "Bash", &json!({ "command": "ls" })),
        )
        .await;

    assert!(
        started.elapsed() < Duration::from_millis(900),
        "{:?}",
        started.elapsed()
    );
    assert_eq!(outcome, Outcome::default());
    assert!(bench.engine.take_later("thread").is_empty());
    let later = later(&bench).await;
    assert_eq!(
        later.context,
        [
            (HookEvent::PreToolUse, "rodei os testes".to_owned()),
            (HookEvent::PreToolUse, "os testes passaram".to_owned()),
        ]
    );
    assert!(!later.rewake);
    assert_eq!(
        later
            .notices
            .iter()
            .map(|notice| notice.kind)
            .collect::<Vec<_>>(),
        [HookNoticeKind::Context, HookNoticeKind::Context]
    );
    assert!(
        bench.engine.take_later("thread").is_empty(),
        "o que saiu não volta"
    );
}

#[tokio::test]
async fn an_async_hook_runs_without_a_deadline_and_with_on_failure_block_does_not_block() {
    let bench = Bench::new();
    let script = bench.script(
        &Answer::json(&json!({ "systemMessage": "terminei depois do timeout" })).sleep(0.6),
    );

    let outcome = bench
        .fire(
            &block(
                HookEvent::PostToolUse,
                None,
                &[command_with(
                    &script,
                    &json!({ "async": true, "timeout": 0.1, "onFailure": "block" }),
                )],
            ),
            &tool(HookEvent::PostToolUse, "Edit", &json!({})),
        )
        .await;

    assert_eq!(outcome, Outcome::default());
    assert_eq!(
        later(&bench).await.context,
        [(
            HookEvent::PostToolUse,
            "terminei depois do timeout".to_owned()
        )]
    );
}

#[tokio::test]
async fn an_async_hook_can_print_other_lines_around_the_json_line() {
    let bench = Bench::new();
    let stdout = format!(
        "rodando os testes\n{}\n12 passed",
        json!({ "hookSpecificOutput": { "hookEventName": "PostToolUse", "additionalContext": "verde" } })
    );
    let script = bench.script(&Answer::code(0).stdout(&stdout));

    bench
        .fire(
            &block(
                HookEvent::PostToolUse,
                None,
                &[command_with(&script, &background())],
            ),
            &tool(HookEvent::PostToolUse, "Edit", &json!({})),
        )
        .await;

    assert_eq!(
        later(&bench).await.context,
        [(HookEvent::PostToolUse, "verde".to_owned())]
    );
}

#[tokio::test]
async fn an_async_hook_that_fails_leaves_only_a_notice() {
    let bench = Bench::new();
    let script = bench.script(&Answer::code(1).stderr("sem npm"));

    bench
        .fire(
            &block(
                HookEvent::Stop,
                None,
                &[command_with(&script, &background())],
            ),
            &firing(HookEvent::Stop, None),
        )
        .await;

    let later = later(&bench).await;
    assert!(later.context.is_empty());
    assert_eq!(
        later
            .notices
            .iter()
            .map(|notice| (notice.kind, notice.text.as_str()))
            .collect::<Vec<_>>(),
        [(HookNoticeKind::Failed, "saiu com o código 1: sem npm")]
    );
}

#[tokio::test]
async fn an_async_rewake_wakes_the_model_with_the_stderr_or_the_stdout() {
    let bench = Bench::new();
    let stderr = bench.script(&Answer::code(2).stderr("o build quebrou").stdout("ignorado"));
    let stdout = bench.script(&Answer::code(2).stdout("  só no stdout \n"));
    let rewake = json!({ "asyncRewake": true });

    let outcome = bench
        .fire(
            &block(
                HookEvent::PostToolUse,
                None,
                &[
                    command_with(&stderr, &rewake),
                    command_with(&stdout, &rewake),
                ],
            ),
            &tool(HookEvent::PostToolUse, "Edit", &json!({})),
        )
        .await;

    assert_eq!(outcome, Outcome::default());
    let mut taken = Later::default();
    assert!(
        eventually(|| {
            let more = bench.engine.take_later("thread");
            taken.context.extend(more.context);
            taken.rewake |= more.rewake;
            taken.context.len() == 2
        })
        .await
    );
    taken.context.sort();
    assert_eq!(
        taken.context,
        [
            (HookEvent::PostToolUse, "o build quebrou".to_owned()),
            (HookEvent::PostToolUse, "só no stdout".to_owned()),
        ]
    );
    assert!(taken.rewake);
}

#[tokio::test]
async fn an_async_rewake_keeps_the_deadline_of_the_hook() {
    let bench = Bench::new();
    let script = bench.script(&Answer::code(2).stderr("tarde").sleep(30.0));

    bench
        .fire(
            &block(
                HookEvent::PostToolUse,
                None,
                &[command_with(
                    &script,
                    &json!({ "asyncRewake": true, "timeout": 0.2 }),
                )],
            ),
            &tool(HookEvent::PostToolUse, "Edit", &json!({})),
        )
        .await;

    let later = later(&bench).await;
    assert!(!later.rewake);
    assert_eq!(later.notices[0].text, "passou de 0.2 s e foi morto");
}

#[tokio::test]
async fn the_hooks_of_each_session_stay_with_it() {
    let bench = Bench::new();
    let script = bench.script(&Answer::json(&json!({ "systemMessage": "da outra" })));
    let other = trama_hooks::Session::new("outra", bench.root());

    bench
        .fire_in(
            &other,
            &block(
                HookEvent::Stop,
                None,
                &[command_with(&script, &background())],
            ),
            &firing(HookEvent::Stop, None),
        )
        .await;

    assert!(
        eventually(|| !bench.engine.take_later("outra").is_empty()).await,
        "o hook da outra sessão não terminou"
    );
    assert!(bench.engine.take_later("thread").is_empty());
}

#[tokio::test]
async fn the_hooks_still_running_die_with_the_engine() {
    let bench = Bench::new();
    let pid_file = bench.path("pid");
    let body = format!("echo $$ > '{}'; sleep 30", pid_file.display());
    let hooks =
        json!({ "Stop": [{ "hooks": [{ "type": "command", "command": body, "async": true }] }] });
    let engine = bench.engine.clone();

    bench.fire(&hooks, &firing(HookEvent::Stop, None)).await;
    assert!(eventually(|| pid_file.exists() && !common::read(&pid_file).trim().is_empty()).await);
    let pid: i32 = common::read(&pid_file).trim().parse().unwrap();
    assert!(alive(pid));
    drop(engine);
    assert!(alive(pid), "um clone do motor ainda vive na bancada");
    drop(bench);

    assert!(
        eventually(|| !alive(pid)).await,
        "o hook {pid} sobreviveu ao motor"
    );
}

#[tokio::test]
async fn a_status_message_is_seen_while_the_hook_runs_and_does_not_stay_in_the_outcome() {
    let bench = Bench::new();
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut session = bench.session();
    let sink = std::sync::Arc::clone(&seen);
    session.status = Some(std::sync::Arc::new(move |notice| {
        sink.lock().unwrap().push(notice);
    }));
    let script = bench.script(&Answer::code(0).sleep(0.2));
    let quiet = bench.script(&Answer::code(0));

    let outcome = bench
        .fire_in(
            &session,
            &block(
                HookEvent::PreToolUse,
                Some("Bash"),
                &[
                    command_with(&script, &json!({ "statusMessage": "Conferindo o comando" })),
                    command_with(&quiet, &json!({ "statusMessage": "  " })),
                ],
            ),
            &tool(HookEvent::PreToolUse, "Bash", &json!({ "command": "ls" })),
        )
        .await;

    assert_eq!(outcome, Outcome::default());
    let seen: Vec<_> = seen.lock().unwrap().clone();
    assert_eq!(
        seen.iter()
            .map(|notice| (
                notice.kind,
                notice.subject.as_deref(),
                notice.hook.as_str(),
                notice.text.as_str()
            ))
            .collect::<Vec<_>>(),
        [(
            HookNoticeKind::Running,
            Some("Bash"),
            script.as_str(),
            "Conferindo o comando"
        )]
    );
    assert!(notices(&outcome).is_empty());
}
