#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::ffi::OsString;
use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::json;
use trama_core::Redactions;

use super::{Command, Shell, run};
use crate::{CancellationToken, Context, Output};

/// O limite para declarar falha numa espera por uma condição observável, folgado para a máquina
/// carregada.
const PATIENCE: Duration = Duration::from_secs(60);

fn context(root: &Path) -> Context {
    Context {
        workspace_root: root.to_path_buf(),
        root: root.to_path_buf(),
        members: Vec::new(),
        attached: Vec::new(),
        start: None,
        redactions: Redactions::new(),
        cancel: CancellationToken::new(),
    }
}

fn shell(env: &[(&str, &str)]) -> Shell {
    Shell {
        home: None,
        env: env
            .iter()
            .map(|(name, value)| (OsString::from(name), OsString::from(value)))
            .collect(),
        max_timeout: None,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_command_runs_in_the_checkout_with_only_the_environment_it_was_given() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();

    let output = run(
        json!({ "command": "pwd -P; echo \"$GIVEN|${HOME-unset}\"" }),
        &context(&root),
        shell(&[("GIVEN", "dado")]),
        Ok,
    )
    .await;

    assert_eq!(
        output,
        Output::ok(format!(
            "{}\ndado|unset\nProcess exited with code 0",
            root.display()
        ))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_command_runs_in_the_home_when_the_call_asks_and_the_home_is_known() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    std::fs::create_dir(&home).unwrap();
    let home = home.canonicalize().unwrap();
    let mut known = shell(&[]);
    known.home = Some(home.clone());

    let ran = run(
        json!({ "command": "pwd -P", "home": true }),
        &context(dir.path()),
        known,
        Ok,
    )
    .await;
    let refused = run(
        json!({ "command": "pwd -P", "home": true }),
        &context(dir.path()),
        shell(&[]),
        Ok,
    )
    .await;

    assert_eq!(
        ran,
        Output::ok(format!("{}\nProcess exited with code 0", home.display()))
    );
    assert_eq!(
        refused,
        Output::error("The home directory is unknown, so the command did not run.")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_caller_wraps_the_shell_command_or_refuses_it_before_it_starts() {
    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("ran");
    let command = format!("touch {}", marker.display());

    let mut seen = None;
    let wrapped = run(
        json!({ "command": command }),
        &context(dir.path()),
        shell(&[]),
        |command: Command| {
            seen = Some(command);
            Ok(Command {
                program: "/bin/sh".into(),
                args: vec!["-c".into(), "echo embrulhado".into()],
            })
        },
    )
    .await;
    let refused = run(
        json!({ "command": command }),
        &context(dir.path()),
        shell(&[]),
        |_| Err("recusado".to_owned()),
    )
    .await;

    assert_eq!(
        seen,
        Some(Command {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), command.clone().into()],
        })
    );
    assert_eq!(
        wrapped,
        Output::ok("embrulhado\nProcess exited with code 0")
    );
    assert_eq!(refused, Output::error("recusado"));
    assert!(!marker.exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failing_command_shows_its_output_and_exit_code_as_an_error() {
    let dir = tempfile::tempdir().unwrap();

    let output = run(
        json!({ "command": "printf 'sem quebra'; exit 3" }),
        &context(dir.path()),
        shell(&[]),
        Ok,
    )
    .await;

    assert_eq!(
        output,
        Output::error("sem quebra\nProcess exited with code 3")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_shortest_of_the_call_timeout_and_the_maximum_kills_the_command() {
    let dir = tempfile::tempdir().unwrap();
    let mut capped = shell(&[]);
    capped.max_timeout = Some(Duration::from_millis(300));

    let output = run(
        json!({ "command": "sleep 60", "timeout_ms": 120_000 }),
        &context(dir.path()),
        capped,
        Ok,
    )
    .await;

    assert!(output.is_error, "{output:?}");
    assert!(
        output
            .content
            .starts_with("Command timed out after 300 ms and was killed."),
        "{output:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancelled_call_kills_the_command_and_keeps_what_it_showed() {
    let dir = tempfile::tempdir().unwrap();
    let context = context(dir.path());
    let cancel = context.cancel.clone();
    let marker = dir.path().join("started");
    let command = format!("echo antes; touch {}; sleep 60", marker.display());
    let running =
        tokio::spawn(
            async move { run(json!({ "command": command }), &context, shell(&[]), Ok).await },
        );
    let started = Instant::now();
    while !marker.exists() {
        assert!(
            started.elapsed() < PATIENCE,
            "{} não apareceu",
            marker.display()
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    cancel.cancel();

    assert_eq!(
        running.await.unwrap(),
        Output::error("antes\nCommand was interrupted by the user")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_input_that_does_not_parse_runs_nothing() {
    let dir = tempfile::tempdir().unwrap();

    let output = run(
        json!({ "command": "true", "extra": 1 }),
        &context(dir.path()),
        shell(&[]),
        |_| unreachable!("the command was wrapped"),
    )
    .await;

    assert!(output.is_error, "{output:?}");
    assert!(output.content.starts_with("Invalid input:"), "{output:?}");
}

#[test]
fn a_call_asks_for_a_command_a_background_terminal_a_stop_or_the_list() {
    use super::{Request, Run, request};

    assert_eq!(
        request(json!({ "command": "npm run dev", "background": true, "timeout_ms": 5000 })),
        Ok(Request::Run(Run {
            command: "npm run dev".to_owned(),
            home: false,
            timeout_ms: Some(5000),
            background: true,
        }))
    );
    assert_eq!(
        request(json!({ "session_id": "term_0123456789ab" })),
        Ok(Request::Status("term_0123456789ab".to_owned()))
    );
    assert_eq!(
        request(json!({ "session_id": "term_0123456789ab", "stop": true })),
        Ok(Request::Stop("term_0123456789ab".to_owned()))
    );
    assert_eq!(request(json!({ "list": true })), Ok(Request::List));
}

#[test]
fn the_shapes_the_reference_refuses_are_refused_with_its_messages() {
    use super::request;

    let refusals = [
        (json!({ "command": "  " }), "Command cannot be empty"),
        (json!({}), "Command cannot be empty"),
        (
            json!({ "stop": true }),
            "`stop` requires the `session_id` of the background terminal to stop",
        ),
        (
            json!({ "session_id": "term_0123456789ab", "command": "ls" }),
            "`session_id` addresses an existing background terminal, so it cannot be combined \
             with `command`, `home`, `timeout_ms`, or `background`",
        ),
        (
            json!({ "session_id": "term_0123456789ab", "background": true }),
            "`session_id` addresses an existing background terminal, so it cannot be combined \
             with `command`, `home`, `timeout_ms`, or `background`",
        ),
        (
            json!({ "list": true, "session_id": "term_0123456789ab" }),
            "`list` takes no other fields",
        ),
        (
            json!({ "list": true, "command": "ls" }),
            "`list` takes no other fields",
        ),
        (
            json!({ "session_id": "term_xyz" }),
            "invalid terminal id `term_xyz`; expected `term_` followed by 12 lowercase hex digits",
        ),
    ];

    for (input, message) in refusals {
        assert_eq!(request(input.clone()), Err(message.to_owned()), "{input}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_caller_without_background_terminals_refuses_the_calls_that_need_them() {
    let dir = tempfile::tempdir().unwrap();

    for input in [
        json!({ "command": "sleep 60", "background": true }),
        json!({ "list": true }),
        json!({ "session_id": "term_0123456789ab" }),
    ] {
        let output = run(input, &context(dir.path()), shell(&[]), Ok).await;
        assert_eq!(
            output,
            Output::error(
                "Background terminals are not available in this thread. Run the command \
                 without `background`."
            )
        );
    }
}
