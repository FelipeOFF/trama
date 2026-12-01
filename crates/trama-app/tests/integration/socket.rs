//! The instance's socket in the app (L02, #139): a turn the CLI opens through it runs in the app,
//! shows in the sidebar and in the open thread live, and the app's Stop cancels it.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::process::Stdio;
use std::sync::Arc;

use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext};
use serde_json::json;
use tokio::io::AsyncReadExt as _;
use tokio::process::{Child, Command};
use tokio::sync::Notify;
use trama_app::{Host, ThreadView, TramaWindow};
use trama_core::{ThreadId, TurnState};
use trama_runtime::ipc::Client;
use trama_runtime::{Instance, InstanceEvent, Prompt, TurnHandle, TurnOutcome};

use crate::common::{Env, PATIENCE, Piece, Reply, answer, anthropic, bounds, shows, until};

/// A reply that streams `first`, waits for the test to release it, and then ends with `rest`.
fn streamed(first: &str, rest: &str) -> (Reply, Arc<Notify>) {
    let release = Arc::new(Notify::new());
    let reply = Reply::sse(
        anthropic::message_start("msg_1", 12)
            + &anthropic::block_start(0, json!({ "type": "text", "text": "" }))
            + &anthropic::delta(0, json!({ "type": "text_delta", "text": first })),
    )
    .then(Piece::Wait(Arc::clone(&release)))
    .then(Piece::Bytes(
        (anthropic::delta(0, json!({ "type": "text_delta", "text": rest }))
            + &anthropic::block_stop(0)
            + &anthropic::message_end("end_turn", 9))
            .into_bytes(),
    ));
    (reply, release)
}

/// A client of the app's socket, as the CLI of another process connects.
fn cli(env: &Env) -> Client {
    let instance = env.runtime().instance().clone();
    env.tokio
        .block_on(async move { Client::connect(&instance).await })
        .expect("the app answers on its socket")
}

fn run_cli(env: &Env, prompt: &str) -> Child {
    let exe = std::env::current_exe().unwrap();
    let bin = exe.parent().unwrap().parent().unwrap().join("trama");
    Command::new(bin)
        .env_clear()
        .env("HOME", env.dir.path().join("home"))
        .env("TRAMA_HOME", env.runtime().instance().dir())
        .env("TRAMA_CREDENTIALS_KEY_FILE", env.dir.path().join("keys"))
        .envs(std::env::vars().filter(|(name, _)| name.starts_with("LLVM_")))
        .current_dir(env.project())
        .args(["run", prompt])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .expect("the workspace built its trama binary")
}

fn outcome(env: &Env, mut handle: TurnHandle) -> TurnOutcome {
    env.tokio.block_on(async move {
        tokio::time::timeout(PATIENCE, async move {
            while handle.next_event().await.is_some() {}
            handle.outcome().await.unwrap()
        })
        .await
        .expect("the turn did not end in time")
    })
}

/// Opens the thread from the sidebar, once it shows there, and waits for its transcript.
fn open_from_sidebar(
    window: &Entity<TramaWindow>,
    thread: ThreadId,
    cx: &mut VisualTestContext,
) -> Entity<ThreadView> {
    let row = format!("thread-{thread}");
    until(cx, |cx| shows(cx, row.clone()));
    let at = bounds(cx, row).center();
    cx.simulate_click(at, Modifiers::none());
    until(cx, |cx| {
        window.read_with(cx, |window, cx| {
            window.thread_view().is_some_and(|view| {
                let store = view.read(cx).store().read(cx);
                store.thread() == thread && store.loaded()
            })
        })
    });
    window.read_with(cx, |window, _| window.thread_view().cloned().unwrap())
}

fn document(view: &Entity<ThreadView>, cx: &VisualTestContext) -> String {
    view.read_with(cx, |view, _| view.document().text.clone())
}

fn running(view: &Entity<ThreadView>, cx: &VisualTestContext) -> bool {
    view.read_with(cx, |view, cx| view.store().read(cx).is_running())
}

