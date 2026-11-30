//! The interactive terminals of a thread (#146, L35): a shell on a pty in the thread's checkout,
//! which takes what the person types, follows the size of its view, streams what it writes and
//! can run in the background until it is brought inline again or stopped.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use std::time::Duration;

use tokio::sync::broadcast;
use trama_core::ThreadId;
use trama_runtime::{InstanceEvent, Runtime, RuntimeError, TerminalId, TerminalInfo, TerminalSize};

use crate::common::{Env, PATIENCE, heard};

const SIZE: TerminalSize = TerminalSize {
    columns: 80,
    rows: 24,
};

/// A runtime whose shell is `/bin/sh`, with a `PATH` for `stty`, and an empty thread in the
/// project.
async fn scene() -> (Env, ThreadId) {
    let env = Env::without_provider(|options| {
        options.with_env_vars([("SHELL", "/bin/sh"), ("PATH", "/usr/bin:/bin")])
    })
    .await;
    let opened = env.runtime.open_workspace(env.project()).await.unwrap();
    let thread = env
        .runtime
        .create_thread(opened.opened.workspace.id)
        .await
        .unwrap();
    (env, thread.id)
}

/// What the terminal wrote, from its start, until it holds the text.
async fn output_until(runtime: &Runtime, terminal: TerminalId, text: &str) -> String {
    let mut output = runtime
        .terminal_output(terminal)
        .expect("the terminal exists");
    let mut seen = String::from_utf8_lossy(&output.written).into_owned();
    tokio::time::timeout(PATIENCE, async {
        while !seen.contains(text) {
            match output.receiver.recv().await {
                Ok(chunk) => seen.push_str(&String::from_utf8_lossy(&chunk)),
                Err(broadcast::error::RecvError::Lagged(_)) => {}
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("the terminal did not write {text:?}: {seen:?}"));
    assert!(seen.contains(text), "{seen:?}");
    seen
}

async fn wait_for(ready: impl Fn() -> bool + Send) {
    tokio::time::timeout(PATIENCE, async move {
        while !ready() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the expected condition did not arrive");
}

fn info(runtime: &Runtime, thread: ThreadId, terminal: TerminalId) -> Option<TerminalInfo> {
    runtime
        .terminals(thread)
        .into_iter()
        .find(|info| info.id == terminal)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_shell_opens_in_the_thread_checkout_and_runs_what_the_person_types() {
    let (env, thread) = scene().await;

    let terminal = env.runtime.open_terminal(thread, SIZE).await.unwrap();

    assert_eq!(terminal.title, "sh");
    assert!(terminal.running);
    assert!(!terminal.background);
    assert_eq!(
        terminal.dir.canonicalize().unwrap(),
        env.project().canonicalize().unwrap()
    );
    assert!(
        env.runtime
            .write_terminal(terminal.id, b"echo sum=$((40+2))\r")
    );
    output_until(&env.runtime, terminal.id, "sum=42").await;
    assert!(env.runtime.write_terminal(terminal.id, b"pwd\r"));
    let project = env.project().canonicalize().unwrap();
    output_until(&env.runtime, terminal.id, &project.display().to_string()).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_shell_follows_the_size_of_its_terminal() {
    let (env, thread) = scene().await;
    let terminal = env.runtime.open_terminal(thread, SIZE).await.unwrap();

    env.runtime.resize_terminal(
        terminal.id,
        TerminalSize {
            columns: 101,
            rows: 33,
        },
    );
    env.runtime.write_terminal(terminal.id, b"stty size\r");

    output_until(&env.runtime, terminal.id, "33 101").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_shell_comes_from_the_setting_and_gets_no_provider_credential() {
    let env = Env::without_provider(|options| {
        options
            .with_env_vars([
                ("SHELL", "/bin/does-not-exist"),
                ("PATH", "/usr/bin:/bin"),
                ("ANTHROPIC_API_KEY", "not-a-real-key"),
                ("TRAMA_TERMINAL_MARK", "inherited"),
            ])
            .with_setting("terminal.shell", "/bin/sh")
    })
    .await;
    let opened = env.runtime.open_workspace(env.project()).await.unwrap();
    let thread = env
        .runtime
        .create_thread(opened.opened.workspace.id)
        .await
        .unwrap()
        .id;
    let terminal = env.runtime.open_terminal(thread, SIZE).await.unwrap();

    env.runtime.write_terminal(
        terminal.id,
        b"echo \"[$TRAMA_TERMINAL_MARK|${ANTHROPIC_API_KEY:-none}|$TERM]\"\r",
    );

    output_until(&env.runtime, terminal.id, "[inherited|none|xterm-256color]").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_shell_that_cannot_start_is_refused() {
    let env = Env::without_provider(|options| {
        options.with_setting("terminal.shell", "/bin/does-not-exist")
    })
    .await;
    let opened = env.runtime.open_workspace(env.project()).await.unwrap();
    let thread = env
        .runtime
        .create_thread(opened.opened.workspace.id)
        .await
        .unwrap()
        .id;

    let refused = env.runtime.open_terminal(thread, SIZE).await;

    assert!(refused.is_err(), "{refused:?}");
    assert!(env.runtime.terminals(thread).is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_terminal_in_the_background_counts_for_its_thread_until_it_is_brought_inline() {
    let (env, thread) = scene().await;
    let mut events = env.runtime.subscribe();
    let terminal = env.runtime.open_terminal(thread, SIZE).await.unwrap();
    heard(&mut events, |event| {
        *event == InstanceEvent::TerminalsChanged { thread }
    })
    .await;
    assert_eq!(env.runtime.background_terminals(thread), 0);

    env.runtime.set_terminal_background(terminal.id, true);

    heard(&mut events, |event| {
        *event == InstanceEvent::TerminalsChanged { thread }
    })
    .await;
    assert_eq!(env.runtime.background_terminals(thread), 1);
    assert!(info(&env.runtime, thread, terminal.id).unwrap().background);
    // The shell kept running in the background.
    env.runtime
        .write_terminal(terminal.id, b"echo still=$((1+1))\r");
    output_until(&env.runtime, terminal.id, "still=2").await;

    env.runtime.set_terminal_background(terminal.id, false);

    heard(&mut events, |event| {
        *event == InstanceEvent::TerminalsChanged { thread }
    })
    .await;
    assert_eq!(env.runtime.background_terminals(thread), 0);
    assert!(!info(&env.runtime, thread, terminal.id).unwrap().background);
}

#[tokio::test(flavor = "multi_thread")]
async fn stopping_all_terminals_ends_the_processes_of_the_thread_only() {
    let (env, thread) = scene().await;
    let opened = env.runtime.open_workspace(env.project()).await.unwrap();
    let other = env
        .runtime
        .create_thread(opened.opened.workspace.id)
        .await
        .unwrap()
        .id;
    let inline = env.runtime.open_terminal(thread, SIZE).await.unwrap();
    let background = env.runtime.open_terminal(thread, SIZE).await.unwrap();
    let elsewhere = env.runtime.open_terminal(other, SIZE).await.unwrap();
    env.runtime.set_terminal_background(background.id, true);
    env.runtime.write_terminal(
        background.id,
        b"sh -c 'trap \"\" HUP; printf \"job_%s=%s;ready\\n\" pid \"$$\"; exec sleep 600'\r",
    );
    let output = output_until(&env.runtime, background.id, ";ready\r\n").await;
    let pid = output
        .lines()
        .find_map(|line| line.trim().strip_prefix("job_pid="))
        .and_then(|line| line.strip_suffix(";ready"))
        .and_then(|pid| pid.parse().ok())
        .and_then(rustix::process::Pid::from_raw)
        .expect("the foreground job started");
    assert_eq!(rustix::process::getpgid(Some(pid)), Ok(pid));

    env.runtime.stop_terminals(thread);
    wait_for(move || rustix::process::test_kill_process(pid).is_err()).await;

    let runtime = env.runtime.clone();
    wait_for(move || {
        runtime
            .terminals(thread)
            .iter()
            .all(|terminal| !terminal.running)
    })
    .await;
    assert_eq!(env.runtime.background_terminals(thread), 0);
    // The inline terminal stays in the transcript, ended; the one in the background goes.
    let left = env.runtime.terminals(thread);
    assert_eq!(left.len(), 1, "{left:?}");
    assert_eq!(left[0].id, inline.id);
    assert!(info(&env.runtime, other, elsewhere.id).unwrap().running);
    env.runtime
        .write_terminal(elsewhere.id, b"echo alive=$((2+3))\r");
    output_until(&env.runtime, elsewhere.id, "alive=5").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_shell_that_exits_ends_its_terminal_with_the_exit_code() {
    let (env, thread) = scene().await;
    let terminal = env.runtime.open_terminal(thread, SIZE).await.unwrap();

    env.runtime.write_terminal(terminal.id, b"exit 3\r");

    let runtime = env.runtime.clone();
    wait_for(move || info(&runtime, thread, terminal.id).is_some_and(|info| !info.running)).await;
    let ended = info(&env.runtime, thread, terminal.id).unwrap();
    assert_eq!(ended.exit_code, Some(3));
    assert!(!env.runtime.write_terminal(terminal.id, b"echo late\r"));
    env.runtime.set_terminal_background(terminal.id, true);
    assert!(!info(&env.runtime, thread, terminal.id).unwrap().background);
}

#[tokio::test(flavor = "multi_thread")]
async fn stopping_one_terminal_leaves_the_others_running() {
    let (env, thread) = scene().await;
    let first = env.runtime.open_terminal(thread, SIZE).await.unwrap();
    let second = env.runtime.open_terminal(thread, SIZE).await.unwrap();

    env.runtime.stop_terminal(first.id);

    let runtime = env.runtime.clone();
    wait_for(move || info(&runtime, thread, first.id).is_some_and(|info| !info.running)).await;
    assert!(info(&env.runtime, thread, second.id).unwrap().running);
}

#[tokio::test(flavor = "multi_thread")]
async fn stop_interrupts_a_terminal_with_blocked_input() {
    let (env, thread) = scene().await;
    let terminal = env.runtime.open_terminal(thread, SIZE).await.unwrap();
    env.runtime.write_terminal(
        terminal.id,
        b"stty raw -echo; echo blocked=$((2+3)); kill -STOP $$\r",
    );
    output_until(&env.runtime, terminal.id, "blocked=5").await;

    assert!(
        env.runtime
            .write_terminal(terminal.id, &vec![b'x'; 1024 * 1024])
    );
    env.runtime.stop_terminal(terminal.id);

    let runtime = env.runtime.clone();
    wait_for(move || info(&runtime, thread, terminal.id).is_some_and(|info| !info.running)).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn dropping_the_runtime_closes_its_terminal_output() {
    let (env, thread) = scene().await;
    let terminal = env.runtime.open_terminal(thread, SIZE).await.unwrap();
    let mut receiver = env.runtime.terminal_output(terminal.id).unwrap().receiver;

    drop(env.runtime);

    tokio::time::timeout(PATIENCE, async { while receiver.recv().await.is_ok() {} })
        .await
        .expect("the terminal's output closes");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_archived_thread_cannot_open_a_terminal() {
    let (env, thread) = scene().await;
    let terminal = env.runtime.open_terminal(thread, SIZE).await.unwrap();
    env.runtime.set_terminal_background(terminal.id, true);
    assert_eq!(
        env.runtime.background_terminal_counts().get(&thread),
        Some(&1)
    );

    env.runtime.archive_thread(thread).await.unwrap();

    assert!(matches!(
        env.runtime.open_terminal(thread, SIZE).await,
        Err(trama_runtime::RuntimeError::Db(
            trama_db::DbError::ThreadArchived { .. }
        ))
    ));
    assert!(env.runtime.terminals(thread).is_empty());
    assert!(env.runtime.background_terminal_counts().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn deleting_the_thread_stops_its_terminals() {
    let (env, thread) = scene().await;
    let terminal = env.runtime.open_terminal(thread, SIZE).await.unwrap();
    let output = env.runtime.terminal_output(terminal.id).unwrap();

    env.runtime.delete_thread(thread).await.unwrap();

    assert!(env.runtime.terminals(thread).is_empty());
    let mut receiver = output.receiver;
    tokio::time::timeout(PATIENCE, async { while receiver.recv().await.is_ok() {} })
        .await
        .expect("the terminal's output closes");
}

#[tokio::test(flavor = "multi_thread")]
async fn without_a_shell_of_the_person_the_terminal_runs_sh() {
    let env = Env::without_provider(|options| options).await;
    let opened = env.runtime.open_workspace(env.project()).await.unwrap();
    let thread = env
        .runtime
        .create_thread(opened.opened.workspace.id)
        .await
        .unwrap()
        .id;

    let terminal = env.runtime.open_terminal(thread, SIZE).await.unwrap();

    assert_eq!(terminal.title, "sh");
    env.runtime
        .write_terminal(terminal.id, b"echo fallback=$((2*4))\r");
    output_until(&env.runtime, terminal.id, "fallback=8").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_shell_opens_in_the_folder_of_a_project_attached_to_the_thread() {
    let (env, thread) = scene().await;
    let api = std::fs::canonicalize(env.dir.path())
        .unwrap()
        .join("elsewhere/api");
    std::fs::create_dir_all(&api).unwrap();
    env.runtime
        .attach_project(thread, &api, None)
        .await
        .unwrap();

    let terminal = env
        .runtime
        .open_terminal_in(thread, Some(&api), SIZE)
        .await
        .unwrap();

    assert_eq!(terminal.dir.canonicalize().unwrap(), api);
    env.runtime.write_terminal(terminal.id, b"pwd\r");
    output_until(&env.runtime, terminal.id, &api.display().to_string()).await;

    let alias = api.join("../api");
    let terminal = env
        .runtime
        .open_terminal_in(thread, Some(&alias), SIZE)
        .await
        .unwrap();
    assert_eq!(terminal.dir.canonicalize().unwrap(), api);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_shell_is_refused_in_a_folder_that_is_not_a_project_of_the_thread() {
    let (env, thread) = scene().await;
    let outside = std::fs::canonicalize(env.dir.path())
        .unwrap()
        .join("outside");
    std::fs::create_dir_all(&outside).unwrap();

    let refused = env
        .runtime
        .open_terminal_in(thread, Some(&outside), SIZE)
        .await;

    assert!(
        matches!(refused, Err(RuntimeError::TerminalNotStarted { .. })),
        "{refused:?}"
    );
    assert!(env.runtime.terminals(thread).is_empty());
}