#[gpui::test]
fn a_turn_the_cli_opens_through_the_socket_shows_in_the_sidebar_and_the_thread_live(
    cx: &mut TestAppContext,
) {
    let env = Env::new();
    assert!(env.host.owns_socket());
    let (reply, release) = streamed("Working", " done.");
    env.server.reply(reply);
    let (window, cx) = env.open(cx);
    let mut events = env.runtime().subscribe();
    let mut child = env.tokio.block_on(async { run_cli(&env, "From the CLI") });
    let mut stdout = child.stdout.take().unwrap();
    let thread = env.tokio.block_on(async {
        tokio::time::timeout(PATIENCE, async {
            loop {
                if let InstanceEvent::TurnStarted { thread, .. } = events.recv().await.unwrap() {
                    return thread;
                }
            }
        })
        .await
        .expect("the CLI did not start a turn in the app")
    });
    let view = open_from_sidebar(&window, thread, cx);
    until(cx, |cx| {
        let text = document(&view, cx);
        text.contains("From the CLI") && text.contains("Working")
    });
    assert!(running(&view, cx));
    assert!(shows(cx, "stop-button".to_owned()));
    env.tokio.block_on(async {
        let mut first = [0; b"Working".len()];
        tokio::time::timeout(PATIENCE, stdout.read_exact(&mut first))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(&first, b"Working");
    });
    release.notify_one();
    until(cx, |cx| {
        !running(&view, cx) && document(&view, cx).contains("Working done.")
    });
    let output = env.tokio.block_on(async {
        tokio::time::timeout(PATIENCE, child.wait_with_output())
            .await
            .unwrap()
            .unwrap()
    });
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[gpui::test]
fn the_open_thread_shows_the_cli_queue_and_follows_a_replacement(cx: &mut TestAppContext) {
    let env = Env::new();
    let (first, _release) = streamed("First live reply", " held.");
    let (second, _release_second) = streamed("Replacement live reply", " held.");
    env.server.reply(first);
    env.server.reply(second);
    let (client, replacement) = (cli(&env), cli(&env));
    let (handle, _) = env
        .tokio
        .block_on(client.start_thread(env.project(), false, Prompt::text("First")))
        .unwrap();
    let thread = handle.thread();
    let (window, cx) = env.open(cx);
    let view = open_from_sidebar(&window, thread, cx);
    until(cx, |cx| document(&view, cx).contains("First live reply"));
    assert!(
        env.tokio
            .block_on(replacement.prompt_thread(thread, Prompt::text("Queued")))
            .unwrap()
            .queued()
            .is_some()
    );
    until(cx, |cx| {
        view.read_with(cx, |view, cx| {
            view.store()
                .read(cx)
                .queue()
                .iter()
                .any(|text| text == "Queued")
        })
    });

    let next = env
        .tokio
        .block_on(replacement.send_now(thread, Prompt::text("Replace it")))
        .unwrap()
        .started()
        .unwrap();

    until(cx, |cx| {
        running(&view, cx) && document(&view, cx).contains("Replacement live reply")
    });
    let stop = bounds(cx, "stop-button".to_owned()).center();
    cx.simulate_click(stop, Modifiers::none());
    assert_eq!(outcome(&env, next).turn.state, TurnState::Cancelled);
    assert_eq!(outcome(&env, handle).turn.state, TurnState::Cancelled);
}

#[gpui::test]
fn the_open_thread_follows_the_cli_turn_live_and_its_stop_cancels_it(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("First answer."));
    let thread = env.answered("First");
    let (reply, _release) = streamed("Streaming for the CLI", " never sent.");
    env.server.reply(reply);
    let (window, cx) = env.open(cx);
    let view = open_from_sidebar(&window, thread, cx);
    let client = cli(&env);

    let sent = env
        .tokio
        .block_on(client.prompt_thread(thread, Prompt::text("Again")))
        .unwrap();
    let handle = sent.started().expect("an idle thread opens a turn");

    until(cx, |cx| {
        running(&view, cx) && document(&view, cx).contains("Streaming for the CLI")
    });
    let stop = bounds(cx, "stop-button".to_owned()).center();
    cx.simulate_click(stop, Modifiers::none());
    until(cx, |cx| !running(&view, cx));
    assert_eq!(outcome(&env, handle).turn.state, TurnState::Cancelled);
}

#[test]
fn a_second_app_on_the_instance_runs_without_the_socket() {
    let env = Env::new();
    let instance = Instance::at(env.runtime().instance().dir());

    let second = Host::open(instance, env.options()).unwrap();

    assert!(env.host.owns_socket());
    assert!(!second.owns_socket());
    assert!(second.watch(ThreadId::new()).is_none());
}

#[test]
fn closing_the_app_runs_session_end_for_a_socket_turn() {
    let env = Env::new();
    let marker = env.project().join("session_end");
    fs::write(
        env.settings_file(),
        json!({
            "hooks": { "SessionEnd": [{ "hooks": [{
                "type": "command", "command": "cat > session_end", "timeout": 60
            }] }] }
        })
        .to_string(),
    )
    .unwrap();
    env.server.reply(answer("Done."));
    let client = cli(&env);
    let (handle, _) = env
        .tokio
        .block_on(client.start_thread(env.project(), false, Prompt::text("Run")))
        .unwrap();
    let thread = handle.thread();
    outcome(&env, handle);
    assert!(!marker.exists());

    env.host.close();

    let input: serde_json::Value = serde_json::from_slice(&fs::read(marker).unwrap()).unwrap();
    assert_eq!(input["session_id"], thread.to_string());
    let call = env.tokio.block_on(async {
        tokio::time::timeout(PATIENCE, client.last_thread(env.project(), false)).await
    });
    assert!(call.unwrap().is_err());
}
